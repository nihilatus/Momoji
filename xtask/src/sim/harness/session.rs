use super::{
    FrameRecord, MockBtState, RecordedDrawCall, SimAssets, SimRenderOptions,
    VirtualBluetoothBackend, VirtualEinkDisplay, VirtualHardware, NATIVE_H, NATIVE_W,
};
use crate::sim::fallback_dict::{FallbackSimDictionary, SharedKkcDictionary};
use crate::sim::image::{
    compose_dirty_overlay_rgb, project_native_rect_to_logical, unproject_native_to_logical,
    write_grayscale_png, write_rgb_png, LogicalOverlayRect,
};
use momoji::app::{build_ime_controller_with_lexicon, RefreshMode, WriterApp, WriterAppDeps};
use momoji::bluetooth::BluetoothService;
use momoji::config::AppConfig;
use momoji::display::{DisplayBackend, DrawGrayRequest, Waveform};
use momoji::ime::{ImePhase, KkcDictionary, UserDictionaryStore};
use momoji::lexicon::CompositeLexicon;
use momoji::locale::active as loc;
use momoji::render::SwashFontEngine;
use momoji::writer::{DraftRepository, GENKO_CELLS_PER_SHEET};
use momoji_test_support::TestSandbox;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub struct SimSession {
    pub scenario_id: String,
    pub app: WriterApp,
    pub display: VirtualEinkDisplay,
    pub hw: VirtualHardware,
    pub bt_state: Arc<Mutex<MockBtState>>,
    sandbox: TestSandbox,
    out_dir: Option<PathBuf>,
    options: SimRenderOptions,
    pub frames: Vec<FrameRecord>,
    frame_counter: usize,
}

impl SimSession {
    pub fn new_with_seed<F>(
        scenario_id: &str,
        assets: &SimAssets,
        out_dir: Option<&Path>,
        options: SimRenderOptions,
        seed_fn: F,
    ) -> Self
    where
        F: FnOnce(&Path),
    {
        let sandbox = TestSandbox::new(&format!("sim_{scenario_id}"));
        let sandbox_dir = sandbox.root().to_path_buf();
        seed_fn(&sandbox_dir);

        // Deterministic boot draft: with no seeded draft, WriterApp
        // creates one named from SystemTime epoch seconds, which
        // renders in the status bar and changes every run. Seed a
        // fixed empty draft when the scenario seeded none.
        let drafts_dir = sandbox_dir.join("drafts");
        let has_seeded_draft = fs::read_dir(&drafts_dir)
            .map(|entries| {
                entries
                    .flatten()
                    .any(|entry| entry.path().extension().is_some_and(|ext| ext == "txt"))
            })
            .unwrap_or(false);
        if !has_seeded_draft {
            fs::create_dir_all(&drafts_dir).expect("create sim drafts dir");
            fs::write(drafts_dir.join("draft_1.txt"), "").expect("write sim initial draft");
        }

        let config_path = sandbox_dir.join("momoji.conf");
        let config = AppConfig::load_file_strict(&config_path)
            .expect("simulator config must contain only valid settings");
        let drafts = DraftRepository::open(drafts_dir);
        let user_store = UserDictionaryStore::open(&sandbox_dir.join("dict"));

        let (fonts, dict_box): (SwashFontEngine, Box<dyn KkcDictionary + Send + Sync>) =
            match assets {
                SimAssets::Real {
                    fonts_dir, dict, ..
                } => (
                    SwashFontEngine::load_from_dir_with_lang(
                        fonts_dir,
                        momoji::writer::TYPESET_PROFILE_JA.vertical_gsub_lang_tag,
                    ),
                    Box::new(SharedKkcDictionary(Arc::clone(dict))),
                ),
                SimAssets::Empty => (
                    SwashFontEngine::empty(),
                    Box::new(FallbackSimDictionary::new()),
                ),
            };

        let lexicon = match assets {
            SimAssets::Real {
                lexicon: Some(custom),
                ..
            } => Arc::clone(custom),
            _ => Arc::new(CompositeLexicon::static_only()),
        };
        let ime = build_ime_controller_with_lexicon(dict_box, user_store, Arc::clone(&lexicon));
        let bt_state = Arc::new(Mutex::new(MockBtState::default()));
        let bt_nodes = Arc::clone(&bt_state);
        let bt = BluetoothService::spawn_with_keyboard_nodes(
            Box::new(VirtualBluetoothBackend::new(Arc::clone(&bt_state))),
            move || bt_nodes.lock().unwrap().uhid_nodes.clone(),
        );
        let hw = VirtualHardware::default();
        let device_state = hw.state;

        let mut app = WriterApp::new(WriterAppDeps {
            config,
            config_path,
            ime: Box::new(ime),
            lexicon,
            drafts,
            fonts,
            bt,
            device_state,
            native_w: NATIVE_W,
            native_h: NATIVE_H,
        });
        // Mirror app_replay: virtual-time boundaries must depend only
        // on advance_time ops, never on real elapsed time.
        app.freeze_sim_clock();

        Self {
            scenario_id: scenario_id.to_string(),
            app,
            display: VirtualEinkDisplay::new(NATIVE_W, NATIVE_H),
            hw,
            bt_state,
            sandbox,
            out_dir: out_dir.map(Path::to_path_buf),
            options,
            frames: Vec::new(),
            frame_counter: 0,
        }
    }

    pub fn sandbox_dir(&self) -> &Path {
        self.sandbox.root()
    }

    pub fn logical_size(&self) -> (usize, usize) {
        self.app
            .config()
            .orientation
            .logical_size(NATIVE_W, NATIVE_H)
    }

    /// FNV-1a fingerprint of the current native panel pixels, in the
    /// same form the golden manifest stores per checkpoint.
    pub fn panel_fingerprint(&self) -> String {
        format!(
            "{:016x}",
            crate::sim::golden::fnv1a64(&self.display.panel_pixels())
        )
    }

    pub fn golden_context(&self) -> Option<&Arc<crate::sim::golden::GoldenContext>> {
        self.options.golden.as_ref()
    }

    pub fn render_initial(&mut self) {
        self.app
            .render_and_flush(&self.display, RefreshMode::ForceFull);
    }

    pub fn advance_time_and_tick(&mut self, delta: Duration) -> RefreshMode {
        self.app.advance_virtual_time(delta);
        let mode = self.app.tick_timers();
        if mode != RefreshMode::None && !self.app.exit_requested() {
            self.app.render_and_flush(&self.display, mode);
        }
        mode
    }

    pub fn tick_and_render(&mut self) -> RefreshMode {
        let mode = self.app.tick_timers();
        if mode != RefreshMode::None && !self.app.exit_requested() {
            self.app.render_and_flush(&self.display, mode);
        }
        mode
    }

    pub fn drain_bt_until<F>(&mut self, mut predicate: F, timeout: Duration) -> bool
    where
        F: FnMut(&WriterApp) -> bool,
    {
        let deadline = Instant::now() + timeout;
        loop {
            let mode = self.app.tick_timers();
            if mode != RefreshMode::None && !self.app.exit_requested() {
                self.app.render_and_flush(&self.display, mode);
            }
            if predicate(&self.app) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn render_sleep_to_display(&mut self) -> Result<(), String> {
        let pixels = self.app.render_sleep_screen();
        let req = DrawGrayRequest::full_screen(
            &pixels,
            NATIVE_W as u16,
            NATIVE_H as u16,
            Waveform::Gc16,
            true,
        );
        self.display
            .draw_gray(req)
            .map_err(|e| format!("sleep draw_gray failed: {}", e))
    }

    pub fn render_status_to_display(&mut self, message: &str) -> Result<(), String> {
        let pixels = self.app.render_status_screen(message);
        let req = DrawGrayRequest::full_screen(
            &pixels,
            NATIVE_W as u16,
            NATIVE_H as u16,
            Waveform::Gc16,
            true,
        );
        self.display
            .draw_gray(req)
            .map_err(|e| format!("status draw_gray failed: {}", e))
    }

    pub fn capture(
        &mut self,
        slug: &str,
        title: &str,
        note: &str,
    ) -> Result<Vec<RecordedDrawCall>, String> {
        self.frame_counter += 1;
        let idx = self.frame_counter;
        let calls = self.display.take_calls();
        let wait_calls_delta = self.display.take_wait_calls_delta();
        let panel = self.display.panel_pixels();
        // Stable FNV-1a hash of the native panel pixels, printed so
        // CI logs carry a comparable per-checkpoint fingerprint
        // (golden-pixel comparisons read this line).
        let hash = crate::sim::golden::fnv1a64(&panel);
        println!(
            "[sim-hash] {}/{:02}_{} {:016x}",
            self.scenario_id, idx, slug, hash
        );

        let (img_w, img_h, gray_pixels) = if self.options.native_orientation {
            (NATIVE_W, NATIVE_H, panel)
        } else {
            unproject_native_to_logical(&panel, NATIVE_W, NATIVE_H, self.app.config().orientation)
        };

        let mut raw_rel_path = None;
        let mut dirty_rel_path = None;

        if self.options.write_pngs {
            if let Some(out_dir) = &self.out_dir {
                let raw_rel = format!("{}/{:02}_{}.png", self.scenario_id, idx, slug);
                let raw_abs = out_dir.join(&raw_rel);
                write_grayscale_png(&raw_abs, img_w as u32, img_h as u32, &gray_pixels)?;
                raw_rel_path = Some(raw_rel);

                if self.options.dirty_overlay {
                    let overlay_rects: Vec<LogicalOverlayRect> = calls
                        .iter()
                        .map(|c| {
                            let (rx, ry, rw, rh) = if self.options.native_orientation {
                                (
                                    usize::from(c.x),
                                    usize::from(c.y),
                                    usize::from(c.w),
                                    usize::from(c.h),
                                )
                            } else {
                                project_native_rect_to_logical(
                                    c.x,
                                    c.y,
                                    c.w,
                                    c.h,
                                    NATIVE_W,
                                    NATIVE_H,
                                    self.app.config().orientation,
                                )
                            };
                            LogicalOverlayRect {
                                x: rx,
                                y: ry,
                                w: rw,
                                h: rh,
                                waveform: c.waveform,
                                is_flashing: c.is_flashing,
                            }
                        })
                        .collect();
                    let rgb = compose_dirty_overlay_rgb(&gray_pixels, img_w, img_h, &overlay_rects);
                    let dirty_rel = format!("{}/{:02}_{}.dirty.png", self.scenario_id, idx, slug);
                    let dirty_abs = out_dir.join(&dirty_rel);
                    write_rgb_png(&dirty_abs, img_w as u32, img_h as u32, &rgb)?;
                    dirty_rel_path = Some(dirty_rel);
                }
            }
        }

        let metrics = self.app.doc_buffer().text_metrics();
        let ime_phase_label = match self.app.ime().phase() {
            ImePhase::Idle => "Idle",
            ImePhase::PreEdit => "PreEdit",
            ImePhase::InlineConvert => "InlineConvert",
            ImePhase::CandidateBar => "CandidateBar",
        }
        .to_string();

        self.frames.push(FrameRecord {
            title: title.to_string(),
            note: note.to_string(),
            raw_rel_path,
            dirty_rel_path,
            image_w: img_w,
            image_h: img_h,
            orientation_label: loc::screen_orientation_label(self.app.config().orientation)
                .to_string(),
            direction_label: loc::writing_direction_short(self.app.config().direction).to_string(),
            font_label: loc::writer_font_family_label(self.app.config().font_family).to_string(),
            font_size_px: self.app.config().font_size_px,
            font_weight: self.app.config().font_weight,
            ime_phase_label,
            char_count: metrics.visible_grapheme_count,
            genko_label: format!(
                "{}枚",
                loc::format_genko_sheets(metrics.genko_cells, GENKO_CELLS_PER_SHEET)
            ),
            draft_id: self.app.current_draft_id().to_string(),
            doc_dirty: self.app.doc_dirty(),
            menu_open: self.app.menu_open(),
            has_phantom_gap: self.app.has_phantom_gap(),
            draft_focus_mode: self.app.config().draft_focus_mode,
            draw_calls: calls.clone(),
            wait_calls_delta,
        });

        Ok(calls)
    }
}

impl Drop for SimSession {
    fn drop(&mut self) {
        self.app.bt_mut().shutdown(Duration::from_secs(2));
    }
}
