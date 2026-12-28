# Compact AOT code charges less fuel than the interpreter in one program

**Status:** Closed
**Resolution:** Inlined compact code read a property once where the program reads it twice after an effect, so a getter ran once. That was also a wrong result when the getter had side effects. A read after an effect is no longer reused. Covered by `aot_compact_way_runs_a_getter_for_each_read_ubsan`.
**Systems:** AOT, Fuel
**Author:** Claude Code
**Date:** 2026-12-28

This program spends 389 fuel in the interpreter and in ordinary AOT code, but 359 in compact code.
That is one less for each call of `f0`:

```js
function f0(out, n, p0, p1, p2, k3, k5, k7) {
  let v8 = 4294967295;
  out[n++ & 31] = v8 - 0;
  p2[0] = (k5.z - k5.z) - 0;
  for (let i = 4; i >= 0; i--) {}
}
class P {
  constructor(x, y) { this.x = x; this.y = y; }
  get z() { return this.x; }
  set z(v) { this.y = v; }
  sum(k) { return this.x + k; }
}
const out = new Float64Array(32);
function show(v) { return typeof v === "number" ? (Object.is(v, -0) ? "-0" : String(v)) : typeof v + " " + String(v); }
function go(tag, f, keep) {
  let r;
  try { r = show(f()); } catch (e) { r = "threw " + (e instanceof Error ? e.name : show(e)); }
}
for (let i = 0; i < 30; i++) go("f0", () => f0(out, 0, -3, { x: 0.5, y: -1, z: 9 }, [1.25, -0, NaN, 4.5, 1e9], [3, 1, 2, -5, 100], new P(3, 0.5), new Float64Array([0.5, -0, NaN, 3])), i === 3);
```

```sh
ibex3c fd.js -o fd.ibc && ibex3 --print-fuel fd.ibc
IBEX_AOT_LEAN=1 ibex3c --aot fd.js -o fd && ./fd --print-fuel
```

The output is the same. It happens on x86-64 Linux at `dab0667b`, and also with #336, #337 and #339.
The cause is not known. Smaller programs with the same `f0` and a simpler caller spend the right fuel,
so inlining probably has a part in it.

`scripts/fuzz-diff.mjs` can't find this. It starts its hot programs with `--no-lockdown`, and compact
code only runs in a realm that is locked down. This came from 600 of those programs, run without that
option and without the lines that replace a builtin. The other 599 spent the same fuel.
