# <ruby>百字帖<rp> (</rp><rt>Momoji</rt><rp>)</rp></ruby>

[English](../README.md) · **日本語** · [繁體中文](README.zh-TW.md)

> クローズドな **Kobo Clara BW** を、**スマホ不要・Wi-Fi 不要・気が散らない**純 Rust 製日本語電子ペーパー Writer Deck（ポメラ風）へと変身させます。

> **現在バージョン：v0.13.0** — RNDIS SSH リアルタイム監視による Classic Bluetooth キーボード再接続原因の特定と MTK タイミング強化、IME の遅延 K-best A*・6 状態カタカナ OOV・ローマ字整合とランキング改善、および `--debug` 起動チェーン統合

> スクリーンショットはすべて実フォントと実辞書を用いてローカルシミュレータで描画したものです（実機撮影ではありません）。サムネイルをクリックするとその場で拡大でき、「元画像 PNG」からオリジナル画像を開けます。

<table>
<tr>
<td align="center"><details><summary><img src="images/momoji-hero-outline.png" width="180" alt="Momoji アウトラインモード画面：左側のアウトラインパネルに章立ての見出しが並び、右側に縦書き原稿本文を表示"><br>アウトライン</summary><img src="images/momoji-hero-outline.png" width="480" alt="Momoji アウトラインモード（拡大）"><br><a href="images/momoji-hero-outline.png">元画像 PNG</a></details></td>
<td align="center"><details><summary><img src="images/writer-vertical.png" width="180" alt="Momoji 縦書き原稿画面"><br>縦書き原稿</summary><img src="images/writer-vertical.png" width="480" alt="Momoji 縦書き原稿（拡大）"><br><a href="images/writer-vertical.png">元画像 PNG</a></details></td>
<td align="center"><details><summary><img src="images/ime-candidates.png" width="180" alt="Momoji 下部候補バーと同音異義語の短い注釈"><br>変換候補</summary><img src="images/ime-candidates.png" width="480" alt="Momoji 変換候補バー（拡大）"><br><a href="images/ime-candidates.png">元画像 PNG</a></details></td>
<td align="center"><details><summary><img src="images/menu-basic.png" width="180" alt="Momoji 設定メニューの基本タブ"><br>設定メニュー</summary><img src="images/menu-basic.png" width="480" alt="Momoji 設定メニュー（拡大）"><br><a href="images/menu-basic.png">元画像 PNG</a></details></td>
</tr>
<tr>
<td align="center"><details><summary><img src="images/menu-draft.png" width="180" alt="Momoji 設定メニューの原稿タブ"><br>原稿タブ</summary><img src="images/menu-draft.png" width="480" alt="Momoji 原稿タブ（拡大）"><br><a href="images/menu-draft.png">元画像 PNG</a></details></td>
<td align="center"><details><summary><img src="images/split-screen.png" width="180" alt="Momoji 分割表示の2画面原稿"><br>分割表示</summary><img src="images/split-screen.png" width="480" alt="Momoji 分割表示（拡大）"><br><a href="images/split-screen.png">元画像 PNG</a></details></td>
<td align="center"><details><summary><img src="images/split-diff.png" width="180" alt="Momoji 差分比較（左は読み取り専用 .bak、右は現在の原稿）"><br>差分比較</summary><img src="images/split-diff.png" width="480" alt="Momoji 差分比較（拡大）"><br><a href="images/split-diff.png">元画像 PNG</a></details></td>
<td align="center"><details><summary><img src="images/recovery-dialog.png" width="180" alt="Momoji 起動時の復旧確認ダイアログ"><br>復旧確認</summary><img src="images/recovery-dialog.png" width="480" alt="Momoji 起動時の復旧確認（拡大）"><br><a href="images/recovery-dialog.png">元画像 PNG</a></details></td>
</tr>
</table>

## これは何か

Momoji は Kobo 本体上で直接動作するスタンドアロン型の日本語執筆プログラムです。前面を直接制御して電子ペーパーに描画し、物理 Bluetooth キーボードで入力することで、電子書籍リーダーを純粋な執筆端末として使います——スマホ中継もネットワーク接続も不要で、ライブラリや通知に邪魔されません。
電子ペーパーで長文を書きたいものの、気が散る環境や常時接続への依存を避けたい人のために作られました。

## 発案者の要件への応え方

| 要件 | 実装アプローチ |
| :--- | :--- |
| すぐ書けて、気が散らない | 本体＋Bluetooth キーボード、起動 0.5 秒未満、動作中は常に Wi-Fi オフ |
| 実用的な日本語入力 | オフライン Mozc 約 150 万語、ポップアップなしの 2 段階連文節変換 |
| 長編を書き続けられる | アウトライン／分割／差分ワークスペース、縦横書き、禁則処理、400 字詰め原稿用紙換算 |
| 原稿を失わない | バックグラウンド自動保存、`.bak`／WAL、異常終了後の復旧確認 |

## 対応ハードウェアと制限

- **実機検証済み：Kobo Clara BW N365**（ファームウェア 4.46；MT8110 ARMv7、6 インチ 300 PPI Carta 1300、1072×1448、438 MiB RAM、Nickel 停止後は約 355 MiB 利用可能、swap なし）。他の機種は未検証です。
- 画面表示と Bluetooth はどちらも MTK プラットフォーム専用実装（`hwtcon` framebuffer、`com.kobo.mtk.bluedroid` D-Bus、標準 BlueZ ではない）のため、別機種への移植にはバックエンドの再実装が必要です。
- 物理 Bluetooth キーボードのみ対応（US ANSI／JIS／Mac JIS）。ハードウェア仕様上、USB OTG 有線キーボードには非対応です。
- 前提として [NickelMenu](https://pgaskin.net/NickelMenu/) のインストールが必要です。原稿は隠しディレクトリ `.adds/momoji/` に保存され、標準ライブラリにはスキャンされません。

## 開発者向け

- **開発・検証環境：Linux（ローカルは WSL2）。以下のコマンドはすべて Bash 用です。**
- 100% 純 Rust の静的リンク構成（runtime 依存は `libc`、`swash`、`unicode-segmentation`、`zbus` のみ）、ターゲットは `armv7-unknown-linux-musleabihf`。リリースビルドでは `.cargo/config.toml` により `-C target-cpu=cortex-a53`（実機検証済みの唯一の機種 N365、NEON/VFPv4 搭載）が固定されており、汎用 ARMv7 端末では実行できません。
- 表示／入力／Bluetooth／フロントライト／保存まわりを変更する前に、ハードウェア SSOT [docs/hardware/kobo-clara-bw.md](hardware/kobo-clara-bw.md) と各モジュールの `AGENTS.md` を確認してください。
- モジュールマップ：[docs/developer-map.md](developer-map.md)（繁体字中国語）
- ツールチェーンは `rust-toolchain.toml` で固定されています（rustup 使用時は自動で切り替わり、必要な components/targets がインストールされます）。ARMv7 クロスビルドには linker として `arm-linux-musleabihf-gcc` が必要です（CI の cross コンテナでは自動検出されます）。

```bash
cargo xtask verify                               # 既定は --fast のみ：書式／Clippy／arch_deps・repo_hygiene／tree ban（一般のユニット／workspace tests とシミュレータは実行しない）
cargo run --release -p xtask -- prepare-assets   # フォント＋Mozc 辞書（要ネットワーク；verify --host や直接 cargo test --workspace の実行前に必須、未準備時はアセットテストが仕様通り panic）
cargo xtask verify --host                        # 完全なホスト検証：--fast＋実アセット workspace tests＋packer tests＋実アセットシミュレータ
CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABIHF_LINKER=arm-linux-musleabihf-gcc \
  cargo build --release -p momoji --target armv7-unknown-linux-musleabihf
```

## インストール（概要）

1. 公式手順に従って NickelMenu をインストールします。
2. GitHub Actions の `Build Momoji Standalone` から Artifact をダウンロードします。初回インストール、必須アセットの補完、辞書形式の更新時は完全版の `momoji-release` を、互換性のあるプログラムのみの更新時は `momoji-update` を使用してください。
3. 更新前に USB 経由で `.adds/momoji/drafts/`、`.adds/momoji/dict/user_dict.tsv`、`.adds/momoji/dict/learned_freq.tsv`、`.adds/momoji/dict/learned_bigram.tsv` をバックアップすることを推奨します。プログラムとアセットを上書きコピーし、**`.adds/momoji/`、`dict/`、`drafts/` ごと削除しないでください**。
4. `.adds/momoji/` と `.adds/nm/momoji` を Kobo の対応パスへコピーし、USB を安全に取り外します。
5. Kobo 上で NickelMenu → **Momoji** をタップし、`[ ☰ 設定 ] → [ 接続 ]` から Bluetooth キーボードをペアリングします。

3 種類のフォントと 2 種類の Mozc バイナリ辞書はいずれも必須アセットです。ファイルが欠落している、読み込めない、または形式に互換性がない場合、NickelMenu は完全版パッケージと上記バックアップの案内を表示して Kobo 標準システムに留まり、空辞書や欠落フォントのまま縮退起動することはありません。

詳しい操作方法（ショートカット、5 タブメニュー、復旧手順、ユーザー辞書、デバッグ）は [docs/user-guide.md](user-guide.md)（繁体字中国語）を参照してください。

## 謝辞

辞書 [Google Mozc](https://github.com/google/mozc) · フォント Noto Serif JP／Noto Sans JP／Klee One（OFL 1.1）· 起動連携 [NickelMenu](https://pgaskin.net/NickelMenu/)

また、言葉が織りなす意味の蜘蛛の巣を共に歩んでくれた AI の協力に感謝します。
