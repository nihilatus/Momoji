//! Momoji — 專為 Kobo Clara BW 打造的純 Rust 日文電子紙寫作機核心函式庫。
//!
//! 頂層 16 模組採單向 7 層 DAG 架構（邊界由 `momoji/tests/arch_deps.rs::dep_rule` 強制）：
//! - **Layer 0** (`kernel`): 純領域值型別、設定列舉與跨層抽象 Trait（零內部依賴）。
//! - **Layer 1** (`sys_util`, `assets`, `locale`): 原子寫入／環境變數／mmap 工具、宣告式資產 Manifest 與編譯期靜態 UI 文案表。
//! - **Layer 2** (`display`, `hardware`, `input`, `bluetooth`): 硬體與系統驅動／背景服務（fbdev/hwtcon、前光／電源、evdev、MTK Bluedroid）。
//! - **Layer 3** (`config`, `render`, `writer`, `ime`, `lexicon`): 設定、畫布／字型、文件模型與排版／持久化、IME 與離線辭典引擎。
//! - **Layer 4** (`ui`): 純唯讀檢視與繪製層（零可變全域狀態、不持業務 `&mut`）。
//! - **Layer 5** (`app`): 唯一狀態機編排層（按鍵／觸控／彈窗／工作區／存檔排程／畫面刷新）。
//! - **Layer 6** (`runtime`): 啟動資產 preflight、主事件迴圈、睡眠喚醒與關機退出碼編排。
//!
//! 顯示分工：`display` 負責 `/dev/fb0` 與 `hwtcon` 驅動、`render` 負責邏輯畫布與座標投影／髒矩形、`app::display` 負責場景組裝與刷新重試協調。

#[cfg(not(target_os = "linux"))]
compile_error!("Momoji only supports Linux hosts and targets.");

// Layer 0: 純領域值型別與核心 Trait
pub mod kernel;

// Layer 1: 系統工具、宣告式資產 Manifest 與靜態 UI 文案表
pub mod assets;
pub mod locale;
pub mod sys_util;

// Layer 2: 硬體與系統驅動／背景服務
pub mod bluetooth;
pub mod display;
pub mod hardware;
pub mod input;

// Layer 3: 設定、畫布描畫與領域核心引擎
pub mod config;
pub mod ime;
pub mod lexicon;
pub mod render;
pub mod writer;

// Layer 4: 純唯讀檢視層
pub mod ui;

// Layer 5: 應用狀態機與編排層
pub mod app;

// Layer 6: 執行期生命週期編排
pub mod runtime;
