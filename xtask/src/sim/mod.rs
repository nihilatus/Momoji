mod fallback_dict;
mod gallery;
mod golden;
mod harness;
mod image;
mod replay;
mod scenarios;

use golden::GoldenContext;
use harness::{ScenarioResult, SimAssets, SimRenderOptions};
use momoji::assets::AssetId;
use momoji::ime::MozcMmapDictionary;
use momoji::lexicon::{CompositeLexicon, LexiconStore, ZhuyinStore};
use scenarios::all_scenarios;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

struct SimConfig {
    assets_dir: PathBuf,
    out_dir: PathBuf,
    lexicon_path: Option<PathBuf>,
    zhuyin_path: Option<PathBuf>,
    scenario_filters: Vec<String>,
    list_only: bool,
    write_pngs: bool,
    dirty_overlay: bool,
    native_orientation: bool,
    allow_empty_assets: bool,
    update_golden: bool,
}

impl Default for SimConfig {
    fn default() -> Self {
        Self {
            assets_dir: PathBuf::from("target/momoji-assets"),
            out_dir: PathBuf::from("target/sim-output"),
            lexicon_path: None,
            zhuyin_path: None,
            scenario_filters: Vec::new(),
            list_only: false,
            write_pngs: true,
            dirty_overlay: true,
            native_orientation: false,
            allow_empty_assets: false,
            update_golden: false,
        }
    }
}

pub fn run_cli(args: &[String]) {
    if let Err(code) = run_cli_inner(args) {
        std::process::exit(code);
    }
}

fn print_sim_help() {
    eprintln!("Usage:");
    eprintln!("  cargo xtask sim [options]");
    eprintln!();
    eprintln!("Options:");
    eprintln!("  --assets-dir <dir>       Assets directory (default: target/momoji-assets)");
    eprintln!("  --out-dir <dir>          Output directory (default: target/sim-output)");
    eprintln!(
        "  --lexicon <path>         Optional MMLX v2 lexicon file (skips golden pixel checks)"
    );
    eprintln!(
        "  --zhuyin <path>          Optional MMZY v1 Zhuyin index file (skips golden pixel checks)"
    );
    eprintln!("  --scenario <filter>      Filter scenarios by ID/substring (repeatable)");
    eprintln!("  --list                   List built-in scenarios and exit");
    eprintln!("  --no-png                 Run assertions only without writing PNGs/HTML");
    eprintln!("  --no-dirty-overlay       Skip *.dirty.png overlay output");
    eprintln!("  --native-orientation     Export native 1072x1448 panel orientation");
    eprintln!(
        "  --allow-empty-assets     Fall back to asset-free only when bundled assets are missing (bundled assets are used when present)"
    );
    eprintln!(
        "  --update-golden          Rewrite golden-manifest.txt from this run (real assets only)"
    );
    eprintln!("  -h, --help               Show this help");
}

fn parse_args(args: &[String]) -> Result<Option<SimConfig>, String> {
    let mut cfg = SimConfig::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--assets-dir" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--assets-dir requires a path".to_string())?;
                cfg.assets_dir = PathBuf::from(val);
                i += 2;
            }
            "--out-dir" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--out-dir requires a path".to_string())?;
                cfg.out_dir = PathBuf::from(val);
                i += 2;
            }
            "--lexicon" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--lexicon requires a path".to_string())?;
                cfg.lexicon_path = Some(PathBuf::from(val));
                i += 2;
            }
            "--zhuyin" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--zhuyin requires a path".to_string())?;
                cfg.zhuyin_path = Some(PathBuf::from(val));
                i += 2;
            }
            "--scenario" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--scenario requires a filter".to_string())?;
                cfg.scenario_filters.push(val.clone());
                i += 2;
            }
            "--list" => {
                cfg.list_only = true;
                i += 1;
            }
            "--no-png" => {
                cfg.write_pngs = false;
                i += 1;
            }
            "--no-dirty-overlay" => {
                cfg.dirty_overlay = false;
                i += 1;
            }
            "--native-orientation" => {
                cfg.native_orientation = true;
                i += 1;
            }
            "--allow-empty-assets" => {
                cfg.allow_empty_assets = true;
                i += 1;
            }
            "--update-golden" => {
                cfg.update_golden = true;
                i += 1;
            }
            "-h" | "--help" => {
                print_sim_help();
                return Ok(None);
            }
            other => {
                return Err(format!("unknown sim option: {}", other));
            }
        }
    }
    Ok(Some(cfg))
}

fn find_missing_assets(assets_dir: &Path) -> Vec<PathBuf> {
    let mut missing = Vec::new();
    for id in AssetId::ALL {
        if !id.spec().required {
            continue;
        }
        let p = id.path_under_assets(assets_dir);
        let ok = fs::metadata(&p).map(|m| m.len() > 0).unwrap_or(false);
        if !ok {
            missing.push(p);
        }
    }
    missing
}

fn load_sim_assets(
    assets_dir: &Path,
    allow_empty: bool,
    lexicon_path: Option<&Path>,
    zhuyin_path: Option<&Path>,
) -> Result<SimAssets, String> {
    let missing = find_missing_assets(assets_dir);
    if missing.is_empty() {
        let dict_path = AssetId::MozcDict.path_under_assets(assets_dir);
        let conn_path = AssetId::MozcConn.path_under_assets(assets_dir);
        let dict = MozcMmapDictionary::open(&dict_path, &conn_path).map_err(|e| {
            format!(
                "failed to open Mozc dictionary under {}: {}",
                assets_dir.display(),
                e
            )
        })?;
        let lex_store = match lexicon_path {
            Some(path) => {
                let store = LexiconStore::open(path).map_err(|e| {
                    format!("failed to open MMLX v2 lexicon {}: {}", path.display(), e)
                })?;
                println!(
                    "[sim] Loaded MMLX v2 lexicon: {} ({} entries, {} synonym groups)",
                    path.display(),
                    store.entry_count(),
                    store.synonym_group_count()
                );
                Some(store)
            }
            None => None,
        };
        let zhuyin_store = match zhuyin_path {
            Some(path) => {
                let store = ZhuyinStore::open(path).map_err(|e| {
                    format!(
                        "failed to open MMZY v1 Zhuyin index {}: {}",
                        path.display(),
                        e
                    )
                })?;
                println!(
                    "[sim] Loaded MMZY v1 Zhuyin index: {} ({} buckets, {} skeletons, {} entries)",
                    path.display(),
                    store.syllable_bucket_count(),
                    store.skeleton_count(),
                    store.entry_count()
                );
                Some(store)
            }
            None => None,
        };
        let lexicon = if lex_store.is_some() || zhuyin_store.is_some() {
            Some(Arc::new(CompositeLexicon::new_with_zhuyin(
                lex_store,
                zhuyin_store,
            )))
        } else {
            None
        };
        let fingerprint = golden::asset_fingerprint(assets_dir)?;
        return Ok(SimAssets::Real {
            fonts_dir: assets_dir.join("fonts"),
            dict: Arc::new(dict),
            lexicon,
            fingerprint,
        });
    }

    if allow_empty {
        if lexicon_path.is_some() || zhuyin_path.is_some() {
            return Err(
                "--lexicon/--zhuyin require real assets (fonts + Mozc dictionary); cannot use empty fallback"
                    .to_string(),
            );
        }
        eprintln!(
            "[sim] Warning: running with --allow-empty-assets (missing {} asset file(s) under {})",
            missing.len(),
            assets_dir.display()
        );
        return Ok(SimAssets::Empty);
    }

    let mut msg = format!(
        "Missing required Momoji assets in {}:\n",
        assets_dir.display()
    );
    for path in missing {
        let _ = writeln!(msg, "  - {}", path.display());
    }
    msg.push_str("\nPlease build the offline fonts and Mozc dictionary first:\n");
    msg.push_str("  cargo run --release -p xtask -- prepare-assets");
    if assets_dir != Path::new("target/momoji-assets") {
        let _ = write!(msg, " --out-dir {}", assets_dir.display());
    }
    msg.push_str("\n(Or pass --allow-empty-assets to run asset-free instead.)");
    Err(msg)
}

fn write_text_report(
    out_dir: &Path,
    asset_label: &str,
    results: &[ScenarioResult],
) -> Result<(), String> {
    let mut txt = String::new();
    let _ = writeln!(txt, "Momoji Headless Simulator Report");
    let _ = writeln!(txt, "Assets: {}", asset_label);
    let passed = results.iter().filter(|r| r.error.is_none()).count();
    let _ = writeln!(txt, "Passed: {}/{}", passed, results.len());
    let _ = writeln!(txt);
    for res in results {
        let status = if res.error.is_none() { "PASS" } else { "FAIL" };
        let _ = writeln!(
            txt,
            "[{}] {} ({} frames) - {}",
            status,
            res.id,
            res.frames.len(),
            res.description
        );
        if let Some(err) = &res.error {
            let _ = writeln!(txt, "  Error: {}", err);
        }
        for (idx, frame) in res.frames.iter().enumerate() {
            let _ = writeln!(
                txt,
                "    {:02}. {} [{}x{}, {}] calls={}",
                idx + 1,
                frame.title,
                frame.image_w,
                frame.image_h,
                frame.orientation_label,
                frame.draw_calls.len()
            );
        }
    }
    let path = out_dir.join("report.txt");
    fs::write(&path, txt).map_err(|e| format!("failed to write {}: {}", path.display(), e))
}

fn build_golden_context(
    cfg: &SimConfig,
    assets: &SimAssets,
) -> Result<Option<Arc<GoldenContext>>, String> {
    let path = golden::manifest_path();
    if cfg.lexicon_path.is_some() || cfg.zhuyin_path.is_some() {
        if cfg.update_golden {
            return Err("--update-golden cannot be used with --lexicon or --zhuyin".to_string());
        }
        eprintln!(
            "[sim] Warning: custom --lexicon/--zhuyin specified, golden pixel comparison skipped"
        );
        return Ok(None);
    }
    if cfg.update_golden {
        if !assets.is_real() {
            return Err(
                "--update-golden requires real assets (bundled fonts + Mozc dictionary)"
                    .to_string(),
            );
        }
        return Ok(Some(Arc::new(GoldenContext::load_update(&path)?)));
    }
    if !assets.is_real() {
        eprintln!("[sim] Warning: asset-free mode, golden pixel comparison skipped");
        return Ok(None);
    }
    Ok(Some(Arc::new(GoldenContext::load_compare(
        &path,
        assets.fingerprint(),
    )?)))
}

fn run_cli_inner(args: &[String]) -> Result<(), i32> {
    let cfg = match parse_args(args) {
        Ok(Some(c)) => c,
        Ok(None) => return Ok(()),
        Err(err) => {
            eprintln!("[sim] Error: {}", err);
            print_sim_help();
            return Err(2);
        }
    };

    if cfg.list_only {
        for sc in all_scenarios() {
            println!("{:<40} {}", sc.id, sc.description);
        }
        return Ok(());
    }

    let selected: Vec<_> = all_scenarios()
        .iter()
        .filter(|sc| {
            cfg.scenario_filters.is_empty()
                || cfg
                    .scenario_filters
                    .iter()
                    .any(|f| sc.id == f || sc.id.contains(f.as_str()))
        })
        .collect();

    if selected.is_empty() {
        eprintln!(
            "[sim] No scenarios matched filter(s): {:?}",
            cfg.scenario_filters
        );
        return Err(2);
    }

    let assets = match load_sim_assets(
        &cfg.assets_dir,
        cfg.allow_empty_assets,
        cfg.lexicon_path.as_deref(),
        cfg.zhuyin_path.as_deref(),
    ) {
        Ok(a) => a,
        Err(err) => {
            eprintln!("[sim] {}", err);
            return Err(1);
        }
    };

    if cfg.write_pngs {
        if cfg.out_dir.exists() {
            for sc in &selected {
                let sc_dir = cfg.out_dir.join(sc.id);
                if sc_dir.exists() {
                    let _ = fs::remove_dir_all(&sc_dir);
                }
            }
        }
        if let Err(err) = fs::create_dir_all(&cfg.out_dir) {
            eprintln!(
                "[sim] Failed to create output directory {}: {}",
                cfg.out_dir.display(),
                err
            );
            return Err(1);
        }
    }

    let golden = match build_golden_context(&cfg, &assets) {
        Ok(ctx) => ctx,
        Err(err) => {
            eprintln!("[sim] {err}");
            return Err(1);
        }
    };
    let render_opts = SimRenderOptions {
        write_pngs: cfg.write_pngs,
        dirty_overlay: cfg.dirty_overlay,
        native_orientation: cfg.native_orientation,
        golden,
    };
    let out_opt = cfg.write_pngs.then_some(cfg.out_dir.as_path());

    println!(
        "[sim] Running {} scenario(s) ({})",
        selected.len(),
        assets.label()
    );

    let mut results = Vec::with_capacity(selected.len());
    for sc in selected {
        let res = (sc.run)(&assets, out_opt, render_opts.clone());
        if let Some(err) = &res.error {
            eprintln!("[FAIL] {} ({} frames): {}", res.id, res.frames.len(), err);
        } else {
            println!("[PASS] {} ({} frames)", res.id, res.frames.len());
        }
        results.push(res);
    }

    if cfg.write_pngs {
        if let Err(err) = write_text_report(&cfg.out_dir, assets.label(), &results) {
            eprintln!("[sim] Failed writing report.txt: {}", err);
            return Err(1);
        }
        if let Err(err) =
            gallery::write_gallery_html(&cfg.out_dir, assets.label(), cfg.dirty_overlay, &results)
        {
            eprintln!("[sim] Failed writing index.html: {}", err);
            return Err(1);
        }
        println!(
            "[sim] Gallery written to {}",
            cfg.out_dir.join("index.html").display()
        );
    }

    let failed = results.iter().filter(|r| r.error.is_some()).count();
    let total_frames: usize = results.iter().map(|r| r.frames.len()).sum();
    println!(
        "[sim] Summary: {}/{} scenarios passed, {} total frames captured",
        results.len() - failed,
        results.len(),
        total_frames
    );

    if let Some(gctx) = &render_opts.golden {
        if gctx.update {
            if failed > 0 {
                eprintln!(
                    "[sim] --update-golden refused: {failed} scenario(s) failed; manifest unchanged"
                );
                return Err(1);
            }
            match gctx.write_manifest(assets.fingerprint()) {
                Ok(count) => println!(
                    "[sim] Golden manifest updated: {} ({count} checkpoints, fingerprint {})",
                    gctx.path.display(),
                    assets.fingerprint()
                ),
                Err(err) => {
                    eprintln!("[sim] {err}");
                    return Err(1);
                }
            }
        }
    }

    if failed > 0 {
        Err(1)
    } else {
        Ok(())
    }
}
