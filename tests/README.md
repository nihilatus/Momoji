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

- `cargo xtask verify` (default `--fast`) — formatting, zero-warning Clippy
  (host + both Linux targets), `arch_deps` / `repo_hygiene` guard tests, and
  tree-ban check only; does **not** run general workspace/unit tests, packer
  tests, or the simulator.
- `cargo xtask verify --host`/`--ci` — formatting, zero-warning Clippy
  (host + both Linux targets), architecture/hygiene guards, the full
  workspace test suite with real assets required, and the real-assets
  simulator scenarios.
- With a direct `cargo test --workspace`, real assets are required by default:
  an unset flag or `MOMOJI_REQUIRE_REAL_ASSETS=1` fails immediately with the
  missing path when `target/momoji-assets` is incomplete. Set
  `MOMOJI_REQUIRE_REAL_ASSETS=0` only to request partial tests explicitly;
  any other non-boolean value fails instead of becoming a skip opt-out.
  `verify --host`/`--ci` always set the variable to `1` and run the simulator
  without `--allow-empty-assets`, so they fail when assets are missing. Build
  real assets with `cargo run --release -p xtask -- prepare-assets` (see the
  root `AGENTS.md` §2).

Production startup is different from the explicit host-only asset-free simulator:
Kobo requires all three fonts and both Mozc binary assets, and strict loader /
preflight tests reject missing or malformed files without touching `drafts/`,
`dict/user_dict.tsv`, or `dict/learned_freq.tsv`. `EmptyKkcDictionary` and
best-effort font loading remain test/tooling facilities, not production
fallbacks. NickelMenu chain behavior and the guarantee that failed preflight
leaves Nickel running require the on-device acceptance matrix.

All hosts are Linux (local WSL2 / cloud AI Linux / GitHub Actions
Ubuntu), so tests need no platform-conditional gates; non-Linux hosts
are rejected by the `compile_error!` guard in `momoji/src/lib.rs`. The
cross-target Clippy passes in `verify` still type-check the non-host
Linux target (including ARMv7).
