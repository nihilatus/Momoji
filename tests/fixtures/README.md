# Fixture provenance and conventions

Fixtures are named by scenario rather than date. Capture dates, firmware, and
other provenance notes stay in this README; there is no custom metadata parser.
Files below `tests/fixtures` use LF line endings on every platform.

Provenance labels:

- `on-device capture`: unmodified data recorded on the physical device.
- `derived_from_on_device_snapshot`: a subset or reconstruction corresponding
  to the hardware SSOT, not a claim of an unmodified wire/log capture.
- `unknown_provenance`: realistic data whose origin is not documented.
- `synthetic`: deliberately constructed test data.

## Bluetooth managed objects

| Fixture | Provenance | Note |
| --- | --- | --- |
| `writerdeck_connected__empty_alias_uuid.dbus.txt` | derived_from_on_device_snapshot | WriterDeck subset corresponding to `docs/hardware/kobo-clara-bw.md` §2; not the complete snapshot |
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
