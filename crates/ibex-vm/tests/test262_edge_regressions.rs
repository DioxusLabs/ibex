//! Regressions for spec edges that upstream test262 caught on 2026-12-17.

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
