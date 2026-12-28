//! Where objects most likely keep their properties, from how the module makes them.
//!
//! @ref LLP 0024#2414-planned-offsets — what a guess saves, and how a group makes sure of it
use super::calls;
use super::inline::{Body, call_parts};
use super::targets::Targets;
use super::{Webs, across, webs};
use crate::PreparedModule;
use crate::analyze::{DecodedOp as Op, FuncAnalysis, op_normal_succs, op_use_def};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// The names of the properties in the order in which the objects of one place get them.
#[derive(Default)]
pub(super) struct Layouts { all: Vec<Vec<u16>> }

/// The objects that `fa` makes or, as `None`, gets as `this`, and the names that it gives them.
fn made(prep: &PreparedModule<'_>, targets: &Targets, fa: &FuncAnalysis, depth: usize) -> BTreeMap<Option<usize>, Vec<u16>> {
    let (body, w) = (Body::new(fa), webs(fa));
    let mut found: BTreeMap<Option<usize>, Vec<u16>> = BTreeMap::new();
    // What each name of such an object stands for.
    let mut of: BTreeMap<usize, Option<usize>> = BTreeMap::new();
    let add = |found: &mut BTreeMap<Option<usize>, Vec<u16>>, o: Option<usize>, name: u16| { let names = found.entry(o).or_default(); if !names.contains(&name) { names.push(name); } };
    for (i, inst) in fa.insts.iter().enumerate() {
        match inst.op {
            Op::NewObjectWithBuffer { dst, tid } => {
                let web = w.output[i][&dst];
                of.insert(web, Some(web));
                found.insert(Some(web), prep.view.obj_template(tid).unwrap_or_default().into_iter().filter_map(|(sid, _)| u16::try_from(sid).ok()).collect());
            }
            Op::NewObject { dst, .. } => { let web = w.output[i][&dst]; of.insert(web, Some(web)); }
            Op::LoadThis(dst) => { of.insert(w.output[i][&dst], None); }
            Op::Mov { dst, src } if w.defs[w.output[i][&dst]].len() == 1 => if let Some(&o) = of.get(&w.input[i][&src]) { of.insert(w.output[i][&dst], o); },
            Op::PutById { obj, atom, .. } => if let Some(&o) = of.get(&w.input[i][&obj]) { add(&mut found, o, atom); },
            Op::DefineOwn { obj, key, .. } => if let Some(&o) = of.get(&w.input[i][&obj]) && let &[d] = w.defs[w.input[i][&key]].as_slice()
                && let Some(Op::LoadStr { sid, .. }) = fa.insts.get(d).map(|d| d.op) && let Ok(name) = u16::try_from(sid) { add(&mut found, o, name); },
            op => {
                let Some((callee, Some(this), ..)) = call_parts(op).filter(|_| depth < 4) else { continue };
                let Some(&o) = of.get(&w.input[i][&this]) else { continue };
                let f = match op { Op::CallProp0 { atom, .. } | Op::CallProp1 { atom, .. } | Op::CallProp2 { atom, .. } => targets.method(prep, atom), Op::GetById { .. } => None, _ => callee.and_then(|r| targets.of(prep, &body, &w, w.input[i][&r], 0).likely()) };
                if let Some(names) = f.filter(|&f| f != fa.fn_id).and_then(|f| prep.analyses[f as usize].as_ref()).and_then(|f| made(prep, targets, f, depth + 1).remove(&None)) { for name in names { add(&mut found, o, name); } }
            }
        }
    }
    found.retain(|_, names| !names.is_empty());
    found
}

impl Layouts {
    pub(super) fn new(prep: &PreparedModule<'_>, targets: &Targets) -> Self {
        let mut l = Self::default();
        for fa in prep.analyses.iter().flatten() {
            for (o, names) in made(prep, targets, fa, 0) {
                if o.is_none() && !targets.is_constructor(fa) { continue; }
                l.all.push(names);
            }
        }
        l
    }
    /// One layout must cover every name. A smaller overlap often comes from an unrelated
    /// literal. Only a layout covering at least half the group can veto the guess.
    /// @ref LLP 0024#2414-planned-offsets — the runtime still checks every predicted slot.
    fn plan(&self, names: &[u16]) -> Option<BTreeMap<u16, usize>> {
        if names.len() < 3 { return None; }
        let slots = self.all.iter().filter(|all| all.len() >= names.len()).find_map(|all| {
            names.iter().map(|n| all.iter().position(|m| m == n)).collect::<Option<Vec<_>>>()
        })?;
        let threshold = names.len().div_ceil(2);
        for all in self.all.iter().filter(|all| all.len() >= threshold) {
            let (mut hits, mut diff) = (0, false);
            for (name, &want) in names.iter().zip(&slots) {
                if let Some(pos) = all.iter().position(|m| m == name) {
                    hits += 1;
                    diff |= pos != want;
                    if diff && hits >= threshold { return None; }
                }
            }
        }
        Some(names.iter().copied().zip(slots).filter(|&(_, slot)| slot < 255).collect())
    }
}

#[test]
fn layout_requires_full_coverage_and_rejects_competing_orders() {
    let names = [1, 2, 3, 4, 5];
    let mut layouts = Layouts { all: vec![vec![2, 1], vec![3, 4, 5]] };
    assert!(layouts.plan(&names).is_none());
    layouts.all[1] = vec![6, 1, 2, 3, 4, 5];
    assert_eq!(layouts.plan(&names).unwrap()[&5], 5);
    assert!(layouts.plan(&names[..4]).is_none());
    layouts.all.push(vec![1, 2, 3]);
    assert!(layouts.plan(&names).is_none());
    layouts.all.reverse();
    assert!(layouts.plan(&names).is_none());
}

/// Named fields read or written through one object, and the functions behind its methods and getters that have a copy
/// here. They share one shape check until a call. `at` is where each most likely is in the object, or 0.
pub(super) struct Group { pub web: usize, pub fields: BTreeMap<(u16, Part), usize>, pub at: Vec<usize> }
impl Group {
    /// The names of what is most likely an own property.
    pub(super) fn names(&self) -> Vec<u16> { self.fields.keys().filter(|(_, part)| matches!(part, Part::Read | Part::Store)).map(|&(atom, _)| atom).collect::<BTreeSet<_>>().into_iter().collect() }
    pub(super) fn plan(&mut self, layouts: &Layouts) {
        let names = self.names();
        let Some(places) = layouts.plan(&names) else { return };
        for (&(name, part), &k) in &self.fields { if let (Some(slot), Part::Read | Part::Store) = (places.get(&name), part) { self.at[k] = 16 + 4 * slot; } }
    }
    pub(super) fn is_planned(&self) -> bool { self.at.iter().any(|&at| at != 0) }
    pub(super) fn all_planned(&self) -> bool { self.at.iter().all(|&at| at != 0) }
}
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) enum Part { Read, Store, Method(u32), Getter(u32) }
/// How `ln_learn` reads such a field.
pub(super) fn field((atom, part): (u16, Part)) -> u64 {
    u64::from(atom) | match part { Part::Read => 0, Part::Store => 1 << 31, Part::Method(f) => (u64::from(f) + 1) << 32, Part::Getter(f) => (u64::from(f) + 1) << 32 | 1 << 63 }
}

/// The runtime keeps the length of an array outside its properties.
pub(super) fn is_length(prep: &PreparedModule<'_>, atom: u16) -> bool { calls::named(prep, atom) == Some(b"length") }

impl super::Lean<'_> {
    /// Two enumerable records whose keys never escape. A data field must already have
    /// a planned view on entry, since we are skipping the reads that would establish it.
    /// @ref LLP 0004#enumerable-record-comparisons — use the same control-flow and liveness proof.
    pub(super) fn record_scan(&self, i: usize, site: &str) -> Option<String> {
        self.record_diff_scan(i, site).or_else(|| self.keys_copy_scan(i, site))
    }

    fn record_diff_scan(&self, i: usize, site: &str) -> Option<String> {
        use ibex_bc::record_diff::{Source, recognize};
        use super::loops::Num;
        let fa = self.fa;
        if !fa.handlers.is_empty() || fa.insts.len() - i < 20 { return None; }
        let cmp = recognize(&fa.insts, fa.meta.num_regs, &fa.live_in, i)?;
        let [a, b] = cmp.calls;
        let exit = fa.pc_to_idx[&cmp.exit];
        if calls::named(self.prep, a.method) != Some(b"keys")
            || (i..exit).any(|j| self.body.forms.contains_key(&j) || self.body.of[j] != self.body.of[i])
            || self.before[exit].iter().any(|&(g, f)| !(self.before[i].contains(&(g, f))
                || (matches!(f, Fact::May | Fact::Seen) && self.before[i].contains(&(g, Fact::Plan))))) { return None; }
        let source = |s: Source| -> Option<_> {
            let w = *self.webs.input[i].get(&s.base)?;
            if self.plain(w).is_some() || self.unboxed.contains(&w) || self.flat.contains(&w) { return None; }
            let Some((atom, _)) = s.field else { return Some((String::new(), self.name(w))); };
            let g = self.group[w]?;
            let k = *self.groups[g].fields.get(&(atom, Part::Read))?;
            let off = self.groups[g].at[k];
            if off == 0 || !self.before[i].contains(&(g, Fact::Plan)) { return None; }
            Some((format!("LN_EXACT(g{g}) && "), format!("ln_slot(b{g}, {off}u)")))
        };
        let ((ga, left), (gb, right)) = (source(a.source)?, source(b.source)?);
        let w = *self.webs.input[i].get(&cmp.counter)?;
        if self.webs.input[exit].get(&cmp.counter) != Some(&w) || self.again[w].is_some() { return None; }
        // Even if all sixteen fields differ, no box, overflow or change of representation.
        let (ready, add) = match self.plain(w) {
            Some(Num::Whole((_, max))) => (format!("i{w} <= INT64_C({max}) - 16"), format!("i{w} += delta;")),
            Some(Num::Double) => return None,
            None => {
                let r = self.name(w);
                (format!("TAG({r}) == STAG_SMI && (int32_t){r} <= INT32_MAX - 128"), format!("{r} += delta << 3;"))
            }
        };
        let skip = cmp.skip.map_or_else(|| "0u".to_owned(), |id| format!("vm->mod_strings[{id}u] | STAG_STRING"));
        let (fused, dest) = (cmp.fused, self.label(exit));
        Some(format!("{{ static LScan plans[64]; if ({ga}{gb}{ready} && ln_std[LQ_keys] != 1u && ln_global(vm, cage, {site}) == ln_std[LQ_keys]) {{ uint32_t delta = lq_differences(plans, {left}, {right}, {skip}, {fused}u); if (LIKELY(delta != UINT32_MAX)) {{ {add} goto {dest}; }} }} }} "))
    }

    /// @ref LLP 0004#filtered-property-copies — `for (const k of Object.keys(src))` copying own
    /// enumerable properties into a fresh nursery `{}` with optional single-key extraction.
    fn keys_copy_scan(&self, i: usize, site: &str) -> Option<String> {
        let fa = self.fa;
        if self.within.is_some() || fa.insts.len() - i < 20 { return None; }
        let op = |k: usize| fa.insts.get(k).map(|ins| ins.op);
        let Op::GetGlobalById { dst: g, atom: a_obj, .. } = op(i)? else { return None };
        if calls::named(self.prep, a_obj) != Some(b"Object") { return None; }
        let (call_i, src, arg) = match op(i + 1)? {
            Op::Mov { dst, src } => (i + 2, src, dst),
            _ => return None,
        };
        let Op::CallProp1 { dst: keys, obj: g2, a0, atom: a_keys, .. } = op(call_i)? else { return None };
        if g2 != g || a0 != arg || calls::named(self.prep, a_keys) != Some(b"keys") { return None; }
        let Op::CallBuiltin { dst: is_arr, bid: 408, base: b_arr, argc: 1 } = op(call_i + 1)? else { return None };
        let (idx, c_arr, slow_pc) = match (op(call_i + 2)?, op(call_i + 3)?) {
            (Op::JFalse { cond, target }, Op::LoadZero(idx))
            | (Op::LoadZero(idx), Op::JFalse { cond, target }) => (idx, cond, target),
            _ => return None,
        };
        let Op::LoadUndef(iter) = op(call_i + 4)? else { return None };
        let Op::LoadUndef(next_fn) = op(call_i + 5)? else { return None };
        let Op::LoadTrue(done) = op(call_i + 6)? else { return None };
        let Op::Jmp { target: fast_pc } = op(call_i + 7)? else { return None };
        if b_arr != keys || c_arr != is_arr { return None; }
        let slow_i = *fa.pc_to_idx.get(&slow_pc)?;
        let fast_i = *fa.pc_to_idx.get(&fast_pc)?;
        if slow_i != call_i + 8 || fast_i != slow_i + 6 { return None; }
        let Op::IterOpen { dst: it2, src: k2 } = op(slow_i)? else { return None };
        let Op::GetById { dst: nf2, obj: it3, atom: a_next, .. } = op(slow_i + 1)? else { return None };
        let Op::LoadTrue(d2) = op(slow_i + 2)? else { return None };
        let Op::IterNext { dst: item, iter: it4, next: nf3, target: exit_pc } = op(slow_i + 3)? else { return None };
        let Op::LoadFalse(d3) = op(slow_i + 4)? else { return None };
        let Op::Jmp { target: body_pc } = op(slow_i + 5)? else { return None };
        if it2 != iter || k2 != keys || nf2 != next_fn || it3 != iter || calls::named(self.prep, a_next) != Some(b"next")
            || d2 != done || it4 != iter || nf3 != next_fn || d3 != done { return None; }
        let exit = *fa.pc_to_idx.get(&exit_pc)?;
        let body_i = *fa.pc_to_idx.get(&body_pc)?;
        if fast_i + 4 != body_i || exit <= body_i + 3 { return None; }
        let Op::GetLength { dst: len, obj: k3 } = op(fast_i)? else { return None };
        let Op::JLeN { a: l2, b: idx2, target: exit_pc2 } = op(fast_i + 1)? else { return None };
        let Op::GetByVal { dst: item2, obj: k4, key: idx3 } = op(fast_i + 2)? else { return None };
        let Op::AddI8N { dst: idx4, src: idx5, imm: 1 } = op(fast_i + 3)? else { return None };
        if k3 != keys || l2 != len || idx2 != idx || exit_pc2 != exit_pc
            || item2 != item || k4 != keys || idx3 != idx || idx4 != idx || idx5 != idx { return None; }
        let (mut cur, k_reg) = match op(body_i)? {
            Op::Mov { dst, src: s } if s == item => (body_i + 1, dst),
            _ => (body_i, item),
        };
        let (excl, copy_i) = if let Some(Op::LoadStr { dst: lit, sid }) = op(cur) {
            let Op::JStrictNeq { a, b, target: copy_pc } = op(cur + 1)? else { return None };
            let Op::GetByVal { dst: ext, obj: s_ex, key: k_ex } = op(cur + 2)? else { return None };
            let Op::Jmp { target: back_pc } = op(cur + 3)? else { return None };
            let copy_i = *fa.pc_to_idx.get(&copy_pc)?;
            if ((a, b) != (k_reg, lit) && (a, b) != (lit, k_reg)) || s_ex != src || k_ex != k_reg
                || copy_i != cur + 4 || *fa.pc_to_idx.get(&back_pc)? != copy_i + 2 { return None; }
            (Some((sid, ext)), copy_i)
        } else { (None, cur) };
        cur = copy_i;
        let Op::GetByVal { dst: val, obj: s_cp, key: k_cp } = op(cur)? else { return None };
        let Op::PutByVal { obj: dst, key: k_put, val: v_put } = op(cur + 1)? else { return None };
        let Op::JTrue { cond: c_back, target: fast_pc2 } = op(cur + 2)? else { return None };
        let Op::Jmp { target: slow_loop_pc } = op(cur + 3)? else { return None };
        if s_cp != src || k_cp != k_reg || k_put != k_reg || v_put != val
            || c_back != is_arr || fast_pc2 != fast_pc || slow_loop_pc != fa.insts[slow_i + 2].pc { return None; }
        if src == dst || excl.is_some_and(|(_, e)| e == src || e == dst) { return None; }
        let after_loop = cur + 4;
        if after_loop < exit {
            // Optional IterClose exception stub between loop backedge and exit.
            if after_loop + 3 != exit || !matches!(
                (op(after_loop), op(after_loop + 1), op(after_loop + 2)),
                (Some(Op::JTrue { cond: c, .. }), Some(Op::IterClose { iter: itc, .. }), Some(Op::Throw(_))) if c == done && itc == iter
            ) { return None; }
        } else if after_loop != exit { return None; }
        // No external jump into (i..exit), no live temporaries at exit, no missing facts at exit.
        let (start_pc, end_pc) = (fa.insts[i].pc, fa.insts[exit].pc);
        if fa.insts.iter().enumerate().any(|(p, ins)| (p < i || p >= exit)
            && ins.op.jump_target().is_some_and(|t| t > start_pc && t < end_pc))
            || fa.handlers.iter().any(|h| (h.handler_pc as usize) > start_pc && (h.handler_pc as usize) < end_pc && (h.try_start as usize) < start_pc)
            || (i..exit).any(|j| self.body.forms.contains_key(&j) || self.body.of[j] != self.body.of[i])
            || self.before[exit].iter().any(|&(g, f)| !(self.before[i].contains(&(g, f))
                || (matches!(f, Fact::May | Fact::Seen) && self.before[i].contains(&(g, Fact::Plan))))) { return None; }
        for j in i..exit {
            let (_, defs) = crate::analyze::op_use_def(fa.insts[j].op, fa.meta.num_regs);
            for r in 0..fa.meta.num_regs as u8 {
                if defs.contains(r) && r != dst && excl.is_none_or(|(_, e)| r != e) && fa.live_in[exit].contains(r) { return None; }
            }
        }
        let plain_reg = |r: u8, written: bool| -> Option<String> {
            let w = *self.webs.input[i].get(&r)?;
            if written && self.webs.input[exit].get(&r) != Some(&w) { return None; }
            if written && self.group[w].is_some_and(|g| self.before[exit].iter().any(|&(gg, _)| gg == g)) { return None; }
            if self.plain(w).is_some() || self.unboxed.contains(&w) || self.flat.contains(&w) { return None; }
            Some(self.name(w))
        };
        let (from, to) = (plain_reg(src, false)?, plain_reg(dst, true)?);
        let (excl_decl, excl_args, ext_arg) = match excl {
            Some((sid, ext)) => {
                let name = plain_reg(ext, true)?;
                (format!("static const uint32_t ex[] = {{ {sid}u }}; "), ".excluded = ex, .count = 1u", format!("&{name}"))
            }
            None => (String::new(), ".excluded = NULL, .count = 0u", "NULL".to_owned()),
        };
        let copy_site = u64::from(fa.fn_id) << 32 | start_pc as u64;
        let dest = self.label(exit);
        Some(format!("{{ {excl_decl}static LCopy c = {{ .site = UINT64_C({copy_site}), {excl_args} }}; if (LIKELY(ln_std[LQ_keys] != 1u && ln_global(vm, cage, {site}) == ln_std[LQ_keys] && vm->fast_array_valid_epoch == vm->proto_epoch) && (LIKELY(lq_keys_copy(&c, {from}, {to}, {ext_arg})) || ln_keys_copy(&c, {from}, {to}, {ext_arg}))) goto {dest}; }} "))
    }

    /// @ref LLP 0024#246-arguments-callbacks-and-text — fuse straight-line string concatenation
    /// chains (`acc + (p0 + p1 + ...)` or `p0 + p1 + p2 + ...`) into one checked multi-append
    /// when all operands are primitive strings, falling through untouched otherwise.
    pub(super) fn string_chain(&self, i: usize) -> Option<String> {
        let fa = self.fa;
        self.within?;
        let Op::Add { dst: mut cur, a: p0, b: p1 } = fa.insts.get(i)?.op else { return None };
        if self.is_quiet(i) || i + 1 >= fa.insts.len() { return None; }
        // Avoid re-starting a left-nested chain from an interior Add whose left input came from the prior Add.
        if i > 0 && matches!(fa.insts[i - 1].op, Op::Add { dst, .. } if dst == p0) { return None; }
        let plain_val = |at: usize, r: u8| -> Option<String> {
            let w = *self.webs.input[at].get(&r)?;
            if self.plain(w).is_some() || self.flat.contains(&w) { return None; }
            Some(self.name(w))
        };
        #[derive(Clone)]
        enum Val { Reg(String), Str(u32), Field(usize, String, usize) }
        let mut defined: std::collections::BTreeMap<u8, Val> = std::collections::BTreeMap::new();
        let mut written = vec![cur];
        let mut end_written = written.len();
        let mut parts: Vec<Val> = vec![Val::Reg(plain_val(i, p0)?), Val::Reg(plain_val(i, p1)?)];
        let mut base: Option<Val> = None;
        let mut end = i;
        let mut out_dst = cur;
        let mut j = i + 1;
        while j < fa.insts.len() && parts.len() <= 6 {
            let pc = fa.insts[j].pc;
            if self.body.of[j] != self.body.of[i] || self.body.forms.contains_key(&j) || !self.reset[j].is_empty()
                || fa.insts.iter().any(|ins| ins.op.jump_target() == Some(pc))
                || fa.handlers.iter().any(|h| (h.handler_pc as usize) == pc) { break; }
            match fa.insts[j].op {
                Op::LoadStr { dst, sid } if dst != cur => {
                    written.push(dst);
                    defined.insert(dst, Val::Str(sid));
                }
                Op::GetById { dst, obj, atom, .. } if dst != cur && !written.contains(&obj) => {
                    let w = *self.webs.input[j].get(&obj)?;
                    if self.webs.input[i].get(&obj) != Some(&w) { break; }
                    let g = self.group[w]?;
                    let &k = self.groups[g].fields.get(&(atom, Part::Read))?;
                    let off = self.groups[g].at[k];
                    if off == 0 || !self.before[i].iter().any(|&(gg, f)| gg == g && matches!(f, Fact::Plan | Fact::May)) { break; }
                    written.push(dst);
                    defined.insert(dst, Val::Field(g, plain_val(i, obj)?, off));
                }
                Op::Add { dst, a, b } if a == cur && b != cur && parts.len() < 6
                    && (dst == cur || !fa.live_in.get(j + 1).is_some_and(|l| l.contains(cur))) => {
                    let v = match defined.get(&b) {
                        Some(v) => v.clone(),
                        None if !written.contains(&b) => Val::Reg(plain_val(i, b)?),
                        None => break,
                    };
                    parts.push(v);
                    defined.remove(&dst);
                    written.push(dst);
                    cur = dst;
                    end = j;
                    end_written = written.len();
                    out_dst = dst;
                }
                Op::Add { dst, a, b } if b == cur && a != cur && !written.contains(&a)
                    && (dst == cur || !fa.live_in.get(j + 1).is_some_and(|l| l.contains(cur))) => {
                    base = Some(Val::Reg(plain_val(i, a)?));
                    written.push(dst);
                    end = j;
                    end_written = written.len();
                    out_dst = dst;
                    break;
                }
                _ => break,
            }
            j += 1;
        }
        written.truncate(end_written);
        let exit = end + 1;
        if end == i || exit >= fa.insts.len() || self.is_quiet(end) || self.is_unread(end, out_dst) { return None; }
        let (acc_val, tail) = match base {
            Some(b) => (b, parts),
            None if parts.len() >= 3 => {
                let mut it = parts.into_iter();
                (it.next()?, it.collect())
            }
            None => return None,
        };
        if tail.len() > 6 { return None; }
        if let Some(lk) = self.within {
            let l = &self.loops[lk];
            if l.bails.contains(&end) || exit < l.from || exit > l.to { return None; }
        }
        if self.before[exit].iter().any(|&(g, f)| !(self.before[i].contains(&(g, f))
            || (matches!(f, Fact::May | Fact::Seen) && self.before[i].contains(&(g, Fact::Plan))))) { return None; }
        if written.iter().any(|&r| r != out_dst && fa.live_in[exit].contains(r)) { return None; }
        let out_w = *self.webs.output[end].get(&out_dst)?;
        if self.plain(out_w).is_some() || self.flat.contains(&out_w) { return None; }
        let mut setup = String::new();
        let mut conds = Vec::new();
        let mut names = Vec::new();
        let mut emit_val = |idx: usize, val: &Val| -> String {
            let var = format!("_sc{idx}");
            match val {
                Val::Reg(r) => { conds.push(format!("TAG({r}) == STAG_STRING")); r.clone() }
                Val::Str(sid) => {
                    let _ = write!(setup, "uint32_t {var} = vm->mod_strings[{sid}u] | STAG_STRING; ");
                    conds.push(format!("{var} != STAG_STRING"));
                    var
                }
                Val::Field(g, obj, off) => {
                    let _ = write!(setup, "uint8_t *_sb{idx} = cage; uint32_t {var} = LIKELY(LN_EXACT(g{g})) ? ln_slot(b{g}, {off}u) : (LIKELY(g{g} == (LView *)1 && LN_EXACT_HIT({obj}, _sb{idx}, H[{g}].exact)) ? ln_slot(_sb{idx}, {off}u) : SV_EMPTY); ");
                    conds.push(format!("TAG({var}) == STAG_STRING"));
                    var
                }
            }
        };
        let acc_name = emit_val(0, &acc_val);
        for (k, val) in tail.iter().enumerate() { names.push(emit_val(k + 1, val)); }
        let n = names.len();
        let arr = names.join(", ");
        let puts: String = (0..n).map(|k| format!("($T)[{k}].v = _sp[{k}], ")).collect();
        let slow = self.slow(end, &format!("({puts}ln_append_chain_slow($T, {acc_name}, {n}u))"));
        let dest_var = self.d(end, out_dst);
        let dest_lbl = self.label(exit);
        let cond = conds.join(" && ");
        Some(format!("{{ {setup}if (LIKELY({cond})) {{ uint32_t _sp[{n}] = {{ {arr} }}; uint32_t v = lq_append_chain({acc_name}, _sp, {n}u); if (UNLIKELY(v == SV_EMPTY)) {slow} {dest_var} = v; goto {dest_lbl}; }} }} "))
    }

    /// A prefix of a literal copied from consecutive planned fields of a single source.
    /// Only a final move may keep a value. Misses still run the individual reads in order.
    /// @ref LLP 0024#2414-planned-offsets — a single exact shape must prove every slot.
    pub(super) fn copied_fields(&self, new: usize) -> Option<String> {
        let fa = self.fa;
        let first = new + 1;
        let Op::NewObjectWithBuffer { dst: to, tid } = fa.insts[new].op else { return None };
        let Op::GetById { obj: from, .. } = fa.insts.get(first)?.op else { return None };
        let clear = |j: usize| !self.body.forms.contains_key(&j) && self.reset[j].is_empty();
        if from == to || self.within.is_some() || !clear(new) { return None; }
        let src = self.webs.input[first][&from];
        let g = self.group[src]?;
        if self.webs.input[new].get(&from) != Some(&src) || self.unboxed.contains(&src) || !self.groups[g].all_planned() { return None; }
        let cap = self.capacity(new)?;
        let (mut count, mut at, mut keep) = (0, first, String::new());
        for slot in 0..cap {
            if at + 2 >= fa.insts.len() { break; }
            let Op::GetById { obj, atom, dst, .. } = fa.insts[at].op else { break };
            let saved = match fa.insts[at + 1].op {
                Op::Mov { dst: alias, src } if src == dst && ![from, to, dst].contains(&alias) => Some(alias),
                _ => None,
            };
            let put = at + 1 + usize::from(saved.is_some());
            let Op::PutOwnBySlot { obj: target, slot: index, val } = fa.insts[put].op else { break };
            if obj != from || dst == from || dst == to || target != to || val != dst || usize::from(index) != slot
                || put + 1 >= fa.insts.len() || fa.live_in[put + 1].contains(dst)
                || (at..=put).any(|j| fa.cfg_label_pcs.contains(&fa.insts[j].pc) || !clear(j)) { break; }
            let Some(&k) = self.groups[g].fields.get(&(atom, Part::Read)) else { break };
            let offset = 16 + slot * 4;
            if self.groups[g].at[k] != offset { break; }
            if let Some(alias) = saved {
                let web = self.webs.output[at + 1][&alias];
                if self.unboxed.contains(&web) || self.again[web].is_some() { break; }
                keep = format!("{} = ln_slot(b{g}, {offset}u); ", self.name(web));
            }
            count += 1;
            at = put + 1;
            if saved.is_some() { break; }
        }
        if count < 3 { return None; }
        let (o, t) = (self.name(src), self.d(new, to));
        Some(format!("if (LIKELY(LN_EXACT_HIT({o}, b{g}, H[{g}].exact))) {{ uint32_t p = ln_new_prefix(vm, cage, {tid}u, {cap}u, b{g}, {count}u); if (LIKELY(p != SV_EMPTY)) {{ {t} = p; g{g} = NULL; {keep}goto F_{at}; }} }} "))
    }
}

/// The group behind each name that holds a grouped object.
pub(super) fn groups(prep: &PreparedModule<'_>, body: &Body, webs: &Webs, runs: &BTreeMap<usize, Run>) -> (Vec<Group>, Vec<Option<usize>>) {
    let fa = &body.fa;
    // A copy stands for its source while the source keeps its value.
    let live_after = |i: usize, web: usize| op_normal_succs(fa.insts[i].op, i, fa.insts.len(), &fa.pc_to_idx).into_iter().flatten()
        .any(|s| webs.input[s].values().any(|&w| w == web));
    let mut root: Vec<usize> = (0..webs.regs.len()).collect();
    for _ in 0..4 {
        for web in 0..root.len() {
            let &[i] = webs.defs[web].as_slice() else { continue };
            let Some(Op::Mov { src, .. }) = fa.insts.get(i).map(|i| i.op) else { continue };
            let from = root[webs.input[i][&src]];
            if from != web && webs.defs[from].iter().all(|&d| d == usize::MAX || (d != i && !live_after(d, web))) && fa.handlers.is_empty() { root[web] = from; }
        }
    }
    let mut fields: BTreeMap<usize, BTreeMap<(u16, Part), usize>> = BTreeMap::new();
    let in_run: BTreeSet<usize> = runs.values().flat_map(|run| run.puts.iter().copied()).collect();
    let mut uses: BTreeMap<usize, usize> = BTreeMap::new();
    for (i, inst) in fa.insts.iter().enumerate().filter(|(i, _)| !in_run.contains(i)) {
        let (obj, key) = match inst.op {
            Op::GetById { obj, atom, .. } if !calls::is_builtin(prep, atom) && !body.cold.contains(&i) => (obj, (atom, Part::Read)),
            Op::PutById { obj, atom, .. } if !is_length(prep, atom) => (obj, (atom, Part::Store)),
            Op::JNullish { cond, .. } if let Some(part) = body.part(i) => (cond, part),
            _ => continue,
        };
        let web = root[webs.input[i][&obj]];
        *uses.entry(web).or_default() += 1;
        let of = fields.entry(web).or_default();
        let next = of.len();
        of.entry(key).or_insert(next);
    }
    let groups: Vec<Group> = fields.into_iter().filter(|(web, of)| uses[web] > 1 || of.keys().any(|(_, part)| !matches!(part, Part::Read | Part::Store))).map(|(web, fields)| Group { web, at: vec![0; fields.len()], fields }).collect();
    let of = root.iter().map(|root| groups.iter().position(|g| g.web == *root)).collect();
    (groups, of)
}

/// Stores that build one object: the instructions from a first `PutById` to the last one, with nothing
/// between them that can leave the generated code.
pub(super) struct Run { pub puts: Vec<usize>, pub web: usize }

pub(super) fn runs(fa: &FuncAnalysis, webs: &Webs) -> BTreeMap<usize, Run> {
    let mut found = BTreeMap::new();
    let mut i = 0;
    while i < fa.insts.len() {
        let Op::PutById { obj, .. } = fa.insts[i].op else { i += 1; continue };
        let web = webs.input[i][&obj];
        let mut puts = vec![i];
        for (j, inst) in fa.insts.iter().enumerate().skip(i + 1) {
            if fa.cfg_label_pcs.contains(&inst.pc) || webs.output[j].values().any(|&w| w == web) { break; }
            match inst.op {
                Op::PutById { obj, .. } if webs.input[j][&obj] == web => puts.push(j),
                Op::Mov { .. } | Op::LoadUndef(_) | Op::LoadNull(_) | Op::LoadTrue(_) | Op::LoadFalse(_) | Op::LoadZero(_) | Op::LoadI8 { .. }
                    | Op::LoadThis(_) | Op::GetUpval { .. } | Op::GetUpvals { .. } | Op::LoadCell { .. } => {}
                _ => break,
            }
        }
        let next = puts[puts.len() - 1] + 1;
        // Only constructors add one property after another often.
        let mut from = web;
        while let &[d] = webs.defs[from].as_slice() && let Some(Op::Mov { src, .. }) = fa.insts.get(d).map(|i| i.op) { from = webs.input[d][&src]; }
        let this = matches!(webs.defs[from].as_slice(), &[d] if d != usize::MAX && matches!(fa.insts[d].op, Op::LoadThis(_)));
        if this && puts.len() > 2 { found.insert(i, Run { puts, web }); }
        i = next;
    }
    found
}

/// What is known before an instruction of the object of a group: that its view is right for the shape, or only for the
/// planned fields, and that it needs no write barrier. A call can change that. `Seen` stays: the view was right before.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Fact { View, Plan, Kept, Seen, May }
pub(super) type Facts = BTreeSet<(usize, Fact)>;

#[allow(clippy::too_many_arguments)]
pub(super) fn facts(leaves: &[bool], body: &Body, webs: &Webs, groups: &[Group], group: &[Option<usize>], in_run: &BTreeSet<usize>, alone: &BTreeSet<usize>, plain: &BTreeSet<usize>) -> (Vec<Facts>, Vec<Facts>, Vec<Vec<usize>>, BTreeSet<usize>) {
    let (fa, n) = (&body.fa, body.fa.insts.len());
    let live: Vec<BTreeSet<usize>> = (0..n).map(|i| across(fa, webs, i).into_iter().filter_map(|w| group[w]).collect()).collect();
    let mut before: Vec<Option<Facts>> = vec![None; n];
    let mut after = vec![Facts::new(); n];
    before[0] = Some(Facts::new());
    for h in &fa.handlers { before[fa.pc_to_idx[&(h.handler_pc as usize)]] = Some(Facts::new()); }
    let mut todo: BTreeSet<usize> = (0..n).filter(|&i| before[i].is_some()).collect();
    while let Some(i) = todo.pop_first() {
        let mut known = before[i].clone().unwrap_or_default();
        let op = fa.insts[i].op;
        let mut found = |obj: u8, key: (u16, Part)| {
            let Some(g) = group[webs.input[i][&obj]] else { return };
            let planned = groups[g].fields.get(&key).is_some_and(|&k| groups[g].at[k] != 0);
            known.insert((g, if planned { Fact::Plan } else { Fact::View }));
            if groups[g].is_planned() { known.extend([(g, Fact::Plan), (g, Fact::Seen)]); }
            if key.1 == Part::Store && !plain.contains(&i) { known.insert((g, Fact::Kept)); }
        };
        match op {
            Op::GetById { obj, atom, .. } if !in_run.contains(&i) && !alone.contains(&i) => found(obj, (atom, Part::Read)),
            Op::JNullish { cond, .. } if let Some(part) = body.part(i) => found(cond, part),
            Op::PutById { obj, atom, .. } if !in_run.contains(&i) => found(obj, (atom, Part::Store)),
            _ if leaves[i] => known.retain(|(_, fact)| *fact == Fact::Seen),
            _ => {}
        }
        known.retain(|(g, _)| live[i].contains(g) && !webs.output[i].values().any(|&w| group[w] == Some(*g)));
        after[i].clone_from(&known);
        for s in op_normal_succs(op, i, n, &fa.pc_to_idx).into_iter().flatten() {
            let new = before[s].as_ref().map_or_else(|| known.clone(), |old| old & &known);
            if before[s].as_ref() != Some(&new) { before[s] = Some(new); todo.insert(s); }
        }
    }
    let mut before: Vec<Facts> = before.into_iter().map(Option::unwrap_or_default).collect();
    let mut reset = vec![Vec::new(); n];
    let mut used = BTreeSet::new();
    if fa.handlers.is_empty() {
        let mut may = vec![BTreeSet::<usize>::new(); n];
        let mut work: BTreeSet<usize> = (0..n).collect();
        while let Some(i) = work.pop_first() {
            let mut s = may[i].clone();
            let op = fa.insts[i].op;
            let acc = match op {
                Op::GetById { obj, .. } if !in_run.contains(&i) && !alone.contains(&i) => group[webs.input[i][&obj]],
                Op::PutById { obj, .. } if !in_run.contains(&i) => group[webs.input[i][&obj]],
                Op::JNullish { cond, .. } if body.part(i).is_some() => group[webs.input[i][&cond]],
                _ => None,
            };
            if let Some(g) = acc.filter(|&g| groups[g].all_planned()) { s.insert(g); }
            // A guarded call may bypass the spill and reload. Its fast edge
            // keeps the view, so a later slow edge must still invalidate it.
            // @ref LLP 0024#2414-planned-offsets — only a redefinition kills this possibility.
            s.retain(|&g| live[i].contains(&g) && !webs.output[i].values().any(|&w| group[w] == Some(g)));
            for t in op_normal_succs(op, i, n, &fa.pc_to_idx).into_iter().flatten() {
                if !s.is_subset(&may[t]) { may[t].extend(&s); work.insert(t); }
            }
        }
        for i in 0..n {
            for &g in &may[i] {
                if !before[i].contains(&(g, Fact::Plan)) { before[i].insert((g, Fact::May)); used.insert(g); }
            }
        }
        for i in 0..n {
            for &g in &used {
                let redef = webs.output[i].values().any(|&w| group[w] == Some(g));
                if redef { reset[i].push(g); }
                else if (may[i].contains(&g) || before[i].contains(&(g, Fact::Plan))) && live[i].contains(&g) && !after[i].contains(&(g, Fact::Plan)) {
                    after[i].insert((g, Fact::May));
                }
            }
        }
    }
    // Prune group facts that no reachable future instruction consumes, avoiding dead `ln_again`/`ln_planned`/`ln_remember` calls.
    let mut need_in = vec![BTreeSet::<usize>::new(); n];
    let mut need_out = vec![BTreeSet::<usize>::new(); n];
    let direct: Vec<Option<usize>> = (0..n).map(|i| match fa.insts[i].op {
        Op::GetById { obj, .. } | Op::PutById { obj, .. } => group[webs.input[i][&obj]],
        Op::JNullish { cond, .. } if body.part(i).is_some() => group[webs.input[i][&cond]],
        _ => None,
    }).collect();
    let mut preds = vec![Vec::new(); n];
    for i in 0..n {
        for s in op_normal_succs(fa.insts[i].op, i, n, &fa.pc_to_idx).into_iter().flatten() { preds[s].push(i); }
    }
    let mut bwork: BTreeSet<usize> = (0..n).collect();
    while let Some(i) = bwork.pop_last() {
        let mut out = BTreeSet::new();
        for s in op_normal_succs(fa.insts[i].op, i, n, &fa.pc_to_idx).into_iter().flatten() { out.extend(&need_in[s]); }
        let mut inp = out.clone();
        inp.retain(|&g| !webs.output[i].values().any(|&w| group[w] == Some(g)));
        if let Some(g) = direct[i] { inp.insert(g); }
        need_out[i] = out;
        if inp != need_in[i] {
            need_in[i] = inp;
            for &p in &preds[i] { bwork.insert(p); }
        }
    }
    for i in 0..n {
        before[i].retain(|(g, _)| need_in[i].contains(g));
        after[i].retain(|(g, _)| need_out[i].contains(g));
    }
    (before, after, reset, used)
}

/// Keys arrays from `for (k in o)` (`CallBuiltin(568)`) or `Object.keys(o)` that never escape,
/// those with a single `GetByVal` read (for flat-slot lookup), direct key webs from that read, and all key webs.
pub(super) struct ForInKeys {
    pub arrays: BTreeSet<usize>,
    pub flat: BTreeSet<usize>,
    pub direct: BTreeMap<usize, usize>,
    pub keys: BTreeMap<usize, usize>,
}

pub(super) fn for_in_keys(prep: &PreparedModule<'_>, fa: &FuncAnalysis, webs: &Webs) -> ForInKeys {
    let mut arrays = BTreeSet::new();
    let mut flat = BTreeSet::new();
    for (w, defs) in webs.defs.iter().enumerate() {
        let &[d] = defs.as_slice() else { continue };
        let is_keys = match fa.insts.get(d).map(|i| i.op) {
            Some(Op::CallBuiltin { bid: 568, .. }) => true,
            Some(Op::CallProp1 { atom, .. }) => calls::named(prep, atom) == Some(b"keys"),
            _ => false,
        };
        if !is_keys { continue; }
        let mut reads = 0usize;
        let plain = fa.insts.iter().zip(&webs.input).all(|(inst, inp)| {
            let uses = op_use_def(inst.op, fa.meta.num_regs).0;
            if !uses.iter().any(|r| inp.get(&r) == Some(&w)) { return true; }
            if matches!(inst.op, Op::GetLength { obj, .. } if inp.get(&obj) == Some(&w)) { return true; }
            if matches!(inst.op, Op::GetByVal { obj, key, .. } if inp.get(&obj) == Some(&w) && inp.get(&key) != Some(&w)) { reads += 1; return true; }
            false
        });
        if plain {
            arrays.insert(w);
            if reads == 1 { flat.insert(w); }
        }
    }
    let mut keys = BTreeMap::new();
    if arrays.is_empty() { return ForInKeys { arrays, flat, direct: BTreeMap::new(), keys }; }
    for (w, defs) in webs.defs.iter().enumerate() {
        if defs.is_empty() { continue; }
        let mut src = None;
        let ok = defs.iter().all(|&d| match fa.insts.get(d).map(|i| i.op) {
            Some(Op::GetByVal { obj, .. }) => {
                let a = webs.input[d][&obj];
                arrays.contains(&a) && *src.get_or_insert(a) == a
            }
            _ => false,
        });
        if ok && let Some(a) = src { keys.insert(w, a); }
    }
    let direct: BTreeMap<usize, usize> = keys.iter().filter(|&(_, a)| flat.contains(a)).map(|(&w, &a)| (w, a)).collect();
    let mut changed = true;
    while changed {
        changed = false;
        for (w, defs) in webs.defs.iter().enumerate() {
            if keys.contains_key(&w) || defs.is_empty() { continue; }
            let mut src = None;
            let ok = defs.iter().all(|&d| match fa.insts.get(d).map(|i| i.op) {
                Some(Op::Mov { src: r, .. }) => keys.get(&webs.input[d][&r]).is_some_and(|&a| *src.get_or_insert(a) == a),
                _ => false,
            });
            if ok && let Some(a) = src { keys.insert(w, a); changed = true; }
        }
    }
    ForInKeys { arrays, flat, direct, keys }
}
