use crate::sim::fallback_dict::{FallbackSimDictionary, SharedKkcDictionary};
use crate::sim::image::{
    compose_dirty_overlay_rgb, project_native_rect_to_logical, unproject_native_to_logical,
    write_grayscale_png, write_rgb_png, LogicalOverlayRect,
};
use momoji::app::{build_ime_controller_with_lexicon, RefreshMode, WriterApp, WriterAppDeps};
use momoji::bluetooth::{BluetoothBackend, BluetoothService, BtStatusSnapshot, ConnectOutcome};
use momoji::config::AppConfig;
use momoji::display::{DisplayBackend, DisplayError, DrawGrayRequest, Waveform};
use momoji::hardware::{DeviceState, HardwareBackend};
use momoji::ime::{ImePhase, KkcDictionary, UserDictionaryStore};
use momoji::kernel::BtDeviceRow;
use momoji::kernel::{HardwareKeyStroke, KeyCode, PhysicalKeyboardLayout, SysfsKeyboardNode};
use momoji::lexicon::CompositeLexicon;
use momoji::render::{logical_to_native_touch, SwashFontEngine};
use momoji::ui::{compute_menu_layout, hit_test_overlay_menu, MenuTouchAction};
use momoji::writer::{format_genko_sheets, DraftRepository};
use momoji_test_support::TestSandbox;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub const NATIVE_W: usize = 1072;
pub const NATIVE_H: usize = 1448;

#[derive(Clone)]
pub enum SimAssets {
    Real {
        fonts_dir: PathBuf,
        dict: Arc<dyn KkcDictionary + Send + Sync>,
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

pub struct VirtualEinkDisplay {
    pub width: usize,
    pub height: usize,
    panel_pixels: RefCell<Vec<u8>>,
    pending_calls: RefCell<Vec<RecordedDrawCall>>,
    wait_calls: Cell<usize>,
    last_captured_wait_calls: Cell<usize>,
}

impl VirtualEinkDisplay {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            panel_pixels: RefCell::new(vec![0xFFu8; width * height]),
            pending_calls: RefCell::new(Vec::new()),
            wait_calls: Cell::new(0),
            last_captured_wait_calls: Cell::new(0),
        }
    }

    pub fn take_calls(&self) -> Vec<RecordedDrawCall> {
        std::mem::take(&mut *self.pending_calls.borrow_mut())
    }

    pub fn take_wait_calls_delta(&self) -> usize {
        let total = self.wait_calls.get();
        let prev = self.last_captured_wait_calls.replace(total);
        total.saturating_sub(prev)
    }

    pub fn wait_calls(&self) -> usize {
        self.wait_calls.get()
    }

    pub fn panel_pixels(&self) -> Vec<u8> {
        self.panel_pixels.borrow().clone()
    }
}

impl DisplayBackend for VirtualEinkDisplay {
    fn width(&self) -> u16 {
        self.width as u16
    }
    fn height(&self) -> u16 {
        self.height as u16
    }
    fn draw_gray(&self, req: DrawGrayRequest<'_>) -> Result<(), DisplayError> {
        let (w, h, x0, y0) = (
            usize::from(req.width),
            usize::from(req.height),
            usize::from(req.x),
            usize::from(req.y),
        );
        let required = w.checked_mul(h).ok_or(DisplayError::InvalidBuffer)?;
        if req.data.len() < required {
            return Err(DisplayError::InvalidBuffer);
        }
        if x0.saturating_add(w) > self.width || y0.saturating_add(h) > self.height {
            return Err(DisplayError::InvalidLayout);
        }
        let mut panel = self.panel_pixels.borrow_mut();
        for row in 0..h {
            let dst_start = (y0 + row) * self.width + x0;
            let src_start = row * w;
            panel[dst_start..dst_start + w].copy_from_slice(&req.data[src_start..src_start + w]);
        }
        self.pending_calls.borrow_mut().push(RecordedDrawCall {
            x: req.x,
            y: req.y,
            w: req.width,
            h: req.height,
            waveform: req.waveform,
            is_flashing: req.is_flashing,
        });
        Ok(())
    }

    fn wait_for_complete(&self) -> Result<(), DisplayError> {
        self.wait_calls.set(self.wait_calls.get() + 1);
        Ok(())
    }
}

pub struct VirtualHardware {
    pub state: DeviceState,
}

impl Default for VirtualHardware {
    fn default() -> Self {
        Self {
            state: DeviceState {
                brightness: 30,
                warmth: 20,
                battery_pct: 85,
                has_brightness: true,
                has_warmth: true,
                is_charging: false,
            },
        }
    }
}

impl HardwareBackend for VirtualHardware {
    fn set_frontlight(&mut self, brightness: Option<u8>, warmth: Option<u8>) {
        if let Some(b) = brightness {
            self.state.brightness = b.min(100);
        }
        if let Some(w) = warmth {
            self.state.warmth = w.min(100);
        }
    }

    fn read_state(&mut self) -> DeviceState {
        self.state
    }
}

#[derive(Clone)]
pub struct MockBtState {
    pub powered: bool,
    pub scanning: bool,
    pub status_text: String,
    pub devices: Vec<BtDeviceRow>,
    pub uhid_nodes: Vec<SysfsKeyboardNode>,
}

impl Default for MockBtState {
    fn default() -> Self {
        Self {
            powered: true,
            scanning: false,
            status_text: "Bluetooth 待機中".to_string(),
            devices: Vec::new(),
            uhid_nodes: Vec::new(),
        }
    }
}

pub struct VirtualBluetoothBackend {
    shared: Arc<Mutex<MockBtState>>,
}

impl VirtualBluetoothBackend {
    pub fn new(shared: Arc<Mutex<MockBtState>>) -> Self {
        Self { shared }
    }
}

impl BluetoothBackend for VirtualBluetoothBackend {
    fn refresh_status(&mut self) -> BtStatusSnapshot {
        let st = self.shared.lock().unwrap();
        BtStatusSnapshot {
            powered: st.powered,
            scanning: st.scanning,
            status_text: st.status_text.clone(),
            pairing_prompt: None,
            connecting_mac: None,
            devices: st.devices.clone(),
            was_activated: st.powered,
        }
    }

    fn set_powered(&mut self, enabled: bool) -> Result<(), String> {
        let mut st = self.shared.lock().unwrap();
        st.powered = enabled;
        if !enabled {
            st.scanning = false;
            st.status_text = "Bluetooth オフ".to_string();
        } else {
            st.status_text = "Bluetooth 待機中".to_string();
        }
        Ok(())
    }

    fn set_scanning(&mut self, enabled: bool) -> Result<(), String> {
        let mut st = self.shared.lock().unwrap();
        st.scanning = enabled;
        st.status_text = if enabled {
            "周辺デバイスをスキャン中...".to_string()
        } else {
            "Bluetooth 待機中".to_string()
        };
        Ok(())
    }

    fn connect_device(&mut self, mac: &str) -> Result<ConnectOutcome, String> {
        let mut st = self.shared.lock().unwrap();
        for dev in &mut st.devices {
            if dev.mac.eq_ignore_ascii_case(mac) {
                dev.connected = true;
                dev.paired = true;
                return Ok(ConnectOutcome {
                    mac: dev.mac.clone(),
                    name: Some(dev.name.clone()),
                    paired: true,
                });
            }
        }
        Err("対象デバイスが見つかりません".to_string())
    }

    fn disconnect_device(&mut self, mac: &str) -> Result<(), String> {
        let mut st = self.shared.lock().unwrap();
        for dev in &mut st.devices {
            if dev.mac.eq_ignore_ascii_case(mac) {
                dev.connected = false;
                return Ok(());
            }
        }
        Ok(())
    }

    fn remove_device(&mut self, mac: &str) -> Result<(), String> {
        let mut st = self.shared.lock().unwrap();
        st.devices.retain(|d| !d.mac.eq_ignore_ascii_case(mac));
        Ok(())
    }
}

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
                    SwashFontEngine::load_from_dir(fonts_dir),
                    Box::new(SharedKkcDictionary(Arc::clone(dict))),
                ),
                SimAssets::Empty => (
                    SwashFontEngine::empty(),
                    Box::new(FallbackSimDictionary::new()),
                ),
            };

        let lexicon = Arc::new(CompositeLexicon::static_only());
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
            ime,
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

    pub fn press(&mut self, stroke: HardwareKeyStroke) -> RefreshMode {
        let mode = self.app.handle_key_stroke(stroke);
        if mode != RefreshMode::None && !self.app.exit_requested() {
            self.app.render_and_flush(&self.display, mode);
        }
        mode
    }

    pub fn press_key(&mut self, key: KeyCode) -> RefreshMode {
        self.press(HardwareKeyStroke::simple(key))
    }

    pub fn type_ascii(&mut self, text: &str) -> Result<(), String> {
        for ch in text.chars() {
            let layout = self.app.config().ime.keyboard_layout;
            let stroke = char_to_keystroke(ch, layout).ok_or_else(|| {
                format!(
                    "unsupported ASCII character {:?} for layout {:?}",
                    ch, layout
                )
            })?;
            self.press(stroke);
        }
        Ok(())
    }

    pub fn tap_logical(&mut self, lx: f32, ly: f32) -> RefreshMode {
        let (nx, ny) = logical_to_native_touch(
            self.app.config().orientation,
            NATIVE_W as u16,
            NATIVE_H as u16,
            lx,
            ly,
        );
        let mode = self.app.handle_touch_tap(nx, ny, &mut self.hw);
        if mode != RefreshMode::None && !self.app.exit_requested() {
            self.app.render_and_flush(&self.display, mode);
        }
        mode
    }

    pub fn tap_rect_center(&mut self, rect: momoji::kernel::RectF) -> RefreshMode {
        self.tap_logical(rect.center_x(), rect.center_y())
    }

    /// Finds the target control inside the open overlay menu by grid-sampling
    /// `hit_test_overlay_menu` across `layout.card`, selecting the largest contiguous matched
    /// region's centroid, and tapping it through `logical_to_native_touch`.
    pub fn tap_menu_action<F>(&mut self, label: &str, matcher: F) -> Result<RefreshMode, String>
    where
        F: Fn(&MenuTouchAction) -> bool,
    {
        if !self.app.menu_open() {
            return Err(format!("menu is closed when trying to tap '{}'", label));
        }
        let (lw, lh) = self.logical_size();
        let state = self.app.build_menu_state();
        let layout = compute_menu_layout(lw, lh);
        let step = 4usize;

        let min_x = (layout.card.left.ceil() as usize).saturating_add(1);
        let max_x = (layout.card.right.floor() as usize).saturating_sub(1);
        let min_y = (layout.card.top.ceil() as usize).saturating_add(1);
        let max_y = (layout.card.bottom.floor() as usize).saturating_sub(1);

        let cols = (max_x.saturating_sub(min_x)) / step + 1;
        let rows = (max_y.saturating_sub(min_y)) / step + 1;
        let mut grid = vec![false; cols * rows];

        for gy in 0..rows {
            let y = (min_y + gy * step) as f32;
            for gx in 0..cols {
                let x = (min_x + gx * step) as f32;
                let action = hit_test_overlay_menu(lw, lh, &state, x, y);
                if matcher(&action) {
                    grid[gy * cols + gx] = true;
                }
            }
        }

        let mut visited = vec![false; cols * rows];
        let mut best_cluster: Vec<(usize, usize)> = Vec::new();

        for gy in 0..rows {
            for gx in 0..cols {
                let idx = gy * cols + gx;
                if !grid[idx] || visited[idx] {
                    continue;
                }
                let mut cluster = Vec::new();
                let mut queue = VecDeque::new();
                visited[idx] = true;
                queue.push_back((gx, gy));
                while let Some((cx, cy)) = queue.pop_front() {
                    cluster.push((cx, cy));
                    let neighbors = [
                        cx.checked_sub(1).map(|nx| (nx, cy)),
                        (cx + 1 < cols).then_some((cx + 1, cy)),
                        cy.checked_sub(1).map(|ny| (cx, ny)),
                        (cy + 1 < rows).then_some((cx, cy + 1)),
                    ];
                    for (nx, ny) in neighbors.into_iter().flatten() {
                        let nidx = ny * cols + nx;
                        if grid[nidx] && !visited[nidx] {
                            visited[nidx] = true;
                            queue.push_back((nx, ny));
                        }
                    }
                }
                if cluster.len() > best_cluster.len() {
                    best_cluster = cluster;
                }
            }
        }

        if best_cluster.is_empty() {
            return Err(format!(
                "no hit-test point matched menu target '{}' (tab={:?})",
                label, state.active_tab
            ));
        }

        let sum_x: f32 = best_cluster
            .iter()
            .map(|&(gx, _)| (min_x + gx * step) as f32)
            .sum();
        let sum_y: f32 = best_cluster
            .iter()
            .map(|&(_, gy)| (min_y + gy * step) as f32)
            .sum();
        let n = best_cluster.len() as f32;
        let mut tx = sum_x / n;
        let mut ty = sum_y / n;

        if !matcher(&hit_test_overlay_menu(lw, lh, &state, tx, ty)) {
            let (gx, gy) = best_cluster[best_cluster.len() / 2];
            tx = (min_x + gx * step) as f32;
            ty = (min_y + gy * step) as f32;
            if !matcher(&hit_test_overlay_menu(lw, lh, &state, tx, ty)) {
                return Err(format!(
                    "resolved point ({:.1}, {:.1}) did not match '{}'",
                    tx, ty, label
                ));
            }
        }

        Ok(self.tap_logical(tx, ty))
    }

    pub fn tap_menu_exact(&mut self, expected: MenuTouchAction) -> Result<RefreshMode, String> {
        let label = format!("{:?}", expected);
        self.tap_menu_action(&label, |a| a == &expected)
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
        let ime_phase_label = match self.app.ime.phase() {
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
            orientation_label: self.app.config().orientation.jp_label().to_string(),
            direction_label: self.app.config().direction.jp_short().to_string(),
            font_label: self.app.config().font_family.jp_label().to_string(),
            font_size_px: self.app.config().font_size_px,
            font_weight: self.app.config().font_weight,
            ime_phase_label,
            char_count: metrics.visible_grapheme_count,
            genko_label: format!("{}枚", format_genko_sheets(metrics.genko_cells)),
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
        self.app.bt.shutdown(Duration::from_secs(2));
    }
}

pub fn char_to_keystroke(ch: char, layout: PhysicalKeyboardLayout) -> Option<HardwareKeyStroke> {
    if ch.is_ascii_lowercase() {
        let key = match ch {
            'a' => KeyCode::A,
            'b' => KeyCode::B,
            'c' => KeyCode::C,
            'd' => KeyCode::D,
            'e' => KeyCode::E,
            'f' => KeyCode::F,
            'g' => KeyCode::G,
            'h' => KeyCode::H,
            'i' => KeyCode::I,
            'j' => KeyCode::J,
            'k' => KeyCode::K,
            'l' => KeyCode::L,
            'm' => KeyCode::M,
            'n' => KeyCode::N,
            'o' => KeyCode::O,
            'p' => KeyCode::P,
            'q' => KeyCode::Q,
            'r' => KeyCode::R,
            's' => KeyCode::S,
            't' => KeyCode::T,
            'u' => KeyCode::U,
            'v' => KeyCode::V,
            'w' => KeyCode::W,
            'x' => KeyCode::X,
            'y' => KeyCode::Y,
            'z' => KeyCode::Z,
            _ => unreachable!(),
        };
        return Some(HardwareKeyStroke::simple(key));
    }
    if ch.is_ascii_uppercase() {
        let lower = char_to_keystroke(ch.to_ascii_lowercase(), layout)?;
        return Some(HardwareKeyStroke::with_mods(lower.key, true, false, false));
    }
    match ch {
        ' ' => return Some(HardwareKeyStroke::simple(KeyCode::Space)),
        '\n' => return Some(HardwareKeyStroke::simple(KeyCode::Enter)),
        '\t' => return Some(HardwareKeyStroke::simple(KeyCode::Tab)),
        '0' => return Some(HardwareKeyStroke::simple(KeyCode::Num0)),
        '1' => return Some(HardwareKeyStroke::simple(KeyCode::Num1)),
        '2' => return Some(HardwareKeyStroke::simple(KeyCode::Num2)),
        '3' => return Some(HardwareKeyStroke::simple(KeyCode::Num3)),
        '4' => return Some(HardwareKeyStroke::simple(KeyCode::Num4)),
        '5' => return Some(HardwareKeyStroke::simple(KeyCode::Num5)),
        '6' => return Some(HardwareKeyStroke::simple(KeyCode::Num6)),
        '7' => return Some(HardwareKeyStroke::simple(KeyCode::Num7)),
        '8' => return Some(HardwareKeyStroke::simple(KeyCode::Num8)),
        '9' => return Some(HardwareKeyStroke::simple(KeyCode::Num9)),
        ',' => return Some(HardwareKeyStroke::simple(KeyCode::Comma)),
        '<' => {
            return Some(HardwareKeyStroke::with_mods(
                KeyCode::Comma,
                true,
                false,
                false,
            ))
        }
        '.' => return Some(HardwareKeyStroke::simple(KeyCode::Period)),
        '>' => {
            return Some(HardwareKeyStroke::with_mods(
                KeyCode::Period,
                true,
                false,
                false,
            ))
        }
        '/' => return Some(HardwareKeyStroke::simple(KeyCode::Slash)),
        '?' => {
            return Some(HardwareKeyStroke::with_mods(
                KeyCode::Slash,
                true,
                false,
                false,
            ))
        }
        '!' => {
            return Some(HardwareKeyStroke::with_mods(
                KeyCode::Num1,
                true,
                false,
                false,
            ))
        }
        '#' => {
            return Some(HardwareKeyStroke::with_mods(
                KeyCode::Num3,
                true,
                false,
                false,
            ))
        }
        '$' => {
            return Some(HardwareKeyStroke::with_mods(
                KeyCode::Num4,
                true,
                false,
                false,
            ))
        }
        '%' => {
            return Some(HardwareKeyStroke::with_mods(
                KeyCode::Num5,
                true,
                false,
                false,
            ))
        }
        _ => {}
    }

    match layout {
        PhysicalKeyboardLayout::Us => match ch {
            '@' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Num2,
                true,
                false,
                false,
            )),
            '^' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Num6,
                true,
                false,
                false,
            )),
            '&' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Num7,
                true,
                false,
                false,
            )),
            '*' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Num8,
                true,
                false,
                false,
            )),
            '(' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Num9,
                true,
                false,
                false,
            )),
            ')' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Num0,
                true,
                false,
                false,
            )),
            '-' => Some(HardwareKeyStroke::simple(KeyCode::Minus)),
            '_' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Minus,
                true,
                false,
                false,
            )),
            '=' => Some(HardwareKeyStroke::simple(KeyCode::Equals)),
            '+' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Equals,
                true,
                false,
                false,
            )),
            '[' => Some(HardwareKeyStroke::simple(KeyCode::LeftBracket)),
            '{' => Some(HardwareKeyStroke::with_mods(
                KeyCode::LeftBracket,
                true,
                false,
                false,
            )),
            ']' => Some(HardwareKeyStroke::simple(KeyCode::RightBracket)),
            '}' => Some(HardwareKeyStroke::with_mods(
                KeyCode::RightBracket,
                true,
                false,
                false,
            )),
            '\\' => Some(HardwareKeyStroke::simple(KeyCode::Backslash)),
            '|' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Backslash,
                true,
                false,
                false,
            )),
            ';' => Some(HardwareKeyStroke::simple(KeyCode::Semicolon)),
            ':' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Semicolon,
                true,
                false,
                false,
            )),
            '\'' => Some(HardwareKeyStroke::simple(KeyCode::Apostrophe)),
            '"' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Apostrophe,
                true,
                false,
                false,
            )),
            '`' => Some(HardwareKeyStroke::simple(KeyCode::Grave)),
            '~' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Grave,
                true,
                false,
                false,
            )),
            _ => None,
        },
        PhysicalKeyboardLayout::Jis => match ch {
            '"' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Num2,
                true,
                false,
                false,
            )),
            '&' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Num6,
                true,
                false,
                false,
            )),
            '\'' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Num7,
                true,
                false,
                false,
            )),
            '(' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Num8,
                true,
                false,
                false,
            )),
            ')' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Num9,
                true,
                false,
                false,
            )),
            '-' => Some(HardwareKeyStroke::simple(KeyCode::Minus)),
            '=' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Minus,
                true,
                false,
                false,
            )),
            '^' => Some(HardwareKeyStroke::simple(KeyCode::Equals)),
            '~' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Equals,
                true,
                false,
                false,
            )),
            '¥' => Some(HardwareKeyStroke::simple(KeyCode::Yen)),
            '|' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Yen,
                true,
                false,
                false,
            )),
            '@' => Some(HardwareKeyStroke::simple(KeyCode::LeftBracket)),
            '`' => Some(HardwareKeyStroke::with_mods(
                KeyCode::LeftBracket,
                true,
                false,
                false,
            )),
            '[' => Some(HardwareKeyStroke::simple(KeyCode::RightBracket)),
            '{' => Some(HardwareKeyStroke::with_mods(
                KeyCode::RightBracket,
                true,
                false,
                false,
            )),
            ']' => Some(HardwareKeyStroke::simple(KeyCode::Backslash)),
            '}' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Backslash,
                true,
                false,
                false,
            )),
            ';' => Some(HardwareKeyStroke::simple(KeyCode::Semicolon)),
            '+' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Semicolon,
                true,
                false,
                false,
            )),
            ':' => Some(HardwareKeyStroke::simple(KeyCode::Apostrophe)),
            '*' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Apostrophe,
                true,
                false,
                false,
            )),
            '\\' => Some(HardwareKeyStroke::simple(KeyCode::Ro)),
            '_' => Some(HardwareKeyStroke::with_mods(
                KeyCode::Ro,
                true,
                false,
                false,
            )),
            _ => None,
        },
    }
}
