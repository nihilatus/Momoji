# Replay data conventions

`tests/replay/` stores time-ordered, cross-module JSONL event streams and the
semantic checkpoint manifest (`checkpoints.jsonl`). Static single-point fixtures
belong in `tests/fixtures/` and must not be mixed into `tests/replay/`.

All files under `tests/replay/` must use Unix `LF` line endings, UTF-8 encoding,
FAT32 / cross-OS safe filenames (no `:`, `<`, `>`, `"`, `|`, `?`, `*`, or reserved names),
and zero symlinks.

## Provenance labels

- `on-device capture`: unmodified data recorded on the physical device.
- `derived_from_on_device_snapshot`: a subset or reconstruction corresponding
  to the hardware SSOT, not a claim of an unmodified wire/log capture.
- `unknown_provenance`: realistic data whose origin is not documented.
- `synthetic`: deliberately constructed simulated cross-module orchestration.

## Files and schema

| File | Provenance | Scope |
| --- | --- | --- |
| `01_vertical_novel_typesetting.jsonl` | synthetic | Vertical typesetting, novel punctuation shortcuts, phantom deletion gap, 450ms reflow, undo/redo, Ctrl+S |
| `02_ime_two_stage_and_homophones.jsonl` | synthetic | PreEdit -> InlineConvert -> CandidateBar (2 disjoint dirty rects), homophone notes, 31s autosave, `user_dict.tsv` |
| `03_horizontal_and_typography.jsonl` | synthetic | Horizontal English/Japanese wrap, US/JIS layout switch, Gothic/Kyokasho font weight, focus mode |
| `04_five_tab_menu_and_four_orientations.jsonl` | synthetic | 5-tab overlay menu, frontlight sync, mock BT + UHID node, 4-orientation touch round-trip |
| `05_modals_recovery_and_pairing.jsonl` | synthetic | Startup `.tmp` recovery modal + BT `ConfirmPasskey`/`EnterOnKeyboard` modal lifecycle (reuses `tests/fixtures/bluetooth/pairing/prompts.tsv`) |
| `06_sleep_and_exit_screens.jsonl` | synthetic | Sleep screen rendering, two-stage exit confirm, ReturnToKobo / LowBattery status screens |
| `07_workspace_outline_split_diff.jsonl` | synthetic | Outline mode (`Ctrl+G`), split screen with a second draft in the secondary pane, `Ctrl+B` `.bak` split-diff and `Alt+PageDown` hunk jump |
| `08_ruby_and_lexicon.jsonl` | synthetic | Vertical/horizontal Ruby typesetting, literal novel punctuation guards, `Ctrl+J` `FuriganaEdit` preview & docked `CandidateBar`, `Ctrl+T` `LexiconOverlay`, ruby-only `.bak` split-diff, and read-only `.bak` lexicon overlay |
| `checkpoints.jsonl` | synthetic | 43 semantic runtime checkpoints (1-to-1 with `checkpoint` ops in `01..08.jsonl`, no fragile source line numbers) |
| `golden-manifest.txt` | synthetic | Golden expected outputs: asset fingerprint (SHA-256 over bundled fonts + Mozc bins) + per-checkpoint native panel pixel hashes, exact-match compared on real-assets runs. Regenerate deliberately with `cargo xtask sim --update-golden` (real assets only), then review PNG diffs under `target/sim-output/` before committing |
| `app_display_retry_and_recovery.jsonl` | synthetic | App-level `hwtcon` failure injection (`EBUSY`/`EAGAIN`/`EIO`), partial dirty-rect commit, 100/250/500ms retry backoff, and `wait_for_complete` pairing ack gate |
| `app_bt_lifecycle_adoption.jsonl` | synthetic | `ReaderAttached` same-name MAC adoption, BT tab refresh deduplication, and Pairing Modal key/touch interception |
| `app_persistence_and_recovery.jsonl` | synthetic | 30s unified flush, revert-to-saved dirty clear, 3-track persistence failure isolation, and deferred `.tmp` recovery protection |

Note: Simulator PNG/HTML/report outputs under `target/sim-output/` are viewing artifacts.
The golden expected outputs are the panel pixel hashes in `golden-manifest.txt`
(exact-match, real-assets runs only, bound to the asset fingerprint).
