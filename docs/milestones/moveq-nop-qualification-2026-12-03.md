# MOVEQ and NOP external qualification

Recorded 2026-12-03 from the operator's local run after PR #15 (main CI #272 successful).

Reference: SingleStepTests/m68000 revision `64b253116a3de04aaac4346c43680960dc9b67e5`, decoded `v1/MOVE.q.json` and `v1/NOP.json`.

| Instruction | Total | Passed | Failed | Excluded |
| --- | ---: | ---: | ---: | ---: |
| MOVEQ | 2500 | 1257 | 0 | 1243 |
| NOP | 2500 | 1256 | 0 | 1244 |
| Total | 5000 | 2513 | 0 | 2487 |

All reported exclusions were `trace mode outside initial qualification scope`. Both external runner tests passed in 0.24 seconds. MOVEQ reproduces the earlier milestone.

```sh
AMILEA_MOVEQ_FIXTURES="$HOME/amilea-reference/m68000/v1/MOVE.q.json" \
AMILEA_NOP_FIXTURES="$HOME/amilea-reference/m68000/v1/NOP.json" \
  cargo test --locked -p amilea-m68k --test qualification external_ \
  -- --ignored --nocapture --test-threads=1
```

These results establish architectural state agreement for the accepted cases only, not trace exception behavior, cycle accuracy, complete bus transaction equivalence, unexpected memory writes, or physical MC68000 equivalence. The NOP file SHA-256 was not supplied in the reported output.

Next: expand explicit opcode-family selection to register-direct arithmetic and logical instructions, with separate reporting and no silent exclusion of execution mismatches.
