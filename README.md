# <ruby>百字帖<rp> (</rp><rt>Momoji</rt><rp>)</rp></ruby>

**English** · [日本語](docs/README.ja.md) · [繁體中文](docs/README.zh-TW.md)

> Turn a closed **Kobo Clara BW** into a **phone-free, Wi-Fi-free, distraction-free** pure-Rust Japanese E-Ink Writer Deck (Pomera-style).

> **Current version: v0.14.0** — 7-layer modular architecture overhaul (decoupled lexicon mmap engine, zero global TLS/ratchets, Ruby layout seams), MTK Bluedroid suspend/RPA reconnect finalization, LM3630A current guard, and 400-char genkō yōshi sleep screen

> All screenshots are rendered by the local simulator using the real fonts and dictionary (not photographs). Click a thumbnail to expand inline, or click "Original PNG" to view the full image.

<table>
<tr>
<td align="center"><details><summary><img src="docs/images/momoji-hero-outline.png" width="180" alt="Momoji outline mode: chapter hierarchy panel on the left, vertical manuscript on the right"><br>Outline Mode</summary><img src="docs/images/momoji-hero-outline.png" width="480" alt="Momoji outline mode (expanded)"><br><a href="docs/images/momoji-hero-outline.png">Original PNG</a></details></td>
<td align="center"><details><summary><img src="docs/images/writer-vertical.png" width="180" alt="Momoji vertical manuscript view"><br>Vertical Draft</summary><img src="docs/images/writer-vertical.png" width="480" alt="Momoji vertical manuscript (expanded)"><br><a href="docs/images/writer-vertical.png">Original PNG</a></details></td>
<td align="center"><details><summary><img src="docs/images/ime-candidates.png" width="180" alt="Momoji bottom candidate bar with homophone usage glosses"><br>IME Candidates</summary><img src="docs/images/ime-candidates.png" width="480" alt="Momoji candidate bar (expanded)"><br><a href="docs/images/ime-candidates.png">Original PNG</a></details></td>
<td align="center"><details><summary><img src="docs/images/menu-basic.png" width="180" alt="Momoji settings menu basic tab"><br>Settings Menu</summary><img src="docs/images/menu-basic.png" width="480" alt="Momoji settings menu (expanded)"><br><a href="docs/images/menu-basic.png">Original PNG</a></details></td>
</tr>
<tr>
<td align="center"><details><summary><img src="docs/images/menu-draft.png" width="180" alt="Momoji settings menu drafts tab"><br>Drafts Tab</summary><img src="docs/images/menu-draft.png" width="480" alt="Momoji drafts tab (expanded)"><br><a href="docs/images/menu-draft.png">Original PNG</a></details></td>
<td align="center"><details><summary><img src="docs/images/split-screen.png" width="180" alt="Momoji split-screen dual drafts"><br>Split Screen</summary><img src="docs/images/split-screen.png" width="480" alt="Momoji split screen (expanded)"><br><a href="docs/images/split-screen.png">Original PNG</a></details></td>
<td align="center"><details><summary><img src="docs/images/split-diff.png" width="180" alt="Momoji diff view (read-only .bak on the left, current draft on the right)"><br>Diff View</summary><img src="docs/images/split-diff.png" width="480" alt="Momoji diff view (expanded)"><br><a href="docs/images/split-diff.png">Original PNG</a></details></td>
<td align="center"><details><summary><img src="docs/images/recovery-dialog.png" width="180" alt="Momoji startup recovery confirmation dialog"><br>Recovery Prompt</summary><img src="docs/images/recovery-dialog.png" width="480" alt="Momoji recovery confirmation (expanded)"><br><a href="docs/images/recovery-dialog.png">Original PNG</a></details></td>
</tr>
</table>

## What Is Momoji?

Momoji is a standalone Japanese writing application running natively on Kobo: it takes over the foreground, renders directly to the E-Ink display, and takes input from a physical Bluetooth keyboard—turning an e-reader into a dedicated writing terminal with no phone relay, no network connection, and no library or notification clutter.
It is built for writers who want to draft long-form prose on E-Ink without distractions or connectivity dependencies.

## How It Meets the Creator's Needs

| Need | Approach |
| :--- | :--- |
| Write anywhere, zero distractions | Device + Bluetooth keyboard, sub-0.5s startup, Wi-Fi stays off throughout |
| Practical Japanese input | Offline Mozc (~1.5M entries), two-stage multi-clause conversion, no popup clutter |
| Built for long-form drafting | Outline / split / diff workspace, vertical & horizontal layout, *kinsoku* line breaking, 400-char *genkō yōshi* count |
| Never lose a draft | Silent background autosave, `.bak` / WAL journaling, recovery prompt after unexpected shutdown |

## Hardware & Limitations

- **Verified device: Kobo Clara BW N365** (firmware 4.46; MT8110 ARMv7, 6" 300 PPI Carta 1300, 1072×1448, 438 MiB RAM, ~355 MiB available after stopping Nickel, no swap). Other models have not been tested.
- Both display and Bluetooth backends are MTK-platform-specific (`hwtcon` framebuffer and `com.kobo.mtk.bluedroid` D-Bus, not standard BlueZ); porting to another device requires re-implementing those backends.
- Physical Bluetooth keyboards only (US ANSI / JIS / Mac JIS); USB OTG wired keyboards are not supported by the hardware.
- Requires [NickelMenu](https://pgaskin.net/NickelMenu/). Drafts live under the hidden `.adds/momoji/` directory so Kobo's native library will not scan them.

## For Developers

- **Development & verification environment: Linux (WSL2 locally); all commands below are for Bash.**
- 100% pure-Rust static binary (runtime dependencies are limited to `libc`, `swash`, `unicode-segmentation`, and `zbus`), targeting `armv7-unknown-linux-musleabihf`. Release builds pin `-C target-cpu=cortex-a53` via `.cargo/config.toml` (N365 is the only verified device, with NEON/VFPv4), so release binaries will not run on generic ARMv7 devices.
- Before modifying display, input, Bluetooth, frontlight, or persistence code, read the hardware SSOT [docs/hardware/kobo-clara-bw.md](docs/hardware/kobo-clara-bw.md) and each module's `AGENTS.md`.
- Module map: [docs/developer-map.md](docs/developer-map.md) (in Traditional Chinese)
- The toolchain is pinned by `rust-toolchain.toml` (rustup automatically selects it and installs required components/targets). Cross-compiling for ARMv7 requires `arm-linux-musleabihf-gcc` as the linker (auto-detected inside CI's cross container).

```bash
cargo xtask verify                               # default --fast ONLY: fmt / Clippy / arch_deps & repo_hygiene / tree ban (does NOT run unit/workspace tests or simulator)
cargo run --release -p xtask -- prepare-assets   # fonts + Mozc dictionary (requires network; run before verify --host or cargo test --workspace, or real-asset tests panic by design)
cargo xtask verify --host                        # full host gate: --fast + real-asset workspace tests + packer tests + real-asset simulator
CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABIHF_LINKER=arm-linux-musleabihf-gcc \
  cargo build --release -p momoji --target armv7-unknown-linux-musleabihf
```

## Installation (Overview)

1. Install NickelMenu following the official instructions.
2. Download an artifact from GitHub Actions (`Build Momoji Standalone`): use the full `momoji-release` package for first-time installs, missing required assets, or dictionary format updates; use `momoji-update` for compatible binary-only updates.
3. Before updating, back up `.adds/momoji/drafts/`, `.adds/momoji/dict/user_dict.tsv`, `.adds/momoji/dict/learned_freq.tsv`, and `.adds/momoji/dict/learned_bigram.tsv` over USB. Overwrite the program and asset files—**do not delete the entire `.adds/momoji/`, `dict/`, or `drafts/` directories**.
4. Copy `.adds/momoji/` and `.adds/nm/momoji` to the matching paths on your Kobo, then safely eject USB.
5. On the Kobo, tap NickelMenu → **Momoji**, then pair your Bluetooth keyboard from `[ ☰ 設定 ] → [ 接続 ]`.

All three fonts and both binary Mozc dictionary files are required assets. If any file is missing, unreadable, or incompatible, NickelMenu displays the full-package and backup notice and stays on Kobo's native system rather than starting in a degraded state with an empty dictionary or missing fonts.

For full usage instructions (shortcuts, five-tab menu, recovery flow, user dictionary, and debugging), see [docs/user-guide.md](docs/user-guide.md) (in Traditional Chinese).

## Acknowledgments

Dictionary: [Google Mozc](https://github.com/google/mozc) · Fonts: Noto Serif JP / Noto Sans JP / Klee One (OFL 1.1) · Launcher integration: [NickelMenu](https://pgaskin.net/NickelMenu/)

Special thanks to the AI assistants who helped build this project—walking alongside me through the spiderweb of meaning woven by language.
