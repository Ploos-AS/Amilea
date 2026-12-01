# M68000 differential qualification

Baseline: `v0.0.1-baseline.1` (213 internal tests).

## Reference candidates

- SingleStepTests/ProcessorTests: investigate M68000 fixture availability, provenance, license and generation methodology before importing data.
- Musashi: optional independent software comparison, subject to license review and explicit version pinning.
- Physical MC68000: final authority for disputed behavior.

## Qualification harness

Use a separate opt-in test runner. Initialize registers, SR, PC and memory from a fixture, execute one instruction, compare resulting registers, defined flags, memory writes and exception outcome. Preserve raw fixture identifiers and reference revisions. Report unsupported cases separately from mismatches; never count skipped cases as passes.

Start with register-only instructions, then effective addresses, memory operations, control flow, exceptions and interrupts. Treat bus transaction ordering and cycle timing as separate qualification dimensions. Do not assume undefined flags are stable across references.

## Reproducibility and provenance

Pin external dataset revisions and checksums; document license and origin before distributing fixtures. Keep copyrighted ROMs out of the repository. Produce deterministic failure reports with initial state, opcode, expected and actual state, and fixture identifier. Add minimized regression tests for confirmed defects.

## Acceptance gates

1. Review reference provenance and license.
2. Implement fixture parsing and deterministic comparison with synthetic self-tests.
3. Run a pinned external register-only subset and publish counts of passed, failed and unsupported cases.
4. Expand coverage without silently excluding failures.
5. Qualify timing separately against appropriate reference evidence.

No external qualification is claimed until actual reference fixtures have been executed.
