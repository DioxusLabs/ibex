# A script timeout can lose the globals of a `vm` context

**Status:** Closed
**Resolution:** The globals are linked before the time limit starts, and the parent asks for the changes of a script that was stopped. Covered by `script_timeout_preserves_the_caller_and_next_turn`.
**Systems:** Node compatibility, standalone
**Author:** Claude Code
**Date:** 2026-12-28

If `runInContext` times out early, the values that the sandbox object had are gone from the context:

```js
const vm = require("vm");
const env = vm.createContext({ x: 42 });
const spin = new vm.Script("var end = Date.now() + 200; while (Date.now() < end) {}");
try { spin.runInContext(env, { timeout: 1 }); } catch (e) { console.log(e.code); }
console.log(vm.runInContext("typeof x", env)); // Node: number. Ibex: undefined
```

In a debug build on a busy x86-64 Linux machine, 172 to 181 of 200 tries with a timeout of 1 to 3 ms
lost `x`. The timeout probably also covers the time that it takes to copy the sandbox into the
context, in `crates/ibex-standalone/src/host/script_context.rs`. That copy should be complete before
the clock starts, or be done again after a timeout.

`vm::script_timeout_preserves_the_caller_and_next_turn` in `pass12_cli` fails for this reason if the
machine is slow enough that its timeout of 10 ms ends during the copy.
