# Account for the Search fuel change across heap caps

**Status:** Closed
**Resolution:** No longer reproduces. The 30-iteration MiniSearch guest, with its clock replaced by a constant, costs 41,308,840 units in all 26 runs: interpreter, JIT, ordinary and compact AOT, heap caps of 17, 24, 40, 64 MiB and the default, and steps of 4,096, 9,997 and 1,000,003. The output is Node's in each. Measured on Linux x86-64.
**Systems:** VM, AOT, Fuel
**Author:** Codex
**Date:** 2026-12-22

Compile the 30-iteration MiniSearch guest from the LLP 0024 application
comparison at `4101e7de`. Use the same release AOT executable twice,
first with `--print-fuel`, then with `--print-fuel --max-heap-mb 40`.
The frozen `search-etl-minisearch.mjs` has SHA-256
`946fac5ec473aa2d5dba2084afe459d202dc7a1867021c871ca602459d73db72`.
All thirty result strings agree with Node. The default run charges
40,712,140 units and the 40 MiB run charges 40,712,139.

Changing the collection schedule can also shift the count by one
when the guest still reads the timer and serializes constant timing
values. Compare the first diverging charge across refills and
collections. Check the same input under both caps before attributing
fuel changes to an optimization. The local research archive keeps
`gc/base-fuel.jsonl` and `gc/fuel.jsonl`.
