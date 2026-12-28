# RegExp rejects `\p{` without the `u` flag

**Status:** Closed
**Resolution:** Without `u` or `v`, `\p` and `\P` are now always the letters p and P.
**Systems:** VM, RegExp
**Author:** Claude Code
**Date:** 2026-12-28

Without the `u` or `v` flag, `\p` and `\P` stand for the letters p and P, also before a `{`. Ibex throws
a SyntaxError there instead:

```js
console.log(/\p{L}/.test("p{L}"));  // Node: true
console.log(/\P{2}/.test("PP"));    // Node: true
console.log(/[\p{L}]/.test("L"));   // Node: true
```

```
ibex3: SyntaxError: Unicode property escapes require the 'u' flag in RegExp
```

`\p` without a `{` already works. highlight.js has such a pattern, so a program that imports it does
not start. Seen at `277e7721` in the interpreter and in AOT builds.

`crates/ibex-vm/src/regexp_parse.rs` read a property when `self.unicode()` was true *or* the next
character was `{`, once for a class and once outside of one. `FLAG_U` is also set for `v`, so
`self.unicode()` alone is enough. A test in `crates/ibex-vm/tests/p5_integration.rs` expected the error.
