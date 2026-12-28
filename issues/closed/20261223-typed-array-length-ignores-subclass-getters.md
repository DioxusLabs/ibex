# Typed array length ignores subclass getters and removed prototypes

**Status:** Closed
**Resolution:** Setting a prototype whose `length` isn't the native getter marks the view, and the direct reads of the length skip marked views. Defining such a getter on the prototype after the view was made still isn't noticed. Covered by `typed_array_length_uses_the_getter_its_prototype_provides`.
**Systems:** ibex-vm
**Author:** Charlie Cheever
**Date:** 2026-12-23

The interpreter's `x.length` fast path answers from the typed array cell
without checking the prototype. `Reflect.get(x, "length")` is correct.

```js
class L extends Uint8Array { get length() { return 99; } }
new L(2).length;                 // Node: 99, Ibex: 2
const u = Object.setPrototypeOf(new Uint8Array(3), null);
u.length;                        // Node: undefined, Ibex: 3
```

An own `length` property works. The bug predates the subclass property cache.
`GET_LENGTH` in `crates/ibex-vm/src/dispatch_obj.inc.c` does not check
`FLAG_TA_CUSTOM_PROTO`. A check of only that flag would also send every
subclass that keeps the native `length` to the slow path.
