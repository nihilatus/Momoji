# Momoji shared test data

This workspace keeps reusable test payloads under `fixtures/` and will keep
serialized event streams under `replay/`. Test assertions remain beside the
original Rust tests; moving a payload must not change its validation behavior.

## Loader visibility

`tests/support` is the `momoji-test-support` workspace package. It is a normal
Rust crate rather than a module included through `#[path = "..."]`:

- `momoji` uses it as a dev-dependency, so inline `#[cfg(test)]` unit tests and
  `momoji/tests/*` integration tests use the same public loader API.
- `xtask` uses it as a normal dependency because simulator scenarios also run
  outside `cfg(test)`.
- The package uses only `std` and is not linked into the ARMv7 release binary.

`fixture_text` and `fixture_bytes` resolve paths relative to this directory,
reject absolute/parent path components, and never trim or normalize payloads.

## Verification

Run the workspace gate instead of relying on per-suite counts here:

- `cargo xtask verify --host` — formatting, zero-warning Clippy
  (host + both Linux targets), architecture/hygiene guards, the full
  workspace test suite, and the asset-free simulator scenarios.
- Real-asset tests skip cleanly when `target/momoji-assets` is absent,
  unless `MOMOJI_REQUIRE_REAL_ASSETS=1` is set, in which case they fail
  immediately with the missing path. Build real assets with
  `cargo run --release -p xtask -- prepare-assets` (see the root
  `AGENTS.md` §1).

Platform-gated tests (`#[cfg(unix)]` / `#[cfg(target_os = "linux")]`)
only execute on matching hosts; the cross-target Clippy passes in
`verify` still type-check those code paths everywhere.
