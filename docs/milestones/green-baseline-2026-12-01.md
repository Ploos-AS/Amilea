# Green workspace baseline — 2026-12-01

The first fully passing workspace baseline is commit `76ddc8f3` (CI run #204). PR #1 subsequently introduced the workspace lockfile and locked CI checks.

## Qualification

Rust 1.80.0; 213 passing local tests, including 133 M68000 tests. The locked local test run also passed all 213 tests.

| Crate | Tests |
| --- | ---: |
| bus | 30 |
| chipset | 7 |
| cia | 6 |
| config | 11 |
| core | 3 |
| m68k | 133 |
| machine | 15 |
| replay | 2 |
| trace | 6 |

```sh
cargo +1.80.0 fmt --all -- --check
cargo +1.80.0 clippy --locked --workspace --all-targets -- -D warnings
cargo +1.80.0 test --locked --workspace --all-targets
```

## Scope and limitations

This is a development baseline, not a compatibility release. Internal tests do not establish hardware accuracy, complete instruction coverage, exact timing or Kickstart boot compatibility. External CPU qualification and CIA/OCS development remain outstanding.

## Development policy

Use pull requests and passing CI before merging changes to main. Keep dependency updates explicit and commit Cargo.lock. Preserve regression tests for discovered defects.
