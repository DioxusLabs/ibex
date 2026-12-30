//! Regressions for spec edges that upstream test262 caught.

use ibex_compile::{CompileOptions, compile_source};
use ibex_vm::{Vm, VmConfig};

fn run_js(src: &str, gc_stress: bool) -> String {
    let wrapped = format!("globalThis.__out = (() => {{ {src} }})();");
    let ibc = compile_source(&wrapped, &CompileOptions::default()).expect("compile");
    let mut vm = Vm::new(VmConfig { lockdown: false, ..VmConfig::default() }).expect("vm");
    if gc_stress {
        vm.heap.gc_stress = true;
        vm.state.gc_stress = 1;
    }
    vm.run_module(ibc).expect("run_module");
    let res = vm.get_global("__out");
    vm.format_value(res)
}

fn check(src: &str, expected: &str) {
    assert_eq!(run_js(src, false), expected);
    assert_eq!(run_js(src, true), expected);
}

#[test]
fn group_by_steps_lazily_and_closes_the_iterator_when_the_callback_fails() {
    check(
        r#"
        let closed = 0, nexts = 0;
        const endless = { [Symbol.iterator]() { return {
            next() { nexts++; return { value: nexts, done: false }; },
            return() { closed++; return {}; },
        }; } };
        const caught = [];
        for (const group of [Object.groupBy, Map.groupBy]) {
            try { group(endless, v => { if (v % 3 === 0) throw new RangeError("stop"); return v; }); }
            catch (e) { caught.push(e.name); }
        }
        let keyClosed = 0;
        const one = { [Symbol.iterator]() { return {
            next() { return { value: 1, done: false }; },
            return() { keyClosed++; return {}; },
        }; } };
        try { Object.groupBy(one, () => ({ toString() { throw new TypeError("key"); } })); }
        catch (e) { caught.push(e.name); }
        function* gen() { yield 1; yield 2; yield 3; }
        const obj = Object.groupBy(gen(), v => (v & 1 ? "odd" : "even"));
        const map = Map.groupBy([1, 2, 3], v => v & 1);
        return `${caught}|${closed}:${nexts}:${keyClosed}|${obj.odd}:${obj.even}|${map.get(1)}:${map.get(0)}`;
        "#,
        "RangeError,RangeError,TypeError|2:6:1|1,3:2|1,3:2",
    );
}

#[test]
fn split_never_asks_a_primitive_separator_for_symbol_split() {
    check(
        r#"
        let asked = 0;
        for (const proto of [Number.prototype, String.prototype, Boolean.prototype]) {
            Object.defineProperty(proto, Symbol.split, { get() { asked++; return undefined; }, configurable: true });
        }
        const custom = { [Symbol.split](s, lim) { return ["custom", s, lim]; } };
        return `${"a1b1c".split(1)}|${"a,b".split(",")}|${"atrueb".split(true)}|${"x".split(custom, 2)}|${asked}`;
        "#,
        "a,b,c|a,b|a,b|custom,x,2|0",
    );
}

#[test]
fn unicode_exec_starting_inside_a_surrogate_pair_matches_the_whole_pair() {
    check(
        r#"
        const str = "😀😁";
        const out = [];
        for (const [re, at] of [[/./gu, 1], [/./uy, 1], [/./gu, 3], [/(.)/gud, 1]]) {
            re.lastIndex = at;
            const m = re.exec(str);
            out.push(`${m.index}-${re.lastIndex}-${m[0].length}${m.indices ? "-" + m.indices[1] : ""}`);
        }
        const plain = /./g;
        plain.lastIndex = 1;
        const tested = /./gu;
        tested.lastIndex = 1;
        return `${out.join(" ")}|${plain.exec(str).index}|${tested.test(str)}:${tested.lastIndex}`;
        "#,
        "0-2-2 0-2-2 2-4-2 0-2-2-0,2|1|true:2",
    );
}

#[test]
fn typed_array_slice_into_an_overlapping_species_view_copies_front_to_back() {
    check(
        r#"
        const out = [];
        for (const TA of [Uint8Array, Int32Array, Float64Array]) {
            const ta = new TA([10, 20, 30, 40, 50, 60]);
            ta.constructor = { [Symbol.species]: function () { return new TA(ta.buffer, 2 * TA.BYTES_PER_ELEMENT); } };
            out.push(Array.from(ta.slice(1, 4)).join(","));
            const back = new TA([10, 20, 30, 40, 50, 60]);
            back.constructor = { [Symbol.species]: function () { return new TA(back.buffer, 0, 4); } };
            out.push(Array.from(back.slice(2, 5)).join(","));
        }
        return out.join("|");
        "#,
        "20,20,20,60|30,40,50,40|20,20,20,60|30,40,50,40|20,20,20,60|30,40,50,40",
    );
}

// Found by comparing generated programs with Node. The interpreter, JIT and AOT all agreed on NaN.
#[test]
fn math_functions_convert_objects_and_reject_bigints_and_symbols() {
    check(
        r#"
        const out = [];
        for (const name of ["sign", "cbrt", "tan", "asin", "acos", "atan", "log2", "log10"]) {
            const f = Math[name];
            const calls = [];
            const one = { valueOf() { calls.push(name); return 1; } };
            const rejects = [1n, Symbol()].every((v) => {
                try { f(v); return false; } catch (e) { return e instanceof TypeError; }
            });
            let thrown;
            try { f({ valueOf() { throw "stop"; } }); } catch (e) { thrown = e; }
            const same = Object.is(f(one), f(1)) && Object.is(f([1]), f(1)) && Object.is(f([]), f(0));
            if (!same || !rejects || thrown !== "stop" || calls.length !== 1) out.push(name);
        }
        out.push(Object.is(Math.sign(-0), -0), Number.isNaN(Math.sign()));
        return out.join();
        "#,
        "true,true",
    );
}

#[test]
fn atan2_converts_y_then_x_and_keeps_x_alive() {
    check(
        r#"
        const order = [];
        const arg = (name, value) => ({ valueOf() {
            order.push(name);
            for (let i = 0; i < 200; i++) order.last = [i, {}]; // give the collector work
            return value;
        } });
        const r = Math.atan2(arg("y", 1), arg("x", 1));
        let thrown = "";
        try { Math.atan2({ valueOf() { throw "y"; } }, arg("late", 1)); } catch (e) { thrown = e; }
        return [r === Math.atan2(1, 1), order.join(""), thrown].join();
        "#,
        "true,yx,y",
    );
}

#[test]
fn apply_converts_an_array_like_length() {
    check(
        r#"
        const like = (length) => ({ length, 0: 1, 1: 5, 2: 9 });
        let thrown = "";
        try { Math.max.apply(null, like({ valueOf() { throw "len"; } })); } catch (e) { thrown = e; }
        return [Math.max.apply(null, like({ valueOf() { return 2; } })),
            Reflect.apply(Math.max, null, like([2])), Math.max.apply(null, like("3")), thrown].join();
        "#,
        "5,5,9,len",
    );
}

/// Runs `src` with `console.log` lines collected, until no job is left.
fn check_log(src: &str, expected: &str) {
    for gc_stress in [false, true] {
        let wrapped = format!(
            "globalThis.__out = ''; const console = {{ log(...a) {{ globalThis.__out += a.map(String).join(' ') + '\\n'; }} }};\n{src}"
        );
        let ibc = compile_source(&wrapped, &CompileOptions::default()).expect("compile");
        let mut vm = Vm::new(VmConfig { lockdown: false, ..VmConfig::default() }).expect("vm");
        vm.heap.gc_stress = gc_stress;
        vm.state.gc_stress = u32::from(gc_stress);
        vm.run_module(ibc).expect("run_module");
        let res = vm.get_global("__out");
        assert_eq!(vm.format_value(res).trim_end(), expected, "gc_stress={gc_stress}");
    }
}

// Expected output from Node.
#[test]
fn for_in_over_a_proxy_uses_the_specified_traps() {
    check_log(
        r#"
const log = [];
const h = t => new Proxy(t, { has(t, k) { log.push("has " + String(k)); return Reflect.has(t, k); }, ownKeys(t) { log.push("ownKeys"); return Reflect.ownKeys(t); },
  getOwnPropertyDescriptor(t, k) { log.push("gopd " + String(k)); return Reflect.getOwnPropertyDescriptor(t, k); }, getPrototypeOf(t) { log.push("proto"); return Reflect.getPrototypeOf(t); } });
function run(name, o, del) { log.length = 0; const seen = []; for (const k in o) { seen.push(k); if (del) delete del.b; } console.log(name, seen.join(), "|", log.join()); }
run("own", h({ a: 1, b: 2 }));
{ const t = { a: 1, b: 2, c: 3 }; run("deleted", h(t), t); }
{ const t = Object.defineProperty({ a: 1 }, "hid", { value: 1, enumerable: false, configurable: true }); run("nonenum", h(t)); }
run("inherited", Object.create(h({ a: 1, b: 2 }), { own: { value: 1, enumerable: true } }));
run("proxy of proxy", h(h({ a: 1 })));
run("array", h([7, 8]));
{ const o = { a: 1, b: 2, c: 3 }; run("plain deleted", o, o); }
run("string", "xy"); run("null", null); run("empty", h({}));
console.log("a" in h({ a: 1 }), log.at(-1));
function* g() { for (const k in h({ p: 1, q: 2 })) yield k; } console.log([...g()].join());
(async () => { let s = ""; for (const k in h({ r: 1, s: 2 })) { await 0; s += k; } console.log(s); })();
"#,
        r#"own a,b | ownKeys,proto,gopd a,gopd b
deleted a,c | ownKeys,proto,gopd a,gopd b,proto,gopd c
nonenum a | ownKeys,proto,gopd a,gopd hid
inherited own,a,b | ownKeys,proto,gopd a,gopd b
proxy of proxy a | ownKeys,ownKeys,ownKeys,gopd a,proto,proto,gopd a,gopd a,gopd a
array 0,1 | ownKeys,proto,gopd 0,gopd 1,gopd length
plain deleted a,c | 
string 0,1 | 
null  | 
empty  | ownKeys,proto
true has a
p,q
rs"#,
    );
}

// Expected output from Node.
#[test]
fn typed_array_length_uses_the_getter_its_prototype_provides() {
    check_log(
        r#"
class L extends Uint8Array { get length() { return 99; } }
class K extends Uint8Array {}
const l = new L(2), k = new K(3), u = Object.setPrototypeOf(new Uint8Array(3), null), f = new Float64Array(4);
function len(x) { return x.length; }
function sum(x) { let s = 0; for (let i = 0; i < x.length; i++) s += x[i] === undefined ? 1 : x[i]; return s; }
function fill(x) { for (let i = 0; i < x.length; i++) x[i] = i; return x.length; }
for (let i = 0; i < 300; i++) { len(f); len(k); sum(f); sum(k); fill(f); }
console.log(len(l), len(k), len(u), len(f), sum(l), sum(k), sum(u), fill(l), fill(k), k.join(), l[1], Reflect.get(l, "length"));
for (let i = 0; i < 300; i++) { len(l); sum(l); len(u); sum(u); }
console.log(len(l), sum(l), len(u), sum(u), len(k), sum(k));
Object.setPrototypeOf(l, Uint8Array.prototype); console.log(len(l), sum(l));
Object.setPrototypeOf(f, L.prototype); console.log(len(f));
"#,
        r#"99 3 undefined 4 97 0 0 99 3 0,1,2 1 99
99 98 undefined 0 3 3
2 1
99"#,
    );
}

// Expected output from Node.
#[test]
fn async_functions_and_generators_follow_a_replaced_prototype() {
    check_log(
        r#"
const AF = (async () => {}).constructor, GF = (function* () {}).constructor, AGF = (async function* () {}).constructor;
const is = (f, C) => f instanceof C;
const fs = [() => 1, async () => 1, function* () {}, async function* () {}, class {}, async function named() {}];
for (let n = 0; n < 3; n++) console.log(fs.map(f => [AF, GF, AGF, Function, Object, Array].map(C => +is(f, C)).join("")).join());
const f = Object.setPrototypeOf(async () => {}, Function.prototype);
console.log(f.constructor === Function, is(f, AF), is(f, Function), Object.getPrototypeOf(f) === Function.prototype);
const g = Object.setPrototypeOf(function* () {}, Array.prototype); console.log(is(g, GF), is(g, Array), g.map === [].map);
console.log(Object.getPrototypeOf((class extends Map {}).bind()) === Map, Object.getPrototypeOf(fs[1].bind()) === AF.prototype, Object.getPrototypeOf(fs[0].bind()) === Function.prototype);
console.log(Object.getPrototypeOf(new Proxy(() => {}, { getPrototypeOf() { return Array.prototype; } }).bind()) === Array.prototype);
const b = (class A extends Map { constructor() { super(); this.q = 1; } }).bind(null); console.log(b.name, b.length, new b().q, b.groupBy === Map.groupBy);
const np = Object.setPrototypeOf(function z(a, b) { return this.v + a + b; }, null); const nb = Function.prototype.bind.call(np, { v: 1 }, 2); console.log(Object.getPrototypeOf(nb), Reflect.apply(nb, 0, [3]), nb.name, nb.length);
"#,
        r#"000110,100110,010110,001110,000110,100110
000110,100110,010110,001110,000110,100110
000110,100110,010110,001110,000110,100110
true false true true
false true true
true true true
true
bound A 0 1 true
null 6 bound z 1"#,
    );
}

// Expected output from Node.
#[test]
fn super_in_an_arrow_function_passes_new_target() {
    check_log(
        r#"
class A { constructor(...a) { this.t = new.target?.name; this.a = a.join(); } }
class B extends A { constructor() { const f = () => super(1, 2); f(); } }
class C extends A { constructor(...x) { (() => (() => super(...x, 9))())(); } }
class D extends C { constructor() { super(5, 6); } }
class E extends A { constructor() { super(); } }
class F extends Array { constructor() { (() => super(3))(); } }
class G extends A { f = 7; constructor() { const t = () => new.target; (() => super(t().name))(); } }
abstract: { class Abs { constructor() { if (new.target === undefined || new.target === Abs) throw new TypeError("abstract"); } } class I extends Abs { constructor() { (() => super())(); } } console.log(new I() instanceof I); }
const P = new Proxy(A, { construct(t, args, nt) { return Object.assign(Reflect.construct(t, args, nt), { via: nt.name }); } });
class H extends P { constructor() { (() => super(4))(); } }
for (const X of [B, C, D, E, F, G, H]) { const o = new X(); console.log(X.name, o.t, o.a, o.length, o.f, o.via, o instanceof X); }
console.log(Reflect.construct(B, [], class Z {}).t);
class J extends A { constructor() { const f = () => super(); f(); try { f(); } catch (e) { console.log(e.name); } } } new J();
"#,
        r#"true
B B 1,2 undefined undefined undefined true
C C 9 undefined undefined undefined true
D D 5,6,9 undefined undefined undefined true
E E  undefined undefined undefined true
F undefined undefined 3 undefined undefined true
G G G undefined 7 undefined true
H H 4 undefined undefined H true
Z
ReferenceError"#,
    );
}

#[test]
fn substr_converts_the_length_when_the_start_is_past_the_end() {
    check(
        r#"
        const log = [];
        const len = { valueOf() { log.push("len"); return 1; } };
        const bad = { valueOf() { throw new RangeError("len"); } };
        const at = (s, start, length) => { try { return `"${s.substr(start, length)}"`; } catch (e) { return e.name; } };
        const out = [];
        for (const [s, start] of [["", 0], ["", undefined], ["abc", 3], ["abc", Infinity], ["abc", 1]])
            out.push([at(s, start, len), at(s, start, bad), at(s, start, Symbol()), at(s, start, 1n), at(s, start, 2)].join());
        return `${out.join("|")}|${log.length}`;
        "#,
        r#""",RangeError,TypeError,TypeError,""|"",RangeError,TypeError,TypeError,""|"",RangeError,TypeError,TypeError,""|"",RangeError,TypeError,TypeError,""|"b",RangeError,TypeError,TypeError,"bc"|5"#,
    );
}

// Expected output from Node.
#[test]
fn yield_star_and_for_await_over_sync_iterables_take_the_specified_turns() {
    check_log(
        r#"
const late = async v => { await 0; return v; }, bad = async v => { await 0; throw v; };
const wait = async () => { for (let i = 0; i < 40; i++) await 0; };
async function trace(name, go) { const log = []; let on = true; const it = go(log); (async () => { for (let i = 1; i < 9 && on; i++) { await 0; log.push(i); } })(); await wait(); on = false; console.log(name, log.join()); }
const show = (log, p) => p.then(r => log.push("ok " + JSON.stringify(r)), e => log.push("err " + (e?.name ?? e)));
const src = (values, extra, log) => { let i = 0; return { [Symbol.iterator]() { return this; }, next() { return i < values.length ? { value: values[i++], done: false } : { value: "end", done: true }; }, ...extra(log) }; };
const ret = log => ({ return(v) { log.push("return"); return { value: v, done: true }; } });
async function* all(it) { try { return yield* it; } catch (e) { yield "caught " + (e?.name ?? e); } }
await trace("late", log => show(log, all([late("v")]).next()));
await trace("plain", log => show(log, all([1]).next()));
await trace("done value", log => show(log, all(src([], ret, log)).next()));
for (const mk of [bad, v => Promise.reject(v)]) {
  await trace("reject", log => show(log, all(src([mk("x")], ret, log)).next()));
  await trace("reject for-await", log => (async () => { try { for await (const x of src([mk("x")], ret, log)) log.push(x); } catch (e) { log.push("err " + e); } log.push("done"); })());
}
await trace("throw missing", log => { const it = all(src([1, 2], ret, log)); it.next().then(() => show(log, it.throw(new Error("t")))); });
await trace("throw missing, no return", log => { const it = all(src([1, 2], () => ({}), log)); it.next().then(() => show(log, it.throw(new Error("t")))); });
await trace("return", log => { const it = all(src([1, 2], ret, log)); it.next().then(() => show(log, it.return(late(5)))); });
await trace("return, none", log => { const it = all(src([1, 2], () => ({}), log)); it.next().then(() => show(log, it.return(5))); });
await trace("throw", log => { const it = all(src([1, 2], () => ({ throw(e) { log.push("throw"); return { value: late(e), done: false }; } }), log)); it.next().then(() => show(log, it.throw(6))); });
await trace("for-await break", log => (async () => { for await (const x of src([late(1), 2], ret, log)) { log.push("v" + x); break; } log.push("done"); })());
await trace("for-await", log => (async () => { for await (const x of [late(1), 2, late(3)]) log.push("v" + x); log.push("done"); })());
await trace("bad constructor", log => { const p = Promise.resolve(1); Object.defineProperty(p, "constructor", { get() { throw "c"; } }); return show(log, all(src([p], ret, log)).next()); });
await trace("async inner", log => { async function* inner() { yield 1; yield late(2); } const it = all(inner()); show(log, it.next()); show(log, it.next()); return show(log, it.next()); });
"#,
        r#"late 1,2,3,ok {"value":"v","done":false},4,5,6,7,8
plain 1,2,ok {"value":1,"done":false},3,4,5,6,7,8
done value 1,2,3,ok {"value":"end","done":true},4,5,6,7,8
reject 1,return,2,3,4,ok {"value":"caught x","done":false},5,6,7,8
reject for-await 1,return,2,err x,done,3,4,5,6,7,8
reject return,1,2,3,ok {"value":"caught x","done":false},4,5,6,7,8
reject for-await return,1,err x,done,2,3,4,5,6,7,8
throw missing 1,2,return,3,4,5,ok {"value":"caught TypeError","done":false},6,7,8
throw missing, no return 1,2,3,4,5,ok {"value":"caught TypeError","done":false},6,7,8
return 1,2,3,4,return,5,6,7,ok {"value":5,"done":true},8
return, none 1,2,3,4,5,ok {"value":5,"done":true},6,7,8
throw 1,2,throw,3,4,5,6,ok {"value":6,"done":false},7,8
for-await break 1,2,v1,return,3,4,done,5,6,7,8
for-await 1,2,v1,3,4,v2,5,6,v3,7,8,done
bad constructor return,1,2,ok {"value":"caught c","done":false},3,4,5,6,7,8
async inner 1,2,ok {"value":1,"done":false},3,4,5,ok {"value":2,"done":false},6,7,ok {"done":true},8"#,
    );
}
