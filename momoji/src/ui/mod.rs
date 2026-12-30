//! - **Layer**: Layer 4（純唯讀檢視層）
//! - **唯一職責**: 消費不可變快照／ViewModel 並在 `GrayCanvas` 繪製編輯器畫面、選單、大綱／分割、配對／復舊彈窗與休眠畫面。
//! - **禁止事項**: 禁止持有業務狀態、禁止可變全域狀態、禁止 `&mut` 業務／快取／視窗參考、禁止依賴 `app`／`bluetooth`／`assets`／硬體驅動。
//! - **擴充接縫**: 新增彈窗檢視（如字典查詢卡、Ruby 編輯器）於此新增純繪製與 `hit_test_*` 函式，並交由 `app/surfaces/` 註冊。

pub mod furigana_overlay;
pub mod lexicon_overlay;
pub mod outline_view;
pub mod overlay_menu;
pub mod pairing_dialog;
pub(crate) mod primitives;
pub mod recovery_dialog;
pub mod sleep_screen;
pub mod split_view;
pub mod writer_view;
pub mod zhuyin_overlay;

pub use furigana_overlay::{
    render_furigana_overlay, FuriganaOverlayLayout, FuriganaOverlayView, FuriganaTouchAction,
};
pub use lexicon_overlay::{
    render_lexicon_overlay, LexiconCandidateBadge, LexiconCandidateRowLayout, LexiconCandidateView,
    LexiconEntryView, LexiconOverlayLayout, LexiconOverlayView, LexiconSynonymGroupView,
    LexiconTab, LexiconTouchAction,
};
pub use outline_view::{
    compute_outline_geometry, hit_test_outline, render_outline_panel, OutlineGeometry,
    OutlineTouchAction, OUTLINE_DIVIDER_THICKNESS, OUTLINE_PAGINATION_HEIGHT, OUTLINE_ROW_HEIGHT,
    OUTLINE_TITLE_HEIGHT,
};
pub use overlay_menu::{
    compute_menu_layout, compute_menu_layout_for, hit_test_overlay_menu, render_overlay_menu,
    MenuLayout, MenuTab, MenuTouchAction, OverlayMenuState,
};
pub use pairing_dialog::{
    compute_pairing_dialog_layout, hit_test_pairing_dialog, render_pairing_dialog,
    PairingDialogAction, PairingDialogLayout,
};
pub use recovery_dialog::{
    compute_recovery_dialog_layout, hit_test_recovery_dialog, render_recovery_dialog,
    render_recovery_dialog_with_sheet_cells, RecoveryDialogAction, RecoveryDialogLayout,
};
pub use sleep_screen::render_sleep_screen_native;
pub use split_view::{
    compute_split_geometry, render_split_title_bar, SplitGeometry, SPLIT_DIVIDER_THICKNESS,
    SPLIT_TITLE_HEIGHT,
};
pub use writer_view::{
    bt_badge_rect, menu_trigger_rect, render_writer_body, render_writer_screen, BodyRenderMetrics,
    BodyRenderOutput, CandidateBarLayout, CandidateTapAction, ParaDiffMark, PreparedDiffMarks,
    PreparedPaneFrame, PreparedScreenFrame, WriterRenderModel, STATUS_BAR_HEIGHT,
};
pub use zhuyin_overlay::{
    render_zhuyin_overlay, ZhuyinCandidateRowLayout, ZhuyinCandidateView, ZhuyinOverlayLayout,
    ZhuyinOverlayView, ZhuyinTouchAction,
};

#[cfg(test)]
mod tests;
