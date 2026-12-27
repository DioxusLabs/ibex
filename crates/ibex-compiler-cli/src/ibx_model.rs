//! `ibex3c --ibx --model <file.ibx.ts>`: run every sequence of calls a small model allows.
//!
//! A model is an ordinary Ibex TS module whose exports follow a naming convention: `modelInit`,
//! `action*`, `always*` and optionally `modelBound`. This file checks that shape and writes the C
//! call tables; `ibx_model.c` is the search.
//!
//! @ref LLP 0020.029#3-design — naming convention, exact states and verdicts

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Read as _;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use ibex_ts::ir::{BinOp, ContractKind, Expr, ExprKind, Function, LocalId, Stmt};
use ibex_ts::types::{TaKind, Ty};
use ibex_ts::{
    CEmitOptions, ContractMode, LinkedSource, Module, check_and_certify_linked, compile_c_to_binary,
    emit_c, format_diagnostics_human, link_module_path, strip_ibxm_prefix,
};

use crate::ibx_test::create_private_temp_dir;

const SEARCH_C: &str = include_str!("ibx_model.c");
/// Also catches a model call that never returns.
const TIME_LIMIT: Duration = Duration::from_secs(60);
/// `ibx_model.c` packs a function and its input combination into 12 + 20 bits.
const MAX_COMBINATIONS: u64 = 1 << 20;
const MAX_FUNCTIONS: usize = 1 << 12;

/// What one search may use. Going over either limit makes it `INCOMPLETE`.
#[derive(Clone, Copy)]
pub(crate) struct Limits {
    pub time: Duration,
    pub state_mib: u32,
}

pub(crate) const FULL: Limits = Limits { time: TIME_LIMIT, state_mib: 2048 };

/// A model that compiled, and what its search found.
pub(crate) struct Searched {
    pub linked: LinkedSource,
    pub module: Module,
    pub report: String,
    /// 0 holds, 1 violated, 3 incomplete.
    pub code: u8,
    /// For each marked statement, by byte offset in `linked.combined`: did it run?
    pub ran: BTreeMap<u32, bool>,
}

pub fn run_ibx_model(path: &Path) -> ExitCode {
    match search_model(path) {
        Ok(s) => {
            print!("{}: {}", path.display(), s.report);
            if s.code != 1 {
                print!("{}", never_ran(&s));
            }
            ExitCode::from(s.code)
        }
        Err(e) => unusable(path, "--model", &e),
    }
}

pub(crate) fn unusable(path: &Path, flag: &str, why: &str) -> ExitCode {
    eprintln!("ibex3c --ibx {flag}: {}: {why}", path.display());
    ExitCode::from(2)
}

pub(crate) fn search_model(path: &Path) -> Result<Searched, String> {
    let linked = link_module_path(path).map_err(|d| format_diagnostics_human(&d))?;
    let checked = check_and_certify_linked(&linked, false).map_err(|d| format_diagnostics_human(&d))?;
    let model = Compiled::new(&checked.module, linked.combined.len())?;
    let (report, code) = run_search(&model.search_c(FULL), FULL)?;
    let (report, idle) = report.split_once("@never").unwrap_or((&report, ""));
    let mut ran: BTreeMap<u32, bool> = model.marks.iter().map(|&m| (m, true)).collect();
    ran.extend(idle.split_whitespace().filter_map(|n| n.parse().ok()).map(|n: u32| (n, false)));
    Ok(Searched { report: report.to_owned(), code, ran, linked, module: checked.module })
}

/// `file` relative to the working directory when it is inside it.
pub(crate) fn shorten<'f>(file: &'f str, here: &Path) -> &'f str {
    Path::new(file).strip_prefix(here).ok().and_then(Path::to_str).unwrap_or(file)
}

/// Statements of directly imported modules that no call reached, as line ranges per function.
///
/// @ref LLP 0020.031#31-code-that-never-ran — reported after the verdict, never part of it
fn never_ran(s: &Searched) -> String {
    let mut starts: Vec<(u32, &str)> = s.module.functions.iter().map(|f| (f.span, f.name.as_str())).collect();
    starts.sort_unstable();
    let here = std::env::current_dir().unwrap_or_default();
    let mut out = String::new();
    let mut current = None;
    let mut open = false; // the previous statement did not run either
    let mut last = 0;
    for (&at, &ran) in &s.ran {
        let Some((file, line, _)) = s.linked.locate_in_direct_import(at) else {
            continue;
        };
        let owner = starts.partition_point(|&(start, _)| start <= at);
        if current != Some(owner) {
            open = false;
        }
        if ran {
            open = false;
            continue;
        }
        if current != Some(owner) {
            let name = owner.checked_sub(1).map_or("?", |i| strip_ibxm_prefix(starts[i].1));
            let end = if current.is_some() { "\n" } else { "" };
            let _ = write!(out, "{end}  never ran: {name} in {}, line {line}", shorten(file, &here));
            current = Some(owner);
        } else if open {
            // Extend the range in place: drop the old end if there was one.
            let from = out.rfind([' ', '-']).unwrap_or(0);
            if out[from..].starts_with('-') {
                out.truncate(from);
            }
            if line != last {
                let _ = write!(out, "-{line}");
            }
        } else if line != last {
            let _ = write!(out, ", {line}");
        }
        open = true;
        last = line;
    }
    if current.is_some() {
        out.push('\n');
    }
    out
}

pub(crate) struct Buffer {
    pub name: String,
    pub kind: TaKind,
    pub len: i32,
}

pub(crate) struct Input {
    pub name: String,
    pub lo: i128,
    pub count: u64,
    pub is_bool: bool,
}

/// A checked model as C: the compiled module, then `State`, `print_buffers`, one `call<k>` per export
/// and the `FNS` table.
pub(crate) struct Compiled {
    pub c: String,
    pub state: Vec<Buffer>,
    /// Name and inputs of each export: `modelInit`, `modelBound` if there is one, actions, rules.
    pub fns: Vec<(String, Vec<Input>)>,
    pub first_action: usize,
    pub first_always: usize,
    marks: Vec<u32>,
}

impl Compiled {
    /// `mark_bytes` is the source length if statements should be marked as they run, or 0.
    pub fn new(module: &Module, mark_bytes: usize) -> Result<Self, String> {
        compile_model(module, mark_bytes)
    }

    pub fn search_c(&self, limits: Limits) -> String {
        let marks: Vec<String> = self.marks.iter().map(u32::to_string).collect();
        format!(
            "{}\n#define MAX_BYTES ((size_t){} << 20)\n#define MARK_COUNT {}\nstatic const uint32_t MARKS[] = {{{}}};\n{}\n{SEARCH_C}",
            self.c,
            limits.state_mib,
            marks.len(),
            if marks.is_empty() { "0".to_owned() } else { marks.join(",") },
            if marks.is_empty() { "static uint8_t ibx_ran[1];" } else { "" },
        )
    }
}

fn compile_model(module: &Module, mark_bytes: usize) -> Result<Compiled, String> {
    let (mut inits, mut bounds, mut actions, mut always) = (vec![], vec![], vec![], vec![]);
    for f in module.functions.iter().filter(|f| f.exported) {
        match f.name.as_str() {
            "modelInit" => inits.push(f),
            "modelBound" => bounds.push(f),
            n if n.starts_with("action") => actions.push(f),
            n if n.starts_with("always") => always.push(f),
            n => {
                return Err(format!(
                    "`{n}` is exported but is not `modelInit`, `modelBound`, `action*` or `always*`"
                ));
            }
        }
    }
    let Some(&init) = inits.first() else {
        return Err("a model must export `modelInit`".into());
    };
    if actions.is_empty() || always.is_empty() {
        return Err("a model must export at least one `action*` and one `always*` function".into());
    }
    let state = state_buffers(init)?;
    let first_action = 1 + bounds.len();
    let first_always = first_action + actions.len();
    let fns: Vec<&Function> = inits.into_iter().chain(bounds).chain(actions).chain(always).collect();
    if fns.len() > MAX_FUNCTIONS {
        return Err(format!("a model may export at most {MAX_FUNCTIONS} functions"));
    }

    let opts = CEmitOptions {
        emit_main: false,
        symbol_prefix: String::new(),
        fast_build: true,
        ubsan: false,
        contracts: ContractMode::Check,
        mark_statements: mark_bytes > 0,
    };
    let mut c = String::new();
    if mark_bytes > 0 {
        let _ = writeln!(c, "#include <stdint.h>\nstatic uint8_t ibx_ran[{mark_bytes}];");
    }
    c.push_str(&emit_c(module, &opts));
    let mut marks: Vec<u32> = c
        .split("ibx_ran[")
        .skip(2)
        .filter_map(|rest| rest.split_once("] = 1;")?.0.parse().ok())
        .collect();
    marks.sort_unstable();
    marks.dedup();
    c.push_str("\n#include <stdio.h>\n#include <stdlib.h>\n#include <string.h>\n\ntypedef struct {\n");
    for (i, b) in state.iter().enumerate() {
        let _ = writeln!(c, "    {} b{i}[{}];", b.kind.c_elem(), b.len);
    }
    c.push_str(
        "} State;\n\nstatic void print_buffers(const State *s, const State *before) {\n    (void)before;\n",
    );
    for (i, b) in state.iter().enumerate() {
        let _ = writeln!(
            c,
            "    if (!before || memcmp(s->b{i}, before->b{i}, sizeof s->b{i})) {{\n        printf(\"      {} = [\");\n        for (int i = 0; i < {}; i++) printf(\"%s%lld\", i ? \", \" : \"\", (long long)s->b{i}[i]);\n        printf(\"]\\n\");\n    }}",
            b.name, b.len
        );
    }
    c.push_str(
        "}\n\ntypedef struct { const char *name; int64_t lo; uint32_t count; int is_bool; } Arg;\ntypedef struct {\n    const char *label;\n    uint32_t (*call)(State *, const int64_t *, uint8_t *, const char **);\n    const Arg *args;\n    int arg_count;\n    uint32_t combinations;\n} Fn;\n\n",
    );

    let mut table = String::new();
    let mut max_args = 1;
    let mut checked = Vec::new();
    for (k, f) in fns.iter().enumerate() {
        let inputs = check_signature(f, k, first_action, first_always, &state)?;
        max_args = max_args.max(inputs.len());
        let mut combinations = 1u64;
        let _ = write!(c, "static const Arg args{k}[] = {{");
        for Input { name, lo, count, is_bool } in &inputs {
            combinations = combinations.saturating_mul(*count);
            let _ = write!(c, "{{\"{name}\", {lo}, {count}u, {}}}, ", u8::from(*is_bool));
        }
        if combinations > MAX_COMBINATIONS {
            return Err(format!(
                "`{}` has more than {MAX_COMBINATIONS} input combinations; narrow its `Ranged` inputs",
                f.name
            ));
        }
        c.push_str("{NULL, 0, 0, 0}};\n");
        let _ = write!(
            c,
            "static uint32_t call{k}(State *s, const int64_t *a, uint8_t *r, const char **msg) {{\n    (void)a;\n    (void)r;\n    return ibx_{}(",
            f.name
        );
        for (i, b) in state.iter().enumerate() {
            let _ = write!(c, "s->b{i}, {}, ", b.len);
        }
        for (i, &p) in f.params[state.len()..].iter().enumerate() {
            let ty = match f.locals[p.0 as usize].ty {
                Ty::Bool => "uint8_t",
                Ty::U32 => "uint32_t",
                _ => "int32_t",
            };
            let _ = write!(c, "({ty})a[{i}], ");
        }
        c.push_str(if k == 0 { "msg);\n}\n" } else { "r, msg);\n}\n" });
        let _ = writeln!(
            table,
            "    {{\"{}\", call{k}, args{k}, {}, {combinations}u}},",
            f.name,
            inputs.len()
        );
        checked.push((f.name.clone(), inputs));
    }
    let _ = write!(
        c,
        "\nstatic const Fn FNS[] = {{\n{table}}};\n#define FN_COUNT {}\n#define HAS_BOUND {}\n#define FIRST_ACTION {first_action}\n#define FIRST_ALWAYS {first_always}\n#define MAX_ARGS {max_args}\n",
        fns.len(),
        first_action - 1
    );
    Ok(Compiled { c, state, fns: checked, first_action, first_always, marks })
}

/// The state is `modelInit`'s leading buffers; its `requires(buf.length === N)` fix their sizes.
fn state_buffers(init: &Function) -> Result<Vec<Buffer>, String> {
    let mut lens = Vec::new();
    for stmt in &init.body {
        if let Stmt::Contract { kind: ContractKind::Requires, cond, .. } = stmt {
            collect_lengths(cond, &mut lens);
        }
    }
    let mut out = Vec::new();
    for (i, &p) in init.params.iter().enumerate() {
        let Ty::TypedArray(kind) = init.locals[p.0 as usize].ty else {
            break;
        };
        let name = param_name(init, i);
        if matches!(kind, TaKind::F32 | TaKind::F64) {
            return Err(format!("state buffer `{name}` holds floats; model state must be integers"));
        }
        let Some(&(_, len)) = lens.iter().find(|(id, n)| *id == p && *n > 0) else {
            return Err(format!(
                "`modelInit` must fix the size of `{name}` with `requires({name}.length === N)`"
            ));
        };
        out.push(Buffer { name, kind, len });
    }
    if out.is_empty() {
        return Err("`modelInit` must take the state buffers as its first parameters".into());
    }
    Ok(out)
}

fn collect_lengths(e: &Expr, out: &mut Vec<(LocalId, i32)>) {
    let ExprKind::Bin { op, left, right } = &e.kind else {
        return;
    };
    match (op, &left.kind, &right.kind) {
        (BinOp::And, ..) => {
            collect_lengths(left, out);
            collect_lengths(right, out);
        }
        (BinOp::Eq, ExprKind::LengthGet { buf }, ExprKind::LitI32(n)) => {
            if let ExprKind::Local(id) = buf.kind {
                out.push((id, *n));
            }
        }
        _ => {}
    }
}

/// `s.gens` for a `ViewBundle` field, `gens` for a plain parameter.
fn param_name(f: &Function, idx: usize) -> String {
    for b in &f.bundle_params {
        if let Some(field) = b.fields.iter().find(|x| x.flat_param_idx == idx) {
            return format!("{}.{}", b.name, field.path.join("."));
        }
    }
    f.locals[f.params[idx].0 as usize].name.clone()
}

/// Check one function against the convention and return its inputs.
fn check_signature(
    f: &Function,
    k: usize,
    first_action: usize,
    first_always: usize,
    state: &[Buffer],
) -> Result<Vec<Input>, String> {
    let is_action = (first_action..first_always).contains(&k);
    let same_state = f.params.len() >= state.len()
        && state.iter().enumerate().all(|(i, b)| {
            f.locals[f.params[i].0 as usize].ty == Ty::TypedArray(b.kind) && param_name(f, i) == b.name
        });
    if !same_state {
        return Err(format!("`{}` must start with the same state parameters as `modelInit`", f.name));
    }
    let want = if k == 0 { Ty::Void } else { Ty::Bool };
    if f.ret_ty != want {
        let ty = if k == 0 { "void" } else { "boolean" };
        return Err(format!("`{}` must return `{ty}`", f.name));
    }
    if k != 0 && !is_action {
        if f.params.len() != state.len() {
            return Err(format!("`{}` must take only the state", f.name));
        }
        if f.written_params.iter().any(|&w| w) {
            return Err(format!("`{}` must not write to the state", f.name));
        }
    }
    let mut inputs = Vec::new();
    for (i, &p) in f.params.iter().enumerate().skip(state.len()) {
        let local = &f.locals[p.0 as usize];
        let (lo, hi) = match (local.ty, local.range) {
            (Ty::Bool, _) => (0, 1),
            (Ty::I32 | Ty::U32, Some(r)) => r,
            _ => {
                return Err(format!(
                    "input `{}` of `{}` must be `boolean` or `Ranged<i32 | u32, Lo, Hi>`",
                    param_name(f, i),
                    f.name
                ));
            }
        };
        let count = u64::try_from(hi - lo + 1).unwrap_or(0).min(MAX_COMBINATIONS + 1);
        inputs.push(Input { name: param_name(f, i), lo, count, is_bool: local.ty == Ty::Bool });
    }
    Ok(inputs)
}

/// Compile and run the search. Returns its report and exit code: 0 holds, 1 violated, 3 incomplete.
pub(crate) fn run_search(c: &str, limits: Limits) -> Result<(String, u8), String> {
    let dir = create_private_temp_dir("ibx_model")?;
    let bin = dir.path().join("search");
    let opts = CEmitOptions { emit_main: false, fast_build: true, ..CEmitOptions::default() };
    compile_c_to_binary(c, &bin, &opts)?;
    let mut child = Command::new(&bin)
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to run the search: {e}"))?;
    let mut stdout = child.stdout.take().ok_or("search has no stdout")?;
    // Read on a thread: a long trace would otherwise fill the pipe and block the child.
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        stdout.read_to_string(&mut s).map(|_| s)
    });
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break Some(status);
        }
        if started.elapsed() > limits.time {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    let report = reader
        .join()
        .map_err(|_| "reading the search output failed".to_owned())?
        .map_err(|e| e.to_string())?;
    match status {
        None => Ok((format!("INCOMPLETE: stopped after {} s\n", limits.time.as_secs()), 3)),
        Some(s) => match s.code() {
            Some(code @ (0 | 1 | 3)) => Ok((report, code as u8)),
            _ => Err(format!("the search stopped unexpectedly ({s})")),
        },
    }
}
