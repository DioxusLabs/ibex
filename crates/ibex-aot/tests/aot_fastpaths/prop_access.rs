/// One-compare own-slot hits and cached keyed getters agree with the interpreter.
#[test]
fn aot_property_access_parity_ubsan() {
    let src = r##"
// One shape, several inline capacities, overflow slots, zero-capacity literals.
function grow(o) { o.a = 1; o.b = "s"; o.c = null; o.d = 2.5; return o; }
function Ctor() { grow(this); }
const read = o => "" + o.a + o.b + o.c + o.d;
function write(o, v) { o.a = v; o.d = v; return o; }
// Receivers whose own properties live in a side object of the same shape as an ordinary object.
const fn = grow(function () {}), arr = grow([1, 2]);
const getters = {};
Object.defineProperty(getters, "x", { get() { return this.y + 1; }, enumerable: true, configurable: true });
getters.y = 1;
Object.defineProperty(getters, "t", { get() { throw new Error("boom " + this.y); }, configurable: true });
Object.defineProperty(getters, "w", { set(v) {}, configurable: true });
const key = (o, k) => o[k];
function accessProp(k) { return this[k]; }
const bound = () => accessProp.call(getters, "x");
let out = "";
for (let i = 0; i < 60; i++) {
    const os = [grow({}), grow({ a: 0 }), grow({ a: 0, b: 0, c: 0, d: 0 }), new Ctor(), fn, arr, grow(Object.create({ z: 1 }))];
    for (const o of os) out = out.slice(-4000) + read(o) + read(write(o, i & 1 ? i : { toString() { return "o" + i; } }));
    getters.y = i;
    out += key(getters, "x") + ":" + bound() + key(getters, "w") + ("x" in getters) + Object.prototype.hasOwnProperty.call(getters, "t");
    try { key(getters, "t"); } catch (e) { out += e.message; }
    if (i === 30) Object.defineProperty(getters, "x", { value: 7, configurable: true, writable: true });
    if (i === 40) delete getters.x;
    if (i === 50) getters.__defineGetter__("x", () => "again");
}
print(out);
"##;
    super::in_op::check_parity("prop_access", src);
}

#[test]
fn named_leaf_getters_recheck_the_capture_and_charge_each_entry() {
    super::in_op::check_parity("named_leaf", r#"
        function make(box) {
            return {get value() { return box[1]; }, get execute() { return box[2]; }};
        }
        function read(o) { print(o.value, o.execute(o, 1, 2, 3)); }
        const box = [0, "a", function(target) { return this === target; }];
        const p = make(box), child = Object.create(p);
        for (let i = 0; i < 10; ++i) {
            box[1] = "item" + i;
            read(p);
            read(child);
        }
        box[2] = function() { return "new"; };
        delete box[1];
        read(p);
        let hits = 0;
        Object.defineProperty(box, 1, {get() { return ++hits; }});
        Object.defineProperty(box, 2, {get() { ++hits; return () => 99; }});
        read(p);
        read(child);
        Object.defineProperty(p, "value", {get() { throw 7; }});
        try { read(p); } catch (e) { print(e, hits); }
    "#);
}

#[test]
fn cached_keyed_export_getters_charge_the_same_fuel_as_cold_reads() {
    super::in_op::check_parity("keyed_export", r#"
        const api = {}, box = [0];
        let current = 0;
        Object.defineProperty(api, "left", { get: () => box[0] });
        Object.defineProperty(api, "right", { get: () => current });
        function read(o, key) { return o[key]; }
        for (let i = 0; i < 10; ++i) {
            current = 10 - i;
            box[0] = i;
            print(read(api, "left"), read(api, "right"));
        }
    "#);
}

/// @ref LLP 0024#2413-one-way-through-a-call — after an effect a read can run a getter, so a second read has to run it again.
#[test]
fn aot_compact_way_runs_a_getter_for_each_read_ubsan() {
    let src = super::compact_calls::large(
        r#"
let calls = 0;
const out = new Float64Array(32);
class Pure { constructor(x) { this.x = x; } get y() { return this.x; } }
class Counted { constructor(x) { this.x = x; } get z() { calls++; return this.x; } }
function pure(out, n, p, o) { out[n++ & 31] = 0; (o.y - o.y) - 0; for (let i = 4; i >= 0; i--) {} }
function counted(out, n, p, o) { out[n++ & 31] = 0; (o.z - o.z) - 0; for (let i = 4; i >= 0; i--) {} }
function go(f) { try { f(); } catch (e) { print(e); } }
for (let i = 0; i < 30; i++) {
    go(() => pure(out, 0, { x: 9 }, new Pure(3)));
    go(() => counted(out, 0, { x: 9 }, new Counted(3)));
}
print(calls);
"#,
    );
    super::in_op::check_parity("compact_getter_reads", &src);
}
