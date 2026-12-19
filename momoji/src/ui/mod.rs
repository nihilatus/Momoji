pub mod outline_view;
pub mod overlay_menu;
pub mod pairing_dialog;
pub mod recovery_dialog;
pub mod sleep_screen;
pub mod split_view;
pub mod writer_view;

pub use outline_view::{
    compute_outline_geometry, hit_test_outline, render_outline_panel, OutlineGeometry,
    OutlineTouchAction, OUTLINE_DIVIDER_THICKNESS, OUTLINE_PAGINATION_HEIGHT, OUTLINE_ROW_HEIGHT,
    OUTLINE_TITLE_HEIGHT,
};
pub use overlay_menu::{
    compute_menu_layout, hit_test_overlay_menu, render_overlay_menu, MenuLayout, MenuTab,
    MenuTouchAction, OverlayMenuState,
};
pub use pairing_dialog::{
    compute_pairing_dialog_layout, hit_test_pairing_dialog, render_pairing_dialog,
    PairingDialogAction, PairingDialogLayout,
};
pub use recovery_dialog::{
    compute_recovery_dialog_layout, hit_test_recovery_dialog, render_recovery_dialog,
    RecoveryDialogAction, RecoveryDialogLayout,
};
pub use sleep_screen::render_sleep_screen_native;
pub use split_view::{
    compute_split_geometry, render_split_title_bar, SplitGeometry, SPLIT_DIVIDER_THICKNESS,
    SPLIT_TITLE_HEIGHT,
};
pub use writer_view::{
    bt_badge_rect, menu_trigger_rect, render_writer_body_cached, render_writer_screen_cached,
    CandidateBarLayout, CandidateTapAction, DiffRenderContext, WriterBodyInput, WriterFrameInput,
    WriterRenderModel, WriterTypography, WriterViewport, STATUS_BAR_HEIGHT,
};

#[cfg(test)]
mod tests;
