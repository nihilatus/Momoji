mod backends;
mod input;
mod keymap;
mod session;

pub use backends::{MockBtState, VirtualBluetoothBackend, VirtualEinkDisplay, VirtualHardware};
pub use keymap::char_to_keystroke;
pub use session::SimSession;

use momoji::display::Waveform;
use momoji::ime::KkcDictionary;
use momoji::lexicon::CompositeLexicon;
use std::path::PathBuf;
use std::sync::Arc;

pub const NATIVE_W: usize = 1072;
pub const NATIVE_H: usize = 1448;

#[derive(Clone)]
pub enum SimAssets {
    Real {
        fonts_dir: PathBuf,
        dict: Arc<dyn KkcDictionary + Send + Sync>,
        lexicon: Option<Arc<CompositeLexicon>>,
        fingerprint: String,
    },
    Empty,
}

impl SimAssets {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Real { .. } => "real (Swash Fonts + Mozc mmap)",
            Self::Empty => "asset-free (Empty Font + Fallback Mini Dict)",
        }
    }

    pub fn is_real(&self) -> bool {
        matches!(self, Self::Real { .. })
    }

    /// Content fingerprint of the loaded assets (`"empty"` when the
    /// asset-free fallback is active); golden comparison binds to it.
    pub fn fingerprint(&self) -> &str {
        match self {
            Self::Real { fingerprint, .. } => fingerprint,
            Self::Empty => "empty",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SimRenderOptions {
    pub write_pngs: bool,
    pub dirty_overlay: bool,
    pub native_orientation: bool,
    pub golden: Option<Arc<crate::sim::golden::GoldenContext>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedDrawCall {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
    pub waveform: Waveform,
    pub is_flashing: bool,
}

#[derive(Debug, Clone)]
pub struct FrameRecord {
    pub title: String,
    pub note: String,
    pub raw_rel_path: Option<String>,
    pub dirty_rel_path: Option<String>,
    pub image_w: usize,
    pub image_h: usize,
    pub orientation_label: String,
    pub direction_label: String,
    pub font_label: String,
    pub font_size_px: u16,
    pub font_weight: i8,
    pub ime_phase_label: String,
    pub char_count: usize,
    pub genko_label: String,
    pub draft_id: String,
    pub doc_dirty: bool,
    pub menu_open: bool,
    pub has_phantom_gap: bool,
    pub draft_focus_mode: bool,
    pub draw_calls: Vec<RecordedDrawCall>,
    pub wait_calls_delta: usize,
}

pub struct ScenarioResult {
    pub id: String,
    pub description: &'static str,
    pub frames: Vec<FrameRecord>,
    pub error: Option<String>,
}
