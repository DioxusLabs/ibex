# Compact AOT code loses array elements when a program has its own `push` method

**Status:** Closed
**Resolution:** The copy of a loop now looks at an array again after each builtin push or pop, also at calls that could be inlined.
**Systems:** AOT
**Author:** Claude Code
**Date:** 2026-12-28
**Severity:** High, a wrong result without an error in the default `--aot` build

A second `push` in a loop can overwrite the element that the first one just added:

```js
class List { push(x) { this.last = x; } }
new List().push(1);

function join(items) {
  const out = [];
  for (let i = 0; i < items.length; i++) {
    const item = items[i];
    if (i > 0) out.push({ text: "," });
    out.push(item);
  }
  return out.map((x) => x.text).join("");
}
const items = [{ text: "a" }, { text: "b" }, { text: "c" }];
let wrong = 0, last = "";
for (let i = 0; i < 200000; i++) { const s = join(items); if (s !== "a,b,c") { wrong++; last = s; } }
console.log(wrong, last); // Node: 0. ibex3c r.js --aot: 199684 abc
```

This happens at `277e7721` on macOS arm64, every time. The interpreter is right, and so is
`IBEX_AOT_LEAN=0`, which works around it. Without the class, which has nothing to do with `join`, the
result is right too. clang is not the cause: the css-tree case below is as wrong at `-O0`. The code came
with `2da0b029`.

**Cause.** The second copy of a loop (`crates/ibex-aot/src/lean_loops.rs`) keeps the length of an array in
a C variable. After a push that goes another way, `copied_inst` must mark that length as out of date with
`changed`. It asks `act` whether the instruction is a push, but `act` says `Other` for each call that has
an entry in `body.forms`. A push has one as soon as the program has a method `push` of its own that can be
inlined. The builtin then still runs, through `ln_push_in`, and the next push uses the old length. The
first calls are right because `ln_admit` takes the builtin only when no minor collection can move it.

**Fix.** The body of `act` behind its first line is now `meant`, and `copied_inst` asks that one before it
calls `changed`. `llp0024_11_own_methods_named_like_builtins_keep_array_lengths` in
`crates/ibex-aot/tests/aot_llp0024.rs` failed before.

css-tree meets this in its parser for value definitions, since it has a class `List` with `push`: valid
values of `grid-template` do not match.
