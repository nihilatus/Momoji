use crate::sim::harness::{FrameRecord, ScenarioResult};
use momoji::display::Waveform;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn waveform_tag(waveform: Waveform, is_flashing: bool) -> (&'static str, &'static str) {
    if is_flashing {
        ("FULL FLASH GC16", "wf-flash")
    } else {
        match waveform {
            Waveform::Gc16 => ("PARTIAL GC16", "wf-gc16"),
            Waveform::Du => ("PARTIAL DU", "wf-du"),
            Waveform::A2 => ("PARTIAL A2", "wf-a2"),
            Waveform::Auto => ("PARTIAL AUTO", "wf-a2"),
        }
    }
}

pub fn write_gallery_html(
    out_dir: &Path,
    asset_mode_label: &str,
    dirty_overlay_enabled: bool,
    results: &[ScenarioResult],
) -> Result<(), String> {
    let total_scenarios = results.len();
    let passed_scenarios = results.iter().filter(|r| r.error.is_none()).count();
    let total_frames: usize = results.iter().map(|r| r.frames.len()).sum();

    let mut html = String::with_capacity(32_768);
    html.push_str(
        r#"<!DOCTYPE html>
<html lang="zh-Hant">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Momoji Headless Simulator Gallery</title>
<style>
  :root {
    --bg: #f3f4f6;
    --card: #ffffff;
    --border: #d1d5db;
    --text: #111827;
    --muted: #4b5563;
    --accent: #1d4ed8;
    --pass: #15803d;
    --fail: #b91c1c;
  }
  * { box-sizing: border-box; }
  body {
    margin: 0;
    font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "Noto Sans JP", sans-serif;
    background: var(--bg);
    color: var(--text);
    line-height: 1.5;
  }
  header {
    position: sticky;
    top: 0;
    z-index: 20;
    background: #111827;
    color: #f9fafb;
    padding: 14px 20px;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    border-bottom: 1px solid #374151;
  }
  header h1 { margin: 0; font-size: 18px; font-weight: 700; }
  .summary-pills { display: flex; flex-wrap: wrap; gap: 8px; font-size: 13px; }
  .pill {
    background: #1f2937;
    border: 1px solid #374151;
    border-radius: 999px;
    padding: 3px 10px;
  }
  .pill.pass { border-color: #16a34a; color: #86efac; }
  .pill.fail { border-color: #dc2626; color: #fca5a5; }
  .controls { display: flex; gap: 6px; align-items: center; }
  .mode-btn {
    background: #1f2937;
    color: #e5e7eb;
    border: 1px solid #4b5563;
    border-radius: 6px;
    padding: 6px 12px;
    cursor: pointer;
    font-size: 13px;
  }
  .mode-btn.active { background: #2563eb; border-color: #3b82f6; color: #fff; font-weight: 600; }
  .layout {
    display: grid;
    grid-template-columns: 270px 1fr;
    gap: 20px;
    max-width: 1700px;
    margin: 0 auto;
    padding: 20px;
  }
  @media (max-width: 980px) {
    .layout { grid-template-columns: 1fr; }
    nav.sidebar { position: static !important; }
  }
  nav.sidebar {
    position: sticky;
    top: 76px;
    align-self: start;
    background: var(--card);
    border: 1px solid var(--border);
    border-radius: 10px;
    padding: 14px;
  }
  nav.sidebar h2 { margin: 0 0 10px; font-size: 14px; text-transform: uppercase; color: var(--muted); }
  .nav-list { list-style: none; padding: 0; margin: 0; display: flex; flex-direction: column; gap: 6px; }
  .nav-list a {
    display: flex;
    justify-content: space-between;
    align-items: center;
    text-decoration: none;
    color: var(--text);
    padding: 7px 10px;
    border-radius: 6px;
    font-size: 13px;
    border: 1px solid transparent;
  }
  .nav-list a:hover { background: #f9fafb; border-color: var(--border); }
  .status-dot { font-weight: 700; font-size: 12px; }
  .status-dot.pass { color: var(--pass); }
  .status-dot.fail { color: var(--fail); }
  .legend {
    margin-top: 16px;
    padding-top: 12px;
    border-top: 1px solid var(--border);
    font-size: 12px;
    color: var(--muted);
  }
  .legend-item { display: flex; align-items: center; gap: 8px; margin-top: 6px; }
  .swatch { width: 14px; height: 14px; border-radius: 3px; border: 2px solid; flex-shrink: 0; }
  .sw-flash { background: rgba(220,38,38,0.18); border-color: #dc2626; }
  .sw-gc16 { background: rgba(37,99,235,0.20); border-color: #2563eb; }
  .sw-du { background: rgba(22,163,74,0.24); border-color: #16a34a; }
  .sw-a2 { background: rgba(217,119,6,0.22); border-color: #d97706; }

  section.scenario {
    background: var(--card);
    border: 1px solid var(--border);
    border-radius: 12px;
    padding: 18px;
    margin-bottom: 22px;
  }
  .scenario-head {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    align-items: baseline;
    gap: 10px;
    border-bottom: 1px solid var(--border);
    padding-bottom: 10px;
    margin-bottom: 16px;
  }
  .scenario-head h2 { margin: 0; font-size: 18px; }
  .scenario-desc { margin: 4px 0 0; font-size: 14px; color: var(--muted); }
  .error-banner {
    background: #fef2f2;
    border: 1px solid #fecaca;
    color: #991b1b;
    padding: 10px 14px;
    border-radius: 8px;
    margin-bottom: 14px;
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    font-size: 13px;
    white-space: pre-wrap;
  }
  .frames-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(420px, 1fr));
    gap: 18px;
  }
  .frame-card {
    border: 1px solid var(--border);
    border-radius: 10px;
    padding: 12px;
    background: #fafafa;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .frame-title { font-weight: 700; font-size: 15px; }
  .frame-note { font-size: 13px; color: var(--muted); }
  .badges { display: flex; flex-wrap: wrap; gap: 6px; font-size: 11px; }
  .badge {
    background: #e5e7eb;
    color: #1f2937;
    padding: 2px 7px;
    border-radius: 4px;
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
  }
  .img-wrap {
    display: grid;
    gap: 8px;
    background: #d1d5db;
    padding: 8px;
    border-radius: 8px;
  }
  .img-wrap.side-by-side { grid-template-columns: 1fr 1fr; }
  .img-slot { text-align: center; }
  .img-slot figcaption { font-size: 11px; color: #374151; margin-bottom: 4px; font-weight: 600; }
  .img-slot img {
    width: 100%;
    height: auto;
    display: block;
    background: #fff;
    border: 1px solid #9ca3af;
    cursor: zoom-in;
    image-rendering: pixelated;
  }
  body[data-view="raw"] .slot-dirty { display: none; }
  body[data-view="dirty"] .slot-raw { display: none; }
  .draw-calls {
    font-size: 12px;
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    background: #fff;
    border: 1px solid #e5e7eb;
    border-radius: 6px;
    padding: 6px 8px;
  }
  .draw-calls summary { cursor: pointer; font-weight: 600; color: #374151; }
  .draw-calls ul { margin: 6px 0 0; padding-left: 18px; }
  .wf-tag { font-weight: 700; padding: 1px 5px; border-radius: 3px; font-size: 11px; }
  .wf-flash { background: #fee2e2; color: #991b1b; }
  .wf-gc16 { background: #dbeafe; color: #1e40af; }
  .wf-du { background: #dcfce7; color: #166534; }
  .wf-a2 { background: #fef3c7; color: #92400e; }

  #lightbox {
    position: fixed;
    inset: 0;
    background: rgba(0, 0, 0, 0.85);
    display: none;
    align-items: center;
    justify-content: center;
    padding: 24px;
    z-index: 100;
  }
  #lightbox.open { display: flex; }
  #lightbox img {
    max-width: 96vw;
    max-height: 94vh;
    background: #fff;
    border: 2px solid #9ca3af;
    cursor: zoom-out;
  }
</style>
</head>
<body data-view="raw">
<header>
  <div>
    <h1>Momoji Headless 劇本驗收畫廊</h1>
  </div>
  <div class="summary-pills">
"#,
    );

    let _ = writeln!(
        html,
        "    <span class=\"pill {}\">劇本通過: {}/{}</span>",
        if passed_scenarios == total_scenarios {
            "pass"
        } else {
            "fail"
        },
        passed_scenarios,
        total_scenarios
    );
    let _ = writeln!(
        html,
        "    <span class=\"pill\">總擷取幀數: {}</span>",
        total_frames
    );
    let _ = writeln!(
        html,
        "    <span class=\"pill\">資產模式: {}</span>",
        escape_html(asset_mode_label)
    );
    html.push_str("  </div>\n  <div class=\"controls\">\n");
    html.push_str("    <button class=\"mode-btn active\" data-mode=\"raw\">原始畫面</button>\n");
    if dirty_overlay_enabled {
        html.push_str(
            "    <button class=\"mode-btn\" data-mode=\"dirty\">Dirty-Rect 疊圖</button>\n",
        );
        html.push_str("    <button class=\"mode-btn\" data-mode=\"both\">並排對照</button>\n");
    }
    html.push_str("  </div>\n</header>\n\n<div class=\"layout\">\n<nav class=\"sidebar\">\n  <h2>劇本導覽</h2>\n  <ul class=\"nav-list\">\n");

    for res in results {
        let ok = res.error.is_none();
        let _ = writeln!(
            html,
            "    <li><a href=\"#sc-{id}\"><span>{id} ({count})</span><span class=\"status-dot {cls}\">{lbl}</span></a></li>",
            id = escape_html(&res.id),
            count = res.frames.len(),
            cls = if ok { "pass" } else { "fail" },
            lbl = if ok { "PASS" } else { "FAIL" }
        );
    }

    html.push_str(
        r#"  </ul>
  <div class="legend">
    <strong>Dirty-Rect / Waveform 圖例</strong>
    <div class="legend-item"><span class="swatch sw-flash"></span><span>紅色：閃黑全刷 (Full GC16)</span></div>
    <div class="legend-item"><span class="swatch sw-gc16"></span><span>藍色：局部高品質 (Partial GC16)</span></div>
    <div class="legend-item"><span class="swatch sw-du"></span><span>綠色：局部快速游標 (Partial DU)</span></div>
    <div class="legend-item"><span class="swatch sw-a2"></span><span>琥珀：其他波形 (A2 / Auto)</span></div>
  </div>
</nav>

<main>
"#,
    );

    for res in results {
        let ok = res.error.is_none();
        let _ = writeln!(
            html,
            "<section class=\"scenario\" id=\"sc-{}\">",
            escape_html(&res.id)
        );
        let _ = writeln!(html, "  <div class=\"scenario-head\">");
        let _ = writeln!(
            html,
            "    <div><h2>{}</h2><p class=\"scenario-desc\">{}</p></div>",
            escape_html(&res.id),
            escape_html(res.description)
        );
        let _ = writeln!(
            html,
            "    <span class=\"status-dot {}\">{} ({} frames)</span>",
            if ok { "pass" } else { "fail" },
            if ok { "PASS" } else { "FAIL" },
            res.frames.len()
        );
        html.push_str("  </div>\n");

        if let Some(err) = &res.error {
            let _ = writeln!(
                html,
                "  <div class=\"error-banner\">{}</div>",
                escape_html(err)
            );
        }

        html.push_str("  <div class=\"frames-grid\">\n");
        for frame in &res.frames {
            render_frame_card(&mut html, frame, dirty_overlay_enabled);
        }
        html.push_str("  </div>\n</section>\n");
    }

    html.push_str(
        r#"</main>
</div>

<div id="lightbox" onclick="this.classList.remove('open')">
  <img id="lightbox-img" alt="Zoomed screenshot">
</div>

<script>
  const buttons = document.querySelectorAll('.mode-btn');
  const wraps = document.querySelectorAll('.img-wrap');
  buttons.forEach(btn => {
    btn.addEventListener('click', () => {
      buttons.forEach(b => b.classList.remove('active'));
      btn.classList.add('active');
      const mode = btn.dataset.mode;
      document.body.dataset.view = mode;
      wraps.forEach(w => {
        w.classList.toggle('side-by-side', mode === 'both');
      });
    });
  });

  document.querySelectorAll('.img-slot img').forEach(img => {
    img.addEventListener('click', () => {
      document.getElementById('lightbox-img').src = img.src;
      document.getElementById('lightbox').classList.add('open');
    });
  });
</script>
</body>
</html>
"#,
    );

    let index_path = out_dir.join("index.html");
    fs::write(&index_path, html)
        .map_err(|e| format!("failed to write {}: {}", index_path.display(), e))
}

fn render_frame_card(html: &mut String, frame: &FrameRecord, dirty_overlay_enabled: bool) {
    let _ = writeln!(html, "    <article class=\"frame-card\">");
    let _ = writeln!(
        html,
        "      <div class=\"frame-title\">{}</div>",
        escape_html(&frame.title)
    );
    if !frame.note.is_empty() {
        let _ = writeln!(
            html,
            "      <div class=\"frame-note\">{}</div>",
            escape_html(&frame.note)
        );
    }

    html.push_str("      <div class=\"badges\">\n");
    let _ = writeln!(
        html,
        "        <span class=\"badge\">{}x{} ({})</span>",
        frame.image_w,
        frame.image_h,
        escape_html(&frame.orientation_label)
    );
    let _ = writeln!(
        html,
        "        <span class=\"badge\">{} / {} / {}px (w{:+})</span>",
        escape_html(&frame.direction_label),
        escape_html(&frame.font_label),
        frame.font_size_px,
        frame.font_weight
    );
    let _ = writeln!(
        html,
        "        <span class=\"badge\">IME: {}</span>",
        escape_html(&frame.ime_phase_label)
    );
    let _ = writeln!(
        html,
        "        <span class=\"badge\">{}字 / {} ({})</span>",
        frame.char_count,
        escape_html(&frame.genko_label),
        escape_html(&frame.draft_id)
    );
    if frame.doc_dirty {
        html.push_str("        <span class=\"badge\">doc_dirty</span>\n");
    }
    if frame.menu_open {
        html.push_str("        <span class=\"badge\">menu_open</span>\n");
    }
    if frame.has_phantom_gap {
        html.push_str("        <span class=\"badge\">phantom_gap</span>\n");
    }
    if frame.draft_focus_mode {
        html.push_str("        <span class=\"badge\">focus_mode</span>\n");
    }
    html.push_str("      </div>\n");

    if let Some(raw_rel) = &frame.raw_rel_path {
        html.push_str("      <div class=\"img-wrap\">\n");
        let _ = writeln!(
            html,
            "        <figure class=\"img-slot slot-raw\" style=\"margin:0\"><figcaption>原始畫面</figcaption><img src=\"{}\" alt=\"{}\"></figure>",
            escape_html(raw_rel),
            escape_html(&frame.title)
        );
        if dirty_overlay_enabled {
            if let Some(dirty_rel) = &frame.dirty_rel_path {
                let _ = writeln!(
                    html,
                    "        <figure class=\"img-slot slot-dirty\" style=\"margin:0\"><figcaption>Dirty-Rect 疊圖</figcaption><img src=\"{}\" alt=\"{} dirty\"></figure>",
                    escape_html(dirty_rel),
                    escape_html(&frame.title)
                );
            }
        }
        html.push_str("      </div>\n");
    }

    let _ = writeln!(
        html,
        "      <details class=\"draw-calls\"><summary>DrawCalls: {} (wait_for_complete: {})</summary>",
        frame.draw_calls.len(),
        frame.wait_calls_delta
    );
    if frame.draw_calls.is_empty() {
        html.push_str("        <div>（無新的 framebuffer 繪製呼叫）</div>\n");
    } else {
        html.push_str("        <ul>\n");
        for (i, dc) in frame.draw_calls.iter().enumerate() {
            let (lbl, cls) = waveform_tag(dc.waveform, dc.is_flashing);
            let _ = writeln!(
                html,
                "          <li>#{} <span class=\"wf-tag {}\">{}</span> native=({}, {}) {}x{}</li>",
                i + 1,
                cls,
                lbl,
                dc.x,
                dc.y,
                dc.w,
                dc.h
            );
        }
        html.push_str("        </ul>\n");
    }
    html.push_str("      </details>\n");
    html.push_str("    </article>\n");
}
