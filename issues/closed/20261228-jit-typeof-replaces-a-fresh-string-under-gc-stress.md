# JIT: `typeof` replaces a string made just before it under GC stress

**Status:** Closed
**Resolution:** `typeof` no longer allocates. Its result comes from the preallocated strings.
**Systems:** JIT, GC
**Author:** Claude Code
**Date:** 2026-12-28

If only `f` is compiled and GC stress is on, the left side of the `+` becomes the result of `typeof`:

```js
let s = "";
function f(p) { return String(-p) + (typeof p); }
for (let i = 0; i < 20; i++) s = f(100);
console.log(s); // -100number. With the settings below: numbernumber
```

```sh
ibex3c f.js -o f.ibc
IBEX_JIT_ONLY_FN=1 IBEX_GC_STRESS=1 ibex3 --jit-threshold 5 f.ibc
```

This happens on x86-64 Linux at `dab0667b`, every time. The result is correct without GC stress, and
also when all functions are compiled. The cause is not known. Something may not keep the new string
alive, or up to date, while `typeof` runs.

`scripts/fuzz-diff.mjs` found it twice, as `jit_output` and as `jit_fuel`. In the second program the
wrong string goes into a comparison, so the program takes another branch and uses other fuel.
