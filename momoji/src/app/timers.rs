use super::{FlushOptions, RefreshMode, WriterApp, AUTOSAVE_INTERVAL};
use crate::bluetooth::BtEvent;
use crate::ui::MenuTab;
use crate::writer::compute_page_numbers;
use crate::writer::save_worker::SaveJob;
use std::time::Duration;

impl WriterApp {
    pub fn tick_timers(&mut self) -> RefreshMode {
        let now = self.now();
        // Apply any completed background save first (non-blocking poll).
        let mut refresh = RefreshMode::None;
        let done = match &mut self.save_worker {
            Some(worker) => worker.try_recv_done(),
            None => None,
        };
        if let Some(done) = done {
            refresh = refresh.merge(self.apply_async_save_done(done));
        }
        refresh = refresh.merge(self.poll_bt_events());

        // 2. Phantom deletion deferred reflow
        if let Some(deadline) = self.phantom_deadline {
            if now >= deadline {
                self.clear_phantom_gap();
                refresh = refresh.merge(RefreshMode::QualityGc16);
            }
        }

        // 3. Expire transient status notice
        if let Some((_, expires)) = &self.status_notice {
            if now >= *expires {
                self.status_notice = None;
                if !self.menu_open {
                    refresh = refresh.merge(RefreshMode::QualityGc16);
                }
            }
        }

        // 4. Retry pending display update after bounded backoff
        if let Some(retry_at) = self.display_retry_at {
            if now >= retry_at {
                self.display_retry_at = None;
                refresh = refresh.merge(self.pending_retry_mode);
            }
        }

        // Refine estimated paragraph units in small idle batches. Intermediate
        // batches never repaint; only the final converged page-number change
        // requests one non-flashing GC16 update.
        if self.layout_cache.has_unmeasured() && self.phantom_deadline.is_none() {
            self.layout_cache.sync_with_buffer(&self.doc_buffer);
            if self.layout_cache.has_unmeasured() {
                let old_pages = compute_page_numbers(
                    self.viewport.last_displayed_start_unit,
                    self.viewport.last_units_per_page,
                    self.viewport.last_total_units,
                );
                self.layout_cache.refine_batch_buf(
                    &self.doc_buffer,
                    &mut self.fonts,
                    256,
                    Duration::from_millis(3),
                );
                if !self.layout_cache.has_unmeasured() {
                    self.viewport.last_cursor_start_unit = self.layout_cache.cursor_start_unit_buf(
                        &self.doc_buffer,
                        self.doc_buffer.cursor(),
                        self.viewport.last_units_per_page,
                        &mut self.fonts,
                    );
                    self.viewport
                        .refresh_after_layout_refinement(&self.layout_cache);
                    let new_pages = compute_page_numbers(
                        self.viewport.last_displayed_start_unit,
                        self.viewport.last_units_per_page,
                        self.viewport.last_total_units,
                    );
                    if new_pages != old_pages
                        && !self.menu_open
                        && !self.has_active_pairing_prompt()
                        && !self.has_pending_recovery()
                    {
                        refresh = refresh.merge(RefreshMode::QualityGc16);
                    }
                }
            }
        }

        // All persistent state shares a quiet period measured from its first dirty change.
        self.sync_learning_dirty();
        let retry_ready = self
            .flush_retry_after
            .is_none_or(|retry_after| now >= retry_after);
        if retry_ready
            && self
                .dirty_since
                .is_some_and(|dirty_since| now.duration_since(dirty_since) >= AUTOSAVE_INTERVAL)
        {
            if self.async_autosave
                && self.doc_dirty
                && !self.save_worker_is_busy()
                && !self.is_saved_state()
            {
                // Hand an O(1) snapshot to the background worker and return
                // immediately; the main thread never blocks on disk I/O here.
                let snapshot = self.doc_buffer.snapshot();
                let metrics = self.doc_buffer.text_metrics();
                let title_preview = snapshot.first_title_preview(&self.current_draft_id);
                let request =
                    self.drafts
                        .prepare_streaming_write(&self.current_draft_id, snapshot, true);
                let job = SaveJob {
                    draft_id: self.current_draft_id.clone(),
                    doc_generation: self.doc_buffer.doc_generation(),
                    content_state_id: self.doc_buffer.content_state_id(),
                    metrics,
                    title_preview,
                    request,
                };
                self.doc_buffer.mark_save_point();
                if let Some(worker) = &mut self.save_worker {
                    worker.submit(job);
                }
            } else if !self.save_worker_is_busy() {
                let had_error = self.save_error_notice.is_some();
                if !self.flush_all_dirty(FlushOptions {
                    commit_ime: false,
                    show_notice: false,
                    respect_backoff: true,
                }) {
                    if !self.menu_open {
                        refresh = refresh.merge(RefreshMode::QualityGc16);
                    }
                } else if had_error && !self.menu_open {
                    self.save_error_notice = None;
                    refresh = refresh.merge(RefreshMode::QualityGc16);
                }
            }
        }

        refresh
    }

    fn poll_bt_events(&mut self) -> RefreshMode {
        let mut refresh = RefreshMode::None;
        let bt_events = self.bt.poll_events();
        for ev in bt_events {
            match ev {
                BtEvent::StatusUpdated(_) => {
                    if self.menu_open && self.active_tab == MenuTab::Bluetooth {
                        refresh = refresh.merge(RefreshMode::QualityGc16);
                    }
                }
                BtEvent::PairingPromptChanged(prompt) => {
                    if prompt.is_some() {
                        refresh = refresh.merge(RefreshMode::QualityGc16);
                    } else {
                        self.last_rendered_pairing_prompt_id = None;
                        refresh = refresh.merge(RefreshMode::ForceFull);
                    }
                }
                BtEvent::DeviceConnected { mac, name, paired } => {
                    if paired {
                        self.update_config(|config| {
                            config.bt_last_mac = Some(mac);
                            config.bt_last_name = Some(name);
                        });
                    } else {
                        eprintln!(
                            "[app] Skipping bt_last_mac persistence for unbonded device {} ({})",
                            name, mac
                        );
                    }
                    refresh = refresh.merge(RefreshMode::QualityGc16);
                }
                BtEvent::BondInvalid { mac, reason } => {
                    eprintln!("[app] Bond invalid for {}: {}", mac, reason);
                    self.set_notice("ペア情報が無効です。解除して再ペアリングしてください");
                    refresh = refresh.merge(RefreshMode::QualityGc16);
                }
                BtEvent::Notice(msg) => {
                    self.set_notice(msg);
                    refresh = refresh.merge(RefreshMode::QualityGc16);
                }
            }
        }
        refresh
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{stop_test_app, test_app};
    use crate::display::EinkDisplay;

    #[test]
    fn intermediate_layout_refinement_never_requests_a_repaint() {
        let (mut app, root) = test_app("layout_refinement_refresh_gate");
        let text = (0..520)
            .map(|idx| format!("{idx}:あいうえお\n"))
            .collect::<String>();
        app.doc_buffer.set_text(text, None, true);
        let display = EinkDisplay::open().unwrap();
        app.render_and_flush(&display, RefreshMode::ForceFull);
        assert!(app.layout_cache.has_unmeasured());

        let first = app.tick_timers();
        assert_eq!(first, RefreshMode::None);
        assert!(app.layout_cache.has_unmeasured());
        while app.layout_cache.has_unmeasured() {
            let mode = app.tick_timers();
            if app.layout_cache.has_unmeasured() {
                assert_eq!(mode, RefreshMode::None);
            } else {
                assert!(matches!(mode, RefreshMode::None | RefreshMode::QualityGc16));
            }
        }
        stop_test_app(app, root);
    }

    #[test]
    fn refinement_synchronizes_a_shorter_buffer_before_slicing() {
        let (mut app, root) = test_app("layout_refinement_buffer_sync");
        let text = (0..520)
            .map(|idx| format!("{idx}:abcdefあいうえお\n"))
            .collect::<String>();
        app.doc_buffer.set_text(text, None, true);
        app.layout_cache
            .set_layout_key(crate::writer::LayoutKey::vertical(3));
        app.layout_cache.sync_with_buffer(&app.doc_buffer);
        assert!(app.layout_cache.has_unmeasured());

        app.doc_buffer.set_text("短い", None, false);
        let _ = app.tick_timers();
        assert_eq!(app.layout_cache.total_paras(), 1);
        stop_test_app(app, root);
    }

    #[test]
    fn converged_refinement_updates_cursor_page_when_total_pages_are_unchanged() {
        let (mut app, root) = test_app("layout_refinement_cursor_page");
        let mut paragraph_starts = Vec::new();
        let mut text = String::new();
        for idx in 0..201 {
            paragraph_starts.push(text.len());
            if idx < 50 {
                text.push_str("abcdef\n");
            } else if (150..200).contains(&idx) {
                text.push_str("か\u{3099}か\u{3099}か\u{3099}\n");
            } else {
                text.push_str("あ\n");
            }
        }
        app.doc_buffer.set_text(text, None, true);
        app.doc_buffer.move_cursor(paragraph_starts[100], false);
        app.layout_cache
            .set_layout_key(crate::writer::LayoutKey::vertical(3));
        app.layout_cache.sync_with_buffer(&app.doc_buffer);
        app.viewport.last_units_per_page = 2;
        app.viewport.last_cursor_start_unit = app.layout_cache.cursor_start_unit_buf(
            &app.doc_buffer,
            app.doc_buffer.cursor(),
            app.viewport.last_units_per_page,
            &mut app.fonts,
        );
        app.viewport.last_displayed_start_unit = app.viewport.last_cursor_start_unit;
        app.viewport.last_total_units = app.layout_cache.total_units();
        let old_total_units = app.viewport.last_total_units;
        let old_pages = compute_page_numbers(
            app.viewport.last_displayed_start_unit,
            app.viewport.last_units_per_page,
            app.viewport.last_total_units,
        );

        let mut final_refresh = None;
        for _ in 0..8 {
            let mode = app.tick_timers();
            if !app.layout_cache.has_unmeasured() {
                final_refresh = Some(mode);
                break;
            }
        }
        assert!(!app.layout_cache.has_unmeasured());
        assert_eq!(app.layout_cache.total_units(), old_total_units);
        let new_pages = compute_page_numbers(
            app.viewport.last_displayed_start_unit,
            app.viewport.last_units_per_page,
            app.viewport.last_total_units,
        );
        assert_eq!(new_pages.1, old_pages.1);
        assert_ne!(new_pages.0, old_pages.0);
        assert_eq!(final_refresh, Some(RefreshMode::QualityGc16));
        stop_test_app(app, root);
    }
}
