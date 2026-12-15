# Replay data conventions

`tests/replay/` stores time-ordered, cross-module JSONL event streams and the
semantic checkpoint manifest (`checkpoints.jsonl`). Static single-point fixtures
belong in `tests/fixtures/` and must not be mixed into `tests/replay/`.

All files under `tests/replay/` must use Unix `LF` line endings, UTF-8 encoding,
Windows-safe filenames (no `:`, `<`, `>`, `"`, `|`, `?`, `*`, or reserved names),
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
| `checkpoints.jsonl` | synthetic | 30 semantic runtime checkpoints (1-to-1 with `checkpoint` ops in `01..06.jsonl`, no fragile source line numbers) |

Note: Existing simulator PNG/HTML/report outputs under `target/sim-output/` are
viewing artifacts, not golden replay inputs.
