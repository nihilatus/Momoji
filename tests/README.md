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

## Phase 0 baseline (2026-12-15, local Windows, asset-free)

The baseline was captured before changing any files. `target/momoji-assets` was
absent and `MOMOJI_REQUIRE_REAL_ASSETS` was not set, so tests designed to skip
missing real assets retained that behavior.

| Command | Result |
| --- | --- |
| `cargo test --workspace` | `momoji` library: **212 passed, 1 failed**; workspace command stopped at that failure |
| `cargo test -p momoji --bin momoji` | **4 passed, 0 failed** |
| `cargo test -p xtask` | **3 passed, 0 failed**, including all six scenarios with empty assets |
| `cargo xtask sim --allow-empty-assets --no-png` | **6/6 scenarios passed, 30 frames** |

Pre-existing platform failure:

- `ime::mozc_dict::tests::mmap_open_round_trip_and_error_cases` failed at
  `momoji/src/ime/mozc_dict.rs:642`: expected `Some(InvalidData)`, got `None`.
- This is outside the Bluetooth fixture work and was deliberately not fixed by
  changing production code.
- All Windows-eligible `input/sysfs.rs` tests passed in this baseline. Tests
  gated on Unix/Linux were not executed on this host.

The static pre-change inventory was 42 files containing 226 `#[test]` functions
(223 in `momoji`, 3 in `xtask`), plus six simulator scenarios and 30 runtime
frames. No pre-existing `tests/`, golden snapshots, serialized replay, or real
asset outputs were available to reuse.
