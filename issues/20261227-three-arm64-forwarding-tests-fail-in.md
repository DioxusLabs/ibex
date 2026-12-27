# Three arm64 forwarding tests fail in a whole-workspace release build

**Status:** Open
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
units. The cause is not known. The likely one is a dependency feature that only the workspace build
turns on. CI does not run these tests: its arm64 job builds without `--all-features`, so without the JIT.
