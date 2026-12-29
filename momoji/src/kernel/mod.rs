//! - **Layer**: Layer 0（純領域值型別與核心 Trait）
//! - **唯一職責**: 集中跨層共用的純值型別、共用預設常數、設定列舉、輸入鍵碼與抽象 Trait（`TextMeasurer`、`HidProbe`、`BtDeviceRow`、`PairingPrompt`）。
//! - **禁止事項**: 零內部模組依賴、零 I/O、零可變全域狀態。
//! - **擴充接縫**: 新增跨層純 DTO 或硬體／引擎隔離 Trait 時於此定義。

pub mod bluetooth;
pub mod device;
pub mod geometry;
pub mod hid;
pub mod ime;
pub mod input;
pub mod typography;

pub use bluetooth::{
    BtDeviceRow, BtErrorKind, BtNoticeKind, BtStatusKind, PairingPrompt, PairingPromptKind,
    PairingSummaryKind,
};
pub use device::DeviceCapabilities;
pub use geometry::{RectF, ScreenOrientation, SCREEN_ORIENTATION_DEFAULT};
pub use hid::{HidProbe, NoopHidProbe, SysfsKeyboardNode};
pub use ime::{
    CommittedClause, CommittedConversion, CommittedMorpheme, ImeCandidate, ImeEngine,
    ImeKeyOutcome, ImeLearningStore, ImePhase, ImePrefs, ImeRenderState, InlineClauseSpan,
    LearningSaveTask,
};
pub use input::{
    HardwareKeyStroke, KeyCode, PhysicalKeyboardLayout, SpaceWidthMode, VerticalImeArrowMode,
};
pub use typography::{
    clamp_font_size, clamp_font_weight, font_weight_variable_axis, TextMeasurer, WriterFontFamily,
    WritingDirection, AUTO_RUBY_MODE_DEFAULT, DRAFT_FOCUS_MODE_DEFAULT, FONT_FAMILY_DEFAULT,
    FONT_SIZE_DEFAULT_PX, FONT_SIZE_MAX_PX, FONT_SIZE_MIN_PX, FONT_SIZE_STEP_PX,
    FONT_WEIGHT_DEFAULT, FONT_WEIGHT_MAX, FONT_WEIGHT_MIN, WRITING_DIRECTION_DEFAULT,
};
