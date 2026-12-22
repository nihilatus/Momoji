# Fixture provenance and conventions

Fixtures are named by scenario rather than date. Capture dates, firmware, and
other provenance notes stay in this README; there is no custom metadata parser.
Files below `tests/fixtures` use LF line endings.

Provenance labels:

- `on-device capture`: unmodified data recorded on the physical device.
- `derived_from_on_device_snapshot`: a subset or reconstruction corresponding
  to the hardware SSOT, not a claim of an unmodified wire/log capture.
- `unknown_provenance`: realistic data whose origin is not documented.
- `synthetic`: deliberately constructed test data.

## Bluetooth managed objects

| Fixture | Provenance | Note |
| --- | --- | --- |
| `writerdeck_connected__empty_alias_uuid.dbus.txt` | derived_from_on_device_snapshot | WriterDeck subset of the archived snapshot in [`2026-12-20_kobo-bluetooth-cli-log-cleaned.md`](../../docs/hardware/logs/2026-12-20_kobo-bluetooth-cli-log-cleaned.md); decision-relevant divergences are distilled in `docs/hardware/kobo-clara-bw.md` §2, not the complete snapshot |
| `hhkb_keychron__paired_and_unpaired.dbus.txt` | unknown_provenance | HHKB identity is realistic but has no capture provenance |
| Other managed-objects payloads | synthetic | Parser classification, filtering, ordering, and duplicate-name cases |

`duplicate_momoji_jis__paired.dbus.txt` is intentionally shared by the adapter
and connect tests. The parser duplicate-name and adapter name-cleared variants
remain separate because their properties and validation purposes differ.

## Bluetooth pairing prompts

`bluetooth/pairing/prompts.tsv` preserves the original per-test device names,
MACs, codes, entered counts, and summaries. Prompt kind, id, and confirmation
state remain in Rust because some tests intentionally reuse these fields with
different kinds. Phase 1 does not sanitize or otherwise change these values.
The codes are test constants, not known persistent bond/link keys.

Real or realistic device identifiers are retained only for this behavior-
preserving extraction phase. A later sanitization change must use deterministic,
asymmetric test addresses and update every corresponding assertion explicitly.

## Input capabilities, sysfs trees, and watcher sequences

All input fixtures are plain-text LF TSV files with no symlinks and no
FAT32/cross-OS-unsafe filename characters (such as `:`). Tests that require sysfs
symlinks or mutable directories materialize them dynamically inside a per-test
`TestSandbox` at runtime, while preserving capability and sysfs attribute
strings byte-for-byte without adding extra trailing newlines.

| Fixture | Case / Entry | Provenance | Note |
| --- | --- | --- | --- |
| `input/capabilities/samples.tsv` | `full_keyboard_120013` | unknown_provenance | Realistic full Linux keyboard capability bitmap (`ev="120013"`, `key="10000 7 ff9f207a c14057ff febeffdf ffefffff ffffffff fffffffe"`) with no documented physical capture origin |
| `input/capabilities/samples.tsv` | All other rows (`kbd_*`, `legacy_3key_*`, `uhid_mouse_discovery`, `mouse_btn_left_right`, `controller_buttons`, `power_keys`, `zero_*`, `empty_*`, `malformed_*`, `shifted_*`) | synthetic | Deliberately constructed 32/64-bit bitmasks for 4-key detection, legacy 3-key rejection, non-keyboard rejection, word-width padding, and malformed input tests |
| `input/sysfs/event_entries.tsv` | `sysfs_full_enum`, `discovery_high_events` | synthetic | Event directory enumeration name lists (`event0`..`event128`, non-event names) |
| `input/sysfs/device_nodes.tsv` | `uhid_discovery_mixed`, `describe_mixed_devices` | synthetic | Synthetic sysfs topologies; `describe_mixed_devices` retains the `"WriterDeck KB"` label from the archived BLE snapshot (see `docs/hardware/kobo-clara-bw.md` §2) |
| `input/watcher/sysfs_snapshots.tsv` | All steps | synthetic | Attach / steady / replace / vanish snapshot sequence for `diff_sysfs_snapshot` |
| `input/watcher/registry_sequences.tsv` | `same_path_replacement`, `lifecycle_transitions` | synthetic | Attach / replace / generation-guarded detach sequences for `ActiveKeyboardRegistry`, retaining `"Momoji JIS KB"`, `"KB1"`, and `"KB2"` test names |

## IME evaluation corpus

| Fixture | Provenance | Note |
| --- | --- | --- |
| `ime/eval_corpus.tsv` | synthetic | Hand-written fiction-oriented golden corpus with 6 TSV columns: `id`, `yomi`, `expected_substrings`, `forbidden_substrings`, `tier`, and `notes`. Every row evaluates top-1 converted output directly (no `candidate-list` escape hatch). `tier=gate` rows must pass 100%; `tier=accuracy` rows track hard cold-start real-Mozc cases with strictly correct Japanese expected values and never rewrite targets to match wrong output. |

## Hardware LM3630A frontlight

All hardware fixtures are plain-text LF TSV files derived from the on-device
verification archived in
[`2026-12-21_manual-recording_frontlight-brightness-warmth-matrix.md`](../../docs/hardware/logs/2026-12-21_manual-recording_frontlight-brightness-warmth-matrix.md)
and distilled in [`docs/hardware/kobo-clara-bw.md`](../../docs/hardware/kobo-clara-bw.md) §4
(anchors, mixing formula, current limits, write ordering).

| Fixture | Case / Scope | Provenance | Note |
| --- | --- | --- | --- |
| `hardware/lm3630a/native_matrix.tsv` | 36-point `lm3630a_led` × warmth matrix (`1%`/`10%`/`30%`/`50%`/`70%`/`100%` × steps `0,1,3,5,7,10`) + `(11%, step 0) = (134, 0)` | derived_from_on_device_snapshot | Transcribed from the manual-recording matrix log (including the `fl_probe.log` `11%` master-write result `134`); SSOT §4 keeps only the anchors/formula these rows verify; existing anchor test asserts only the original verified subset |
| `hardware/lm3630a/retained_channels.tsv` | `off_retained_mixed` (`0, 177, 153`), `off_retained_amber_only` (`0, 0, 131`) | derived_from_on_device_snapshot | Power-off register retention values recorded in `docs/hardware/kobo-clara-bw.md` §4; `retained_channels_are_inferred_but_never_restored_when_starting_off` uses `off_retained_mixed` |
