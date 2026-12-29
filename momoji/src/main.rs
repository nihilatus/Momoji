use momoji::app::{
    build_ime_controller_with_lexicon, load_composite_lexicon, RefreshMode, WriterApp,
    WriterAppDeps,
};
use momoji::assets::{ASSETS_SUBDIR, FONTS_SUBDIR};
use momoji::config::AppConfig;
use momoji::ime::UserDictionaryStore;
use momoji::render::SwashFontEngine;
use momoji::runtime::board::kobo_clara_bw as board;
use momoji::runtime::event_loop::{run_event_loop_with, EventLoopConfig};
use momoji::runtime::perf::{log_frame_perf, LoopPerfInput};
use momoji::runtime::preflight::{
    base_dir_or_exit_with_default, exit_missing_required_asset, load_dictionary,
    validate_required_assets, BaseDirRequirement,
};
use momoji::runtime::probe::run_probe_hw;
use momoji::runtime::shutdown::run_shutdown_with;
use momoji::runtime::{
    install_signal_handlers, schedule_startup_bluetooth_if_enabled, RuntimePlatform,
};
use momoji::sys_util::{self, duration_us, perf_debug_enabled, perf_us_display, PerfMs};
use momoji::writer::{DraftRepository, TYPESET_PROFILE_JA};
use std::env;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn main() {
    let mut platform = board::KoboRuntimePlatform;
    let caps = platform.capabilities();
    let args: Vec<String> = env::args().collect();
    if args.iter().any(|a| a == "--check-assets") {
        let base_dir = base_dir_or_exit_with_default(
            BaseDirRequirement::DefaultAllowed,
            caps.default_base_dir,
        );
        if let Err(error) = validate_required_assets(&base_dir) {
            eprintln!(
                "[assets] Required asset validation failed for {}: {error}",
                base_dir.display()
            );
            eprintln!(
                "[assets] Install the full momoji-release package; momoji-update has no assets"
            );
            std::process::exit(1);
        }
        eprintln!("[assets] All required font and Mozc assets are valid");
        return;
    }
    if args.iter().any(|a| a == "--probe-wal") {
        let base_dir = base_dir_or_exit_with_default(
            BaseDirRequirement::IsolatedWalProbe,
            caps.default_base_dir,
        );
        if let Err(error) = momoji::writer::wal::run_wal_io_probe(&base_dir.join("drafts")) {
            eprintln!("[wal-probe] probe failed: {error}");
            std::process::exit(1);
        }
        return;
    }
    let probe_only = args.iter().any(|a| a == "--probe-hw");
    let perf_enabled = !probe_only && perf_debug_enabled();
    let startup_t0 = perf_enabled.then(Instant::now);

    let t_fb = perf_enabled.then(Instant::now);
    let fb = board::open_display().unwrap_or_else(|e| {
        eprintln!("[display] Failed to initialize framebuffer: {e}");
        std::process::exit(1);
    });
    let fb_open_us = t_fb.map(|t| duration_us(t.elapsed())).unwrap_or(0);

    let mut hw = board::detect_hardware();
    if probe_only {
        run_probe_hw(&fb, &hw);
        return;
    }
    if perf_enabled {
        eprintln!("[perf] {} enabled", sys_util::ENV_PERF_DEBUG);
    }

    let base_dir =
        base_dir_or_exit_with_default(BaseDirRequirement::DefaultAllowed, caps.default_base_dir);
    eprintln!(
        "[momoji] Starting standalone Writer Deck (base={}, screen={}x{})",
        base_dir.display(),
        fb.width,
        fb.height
    );
    board::sync_and_log_kernel_timezone("startup");

    let running = Arc::new(AtomicBool::new(true));
    let (input_rx, existing_keyboard) =
        board::spawn_input(Arc::clone(&running), fb.width, fb.height);

    let config_path = base_dir.join("momoji.conf");
    let config = AppConfig::load_file(&config_path);
    if config.brightness.is_some() || config.warmth.is_some() {
        hw.set_frontlight(config.brightness, config.warmth);
    }
    let device_state = hw.read_state();

    let t_fonts = perf_enabled.then(Instant::now);
    let fonts_dir = base_dir.join(ASSETS_SUBDIR).join(FONTS_SUBDIR);
    let fonts = SwashFontEngine::load_from_dir_strict_with_lang(
        &fonts_dir,
        TYPESET_PROFILE_JA.vertical_gsub_lang_tag,
    )
    .unwrap_or_else(|e| exit_missing_required_asset(&e));
    let fonts_us = t_fonts.map(|t| duration_us(t.elapsed())).unwrap_or(0);

    let t_dict = perf_enabled.then(Instant::now);
    let dict = load_dictionary(&base_dir).unwrap_or_else(|e| exit_missing_required_asset(&e));
    let dict_us = t_dict.map(|t| duration_us(t.elapsed())).unwrap_or(0);

    let t_user_dict = perf_enabled.then(Instant::now);
    let user_store = UserDictionaryStore::open(&base_dir.join("dict"));
    let user_dict_us = t_user_dict.map(|t| duration_us(t.elapsed())).unwrap_or(0);

    let lexicon = load_composite_lexicon(Some(&base_dir));
    let ime = build_ime_controller_with_lexicon(dict, user_store, Arc::clone(&lexicon));

    let t_drafts = perf_enabled.then(Instant::now);
    let drafts = DraftRepository::open(base_dir.join("drafts"));
    let drafts_open_us = t_drafts.map(|t| duration_us(t.elapsed())).unwrap_or(0);

    let t_bt = perf_enabled.then(Instant::now);
    let bt = board::spawn_bluetooth();
    let bt_spawn_us = t_bt.map(|t| duration_us(t.elapsed())).unwrap_or(0);

    let initial_kb_name = existing_keyboard.as_ref().map(|(name, _)| name.clone());
    schedule_startup_bluetooth_if_enabled(&bt, &config, existing_keyboard, caps.has_bluetooth);

    let t_app_new = perf_enabled.then(Instant::now);
    let (w, h) = (fb.width as usize, fb.height as usize);
    let mut app = WriterApp::new(WriterAppDeps {
        config,
        config_path,
        ime: Box::new(ime),
        lexicon,
        drafts,
        fonts,
        bt,
        device_state,
        native_w: w,
        native_h: h,
    });
    let app_new_us = t_app_new.map(|t| duration_us(t.elapsed())).unwrap_or(0);
    app.set_device_capabilities(caps);
    app.enable_async_autosave();
    app.set_active_keyboard_name(initial_kb_name);
    install_signal_handlers();

    let t_first = perf_enabled.then(Instant::now);
    app.render_and_flush(&fb, RefreshMode::ForceFull);
    let first_frame_us = t_first.map(|t| duration_us(t.elapsed())).unwrap_or(0);

    if let Some(t0) = startup_t0 {
        eprintln!(
            "[perf][startup] total={} fb_open={} fonts={} dict={} user_dict={} drafts_open={} bt_spawn={} app_new={} first_frame={}",
            PerfMs(t0.elapsed()),
            perf_us_display(fb_open_us),
            perf_us_display(fonts_us),
            perf_us_display(dict_us),
            perf_us_display(user_dict_us),
            perf_us_display(drafts_open_us),
            perf_us_display(bt_spawn_us),
            perf_us_display(app_new_us),
            perf_us_display(first_frame_us),
        );
        log_frame_perf(
            &LoopPerfInput {
                kind: "startup",
                batch_len: 0,
                key_summary: "-",
                key_dur: Duration::ZERO,
                touch_dur: Duration::ZERO,
            },
            None,
            app.take_last_frame_perf(),
        );
    }

    run_event_loop_with(
        &mut app,
        &fb,
        &mut hw,
        &input_rx,
        &running,
        &mut platform,
        EventLoopConfig {
            timings: board::KOBO_RUNTIME_TIMINGS,
            perf_enabled,
        },
    );
    let exit_code = run_shutdown_with(
        app,
        &fb,
        &mut hw,
        &running,
        &mut platform,
        board::KOBO_RUNTIME_TIMINGS,
    );

    // `EinkDisplay` owns the real fbdev mapping; release it explicitly
    // because `std::process::exit` below skips `Drop`.
    drop(fb);

    // Power and persistent-log handling belong to the launcher scripts
    // (start_momoji.sh / debug_momoji.sh). The binary only reports its exit
    // code: 0 = return to Kobo (reboot), 42 = low-battery poweroff.
    std::process::exit(exit_code);
}
