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

        // 2. Phantom deletion deferred reflow (active pane only)
        if let Some(deadline) = self.active_pane().phantom_deadline {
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
        // requests one non-flashing GC16 update. In split mode both visible
        // panes refine (the inactive pane's cursor is its saved position).
        let panes_to_refine: Vec<super::PaneId> = if self.split_enabled {
            vec![super::PaneId::Primary, super::PaneId::Secondary]
        } else {
            vec![self.active_pane]
        };
        for pane_id in panes_to_refine {
            let pane_idx = pane_id.index();
            let doc_id = self.panes[pane_idx].document_id;
            let Some(doc_idx) = self.document_index(doc_id) else {
                continue;
            };
            if !self.panes[pane_idx].layout_cache.has_unmeasured()
                || self.panes[pane_idx].phantom_deadline.is_some()
            {
                continue;
            }
            self.panes[pane_idx]
                .layout_cache
                .sync_with_buffer(&self.documents[doc_idx].buffer);
            if !self.panes[pane_idx].layout_cache.has_unmeasured() {
                continue;
            }
            let old_pages = compute_page_numbers(
                self.panes[pane_idx].viewport.last_displayed_start_unit,
                self.panes[pane_idx].viewport.last_units_per_page,
                self.panes[pane_idx].viewport.last_total_units,
            );
            self.panes[pane_idx].layout_cache.refine_batch_buf(
                &self.documents[doc_idx].buffer,
                &mut self.fonts,
                256,
                Duration::from_millis(3),
            );
            if self.panes[pane_idx].layout_cache.has_unmeasured() {
                continue;
            }
            // Same-document inactive pane: cursor_start must use the pane's
            // saved cursor, not the shared buffer's (active pane) cursor.
            if pane_id == self.active_pane {
                self.sync_active_pane_from_buffer();
            } else {
                self.sync_pane_with_document(pane_id);
            }
            let pane_cursor = self.panes[pane_idx].cursor;
            let units_per_page = self.panes[pane_idx].viewport.last_units_per_page;
            let cursor_start = self.panes[pane_idx].layout_cache.cursor_start_unit_buf(
                &self.documents[doc_idx].buffer,
                pane_cursor,
                units_per_page,
                &mut self.fonts,
            );
            self.panes[pane_idx].viewport.last_cursor_start_unit = cursor_start;
            // refresh_after_layout_refinement borrows viewport mutably and
            // the cache immutably; swap the cache out to satisfy the borrows.
            let cache = std::mem::take(&mut self.panes[pane_idx].layout_cache);
            self.panes[pane_idx]
                .viewport
                .refresh_after_layout_refinement(&cache);
            self.panes[pane_idx].layout_cache = cache;
            let new_pages = compute_page_numbers(
                self.panes[pane_idx].viewport.last_displayed_start_unit,
                self.panes[pane_idx].viewport.last_units_per_page,
                self.panes[pane_idx].viewport.last_total_units,
            );
            if new_pages != old_pages
                && !self.menu_open
                && !self.has_active_pairing_prompt()
                && !self.has_pending_recovery()
            {
                self.panes[pane_idx].layout_refinement_dirty = true;
                refresh = refresh.merge(RefreshMode::QualityGc16);
            }
        }

        // All persistent state shares a quiet period measured from its first dirty change.
        self.sync_learning_dirty();
        let retry_ready = self
            .flush_retry_after
            .is_none_or(|retry_after| now >= retry_after);
        if retry_ready
            && self
                .effective_dirty_since()
                .is_some_and(|dirty_since| now.duration_since(dirty_since) >= AUTOSAVE_INTERVAL)
            && !self.save_worker_is_busy()
        {
            // Documents undone back to their saved content need no disk
            // write at all: clear them in place first so they never force
            // a genuinely edited document onto the synchronous path
            // (review P1-6).
            for doc in &mut self.documents {
                if doc.dirty && !doc.read_only && doc.is_saved_state() {
                    doc.dirty = false;
                    doc.dirty_since = None;
                }
            }
            let background_doc = if self.async_autosave {
                self.next_background_save_document()
            } else {
                None
            };
            if let Some(document_id) = background_doc {
                // Hand an O(1) snapshot to the background worker (single
                // in-flight job; the next tick rotates to the next dirty
                // document) and return immediately.
                let doc_idx = self
                    .document_index(document_id)
                    .expect("background document must be open");
                let draft_id = self.documents[doc_idx].draft_id.clone();
                let snapshot = self.documents[doc_idx].buffer.snapshot();
                let metrics = self.documents[doc_idx].buffer.text_metrics();
                let doc_generation = self.documents[doc_idx].buffer.doc_generation();
                let content_state_id = self.documents[doc_idx].buffer.content_state_id();
                let title_preview = snapshot.first_title_preview(&draft_id);
                let request = self
                    .drafts
                    .prepare_streaming_write(&draft_id, snapshot, true);
                let job = SaveJob {
                    draft_id,
                    doc_generation,
                    content_state_id,
                    metrics,
                    title_preview,
                    request,
                };
                self.documents[doc_idx].buffer.mark_save_point();
                self.last_background_save_doc = Some(document_id);
                if let Some(worker) = &mut self.save_worker {
                    worker.submit(job);
                }
            } else {
                let had_error = self.save_error_notice().is_some();
                if !self.flush_all_dirty(FlushOptions {
                    commit_ime: false,
                    show_notice: false,
                    respect_backoff: true,
                }) {
                    if !self.menu_open {
                        refresh = refresh.merge(RefreshMode::QualityGc16);
                    }
                } else if had_error && !self.menu_open {
                    self.active_document_mut().save_error_notice = None;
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
        app.doc_buffer_mut().set_text(text, None, true);
        let display = EinkDisplay::open().unwrap();
        app.render_and_flush(&display, RefreshMode::ForceFull);
        assert!(app.layout_cache_mut().has_unmeasured());

        let first = app.tick_timers();
        assert_eq!(first, RefreshMode::None);
        assert!(app.layout_cache_mut().has_unmeasured());
        while app.layout_cache_mut().has_unmeasured() {
            let mode = app.tick_timers();
            if app.layout_cache_mut().has_unmeasured() {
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
        app.doc_buffer_mut().set_text(text, None, true);
        app.layout_cache_mut()
            .set_layout_key(crate::writer::LayoutKey::vertical(3));
        let pane_idx = app.active_pane.index();
        let doc_idx = app.document_index(app.active_document_id()).unwrap();
        app.panes[pane_idx]
            .layout_cache
            .sync_with_buffer(&app.documents[doc_idx].buffer);
        assert!(app.layout_cache_mut().has_unmeasured());

        app.doc_buffer_mut().set_text("短い", None, false);
        let _ = app.tick_timers();
        assert_eq!(app.layout_cache_mut().total_paras(), 1);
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
        app.doc_buffer_mut().set_text(text, None, true);
        app.doc_buffer_mut()
            .move_cursor(paragraph_starts[100], false);
        app.layout_cache_mut()
            .set_layout_key(crate::writer::LayoutKey::vertical(3));
        let pane_idx = app.active_pane.index();
        let doc_idx = app.document_index(app.active_document_id()).unwrap();
        app.panes[pane_idx]
            .layout_cache
            .sync_with_buffer(&app.documents[doc_idx].buffer);
        app.viewport_mut().last_units_per_page = 2;
        let cursor = app.doc_buffer().cursor();
        let units_per_page = app.viewport().last_units_per_page;
        let cursor_start = app.panes[pane_idx].layout_cache.cursor_start_unit_buf(
            &app.documents[doc_idx].buffer,
            cursor,
            units_per_page,
            &mut app.fonts,
        );
        app.viewport_mut().last_cursor_start_unit = cursor_start;
        app.viewport_mut().last_displayed_start_unit = app.viewport_mut().last_cursor_start_unit;
        app.viewport_mut().last_total_units = app.layout_cache_mut().total_units();
        let old_total_units = app.viewport_mut().last_total_units;
        let old_pages = compute_page_numbers(
            app.viewport_mut().last_displayed_start_unit,
            app.viewport_mut().last_units_per_page,
            app.viewport_mut().last_total_units,
        );

        let mut final_refresh = None;
        for _ in 0..8 {
            let mode = app.tick_timers();
            if !app.layout_cache_mut().has_unmeasured() {
                final_refresh = Some(mode);
                break;
            }
        }
        assert!(!app.layout_cache_mut().has_unmeasured());
        assert_eq!(app.layout_cache_mut().total_units(), old_total_units);
        let new_pages = compute_page_numbers(
            app.viewport_mut().last_displayed_start_unit,
            app.viewport_mut().last_units_per_page,
            app.viewport_mut().last_total_units,
        );
        assert_eq!(new_pages.1, old_pages.1);
        assert_ne!(new_pages.0, old_pages.0);
        assert_eq!(final_refresh, Some(RefreshMode::QualityGc16));
        stop_test_app(app, root);
    }
}
