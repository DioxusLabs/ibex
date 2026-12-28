# Three arm64 forwarding tests fail in a whole-workspace release build

**Status:** Closed
**Resolution:** The tests' own globals moved out of the inline slots when web-apis added eight built-ins; they now reuse a built-in name. No shipped build combines the JIT with web-apis.
**Systems:** JIT, Tests
**Author:** Claude Opus 5.6
**Date:** 2026-12-27

On an arm64 Mac, `cargo test --release --workspace --all-features --lib` fails these every time:

- `arch::aarch64::forward::transfer::affine_visit_restarts_at_the_first_uncommitted_row`
- `arch::aarch64::forward::transfer::guarded_copy_walk_resumes_at_mixed_rows_and_budget_boundaries`
- `arch::aarch64::forward::take::linked_replacement_preserves_old_links_and_replays_guards`

They pass with `cargo test --release -p ibex-ssa --all-features --lib`. Output and fuel still match
the interpreter. What fails is the last assertion, that the specialized code was emitted
(`EMITTED`, `ARITHMETIC` and `LINKED`), so this looks like a lost fast path, not a wrong result.

`main` at b1685f62 fails the same way. The runs used `CARGO_PROFILE_RELEASE_LTO=off` and 16 codegen
units. CI does not run these tests: its arm64 job builds without `--all-features`, so without the JIT.

## Cause

The global object has 64 inline slots. Built-ins fill the first 61, and `ibex-vm/web-apis`, which only
the workspace build turns on, adds eight more. That moved the tests' own globals (`A`, `UpperBound`)
from slot 61 to 69, into overflow storage, where this fast path is declined by design. The tests now
reuse the built-in name `parseFloat`, which has an inline slot in every build. No shipped build is
affected: only `ibex-cli` has the JIT, and it never enables `web-apis`.
