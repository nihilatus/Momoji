# Replay data conventions

No serialized replay cases are introduced in Phase 0–1. This directory reserves
the shared location and LF policy for later phases.

Each future case will use a scenario-oriented directory name and lightweight
README provenance rather than a custom metadata parser:

- `on-device capture`
- `derived_from_on_device_snapshot`
- `unknown_provenance`
- `synthetic`

A replay README must distinguish physical-device captures from simulated
cross-module orchestration. Existing simulator PNG/HTML/report outputs are
viewing artifacts, not golden replay inputs.
