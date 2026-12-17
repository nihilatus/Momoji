use super::{FlushOptions, RefreshMode, WriterApp, AUTOSAVE_INTERVAL};
use crate::bluetooth::BtEvent;
use crate::ime::LearningSaveSnapshot;
use crate::ui::MenuTab;
use crate::writer::compute_page_numbers;
use crate::writer::save_worker::{
    ConfigSavePart, DraftSavePart, DraftWriteMode, LearningSavePart, SaveJob,
};
use crate::writer::wal::{wal_slab_capacity_for_base, WAL_COMPACT_MAX_FRAMES, WAL_MIN_FILE_BYTES};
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
        if let Some(retry_at) = self.display.display_retry_at {
            if now >= retry_at {
                self.display.display_retry_at = None;
                refresh = refresh.merge(self.display.pending_retry_mode);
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
                    doc.last_edit_at = None;
                }
            }
            if self.async_autosave {
                // Background mode never falls back to the synchronous
                // main-thread flush: any due part (draft / config /
                // learning) is handed to the worker in a single job,
                // together with any other currently-dirty auxiliary
                // state, and the tick returns immediately.
                let background_doc = self.next_background_save_document();
                let config_due = self.config_dirty
                    && self
                        .config_dirty_since
                        .is_some_and(|since| now.duration_since(since) >= AUTOSAVE_INTERVAL);
                let learning_due = self.ime.kkc_engine.user_store.is_learning_dirty()
                    && self
                        .learning_dirty_since_adjusted()
                        .is_some_and(|since| now.duration_since(since) >= AUTOSAVE_INTERVAL);
                if background_doc.is_some() || config_due || learning_due {
                    let draft_part = if let Some(document_id) = background_doc {
                        let doc_idx = self
                            .document_index(document_id)
                            .expect("background document must be open");
                        let doc = &self.documents[doc_idx];
                        let draft_id = doc.draft_id.clone();
                        let snapshot = doc.buffer.snapshot();
                        let metrics = doc.buffer.text_metrics();
                        let doc_generation = doc.buffer.doc_generation();
                        let content_state_id = doc.buffer.content_state_id();
                        let title_preview = snapshot.first_title_preview(&draft_id);
                        let request =
                            self.drafts
                                .prepare_streaming_write(&draft_id, snapshot.clone(), true);
                        // WAL route while the slab still has frame slots;
                        // at the frame ceiling the background compaction
                        // below still keeps (and epoch-flips) the slab.
                        let wal_route = doc.base_disk_fingerprint.filter(|_| {
                            doc.buffer.byte_len() > WAL_MIN_FILE_BYTES
                                && doc.last_persisted_snapshot.is_some()
                                && doc.wal_lsn < WAL_COMPACT_MAX_FRAMES
                        });
                        let mode = if let Some((base_byte_len, base_doc_hash)) = wal_route {
                            let slab_capacity = if doc.wal_slab_capacity > 0 {
                                doc.wal_slab_capacity
                            } else {
                                wal_slab_capacity_for_base(base_byte_len)
                            };
                            DraftWriteMode::WalOrCompact {
                                prev_snapshot: doc
                                    .last_persisted_snapshot
                                    .clone()
                                    .expect("checked by wal_route filter"),
                                base_byte_len,
                                base_doc_hash,
                                next_lsn: doc.wal_lsn + 1,
                                wal_epoch: doc.wal_epoch,
                                write_offset: doc.wal_write_offset,
                                slab_capacity,
                                pending_swaps: doc.buffer.pending_swaps_snapshot(),
                                keep_slab_on_compact: true,
                                fallback_request: request,
                            }
                        } else {
                            DraftWriteMode::FullCompact {
                                request,
                                keep_slab_on_compact: doc.wal_epoch >= 1,
                                wal_epoch: doc.wal_epoch,
                                slab_capacity: doc.wal_slab_capacity,
                            }
                        };
                        Some(DraftSavePart {
                            draft_id,
                            doc_generation,
                            content_state_id,
                            metrics,
                            title_preview,
                            snapshot,
                            mode,
                        })
                    } else {
                        None
                    };
                    let learning_snapshot =
                        self.ime.kkc_engine.user_store.snapshot_learning_for_save();
                    let learning_part = match learning_snapshot {
                        LearningSaveSnapshot::Ready {
                            path,
                            revision,
                            bytes,
                        } => Some(LearningSavePart {
                            path,
                            revision,
                            bytes,
                        }),
                        LearningSaveSnapshot::NoBackingFile => {
                            self.ime
                                .kkc_engine
                                .user_store
                                .clear_learning_dirty_without_file();
                            self.sync_learning_dirty();
                            None
                        }
                        LearningSaveSnapshot::Clean => None,
                    };
                    let config_part = if self.config_dirty {
                        Some(ConfigSavePart {
                            path: self.config_path.clone(),
                            saved_config: self.config.clone(),
                            bytes: self.config.to_conf_string().into_bytes(),
                        })
                    } else {
                        None
                    };
                    if draft_part.is_some() || learning_part.is_some() || config_part.is_some() {
                        let job = SaveJob {
                            draft: draft_part,
                            learning: learning_part,
                            config: config_part,
                        };
                        if let Some(worker) = &mut self.save_worker {
                            worker.submit(job);
                            if let Some(document_id) = background_doc {
                                if let Some(doc_idx) = self.document_index(document_id) {
                                    self.documents[doc_idx].buffer.mark_save_point();
                                }
                                self.last_background_save_doc = Some(document_id);
                            }
                        }
                    }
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
                        self.reset_pairing_modal_state();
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
    use std::fs;
    use std::time::{Duration, Instant};

    fn wal_ready_app(tag: &str) -> (WriterApp, momoji_test_support::TestSandbox, String) {
        let (mut app, root) = test_app(tag);
        app.enable_async_autosave();
        let big = "あ".repeat(90_000);
        app.doc_buffer_mut().set_text(big.clone(), None, true);
        app.mark_doc_dirty();
        assert!(app.flush_and_save_draft_result(false).manuscript_saved());
        assert!(!app.active_document().has_uncompacted_wal());
        assert_eq!(
            app.active_document()
                .base_disk_fingerprint
                .map(|(len, _)| len),
            Some(big.len() as u64)
        );
        (app, root, big)
    }

    fn big_dirty_app(tag: &str) -> (WriterApp, momoji_test_support::TestSandbox) {
        let (mut app, root) = test_app(tag);
        app.enable_async_autosave();
        // 270,000 bytes: > 256 KiB (large-file idle trigger applies)
        // and <= 1 MiB (60-second ceiling).
        let big = "あ".repeat(90_000);
        app.doc_buffer_mut().set_text(big, None, true);
        app.mark_doc_dirty();
        // Phase 2: a WAL-eligible doc would autosave at 30s via WAL.
        // Clear the WAL base so these tests keep exercising the
        // Phase 1 adaptive-ceiling path for non-WAL large files.
        app.active_document_mut().last_persisted_snapshot = None;
        app.active_document_mut().base_disk_fingerprint = None;
        (app, root)
    }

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
    fn async_tick_flushes_only_config_and_learning_via_worker() {
        let (mut app, root) = test_app("async_aux_only");
        app.enable_async_autosave();
        app.update_config(|config| config.font_size_px += 2);
        app.ime
            .kkc_engine
            .user_store
            .record_selection("かな", "仮名");
        assert!(app.config_dirty);
        assert!(app.ime.kkc_engine.user_store.is_learning_dirty());
        assert!(!app.doc_dirty());

        app.advance_virtual_time(Duration::from_secs(31));
        app.tick_timers();
        assert!(
            app.save_worker_is_busy(),
            "auxiliary-only flush must go through the background worker"
        );
        app.drain_in_flight_save();

        assert!(
            !app.config_dirty,
            "config dirty cleared by worker completion"
        );
        assert!(
            !app.ime.kkc_engine.user_store.is_learning_dirty(),
            "learning dirty cleared by worker completion"
        );
        assert!(!app.has_dirty_since());
        assert!(fs::read_to_string(&app.config_path)
            .unwrap()
            .contains(&format!("font_size_px={}", app.config.font_size_px)));
        assert!(
            fs::read_to_string(root.root().join("dict").join("learned_freq.tsv"))
                .unwrap()
                .contains("かな\t仮名")
        );
        stop_test_app(app, root);
    }

    #[test]
    fn big_document_idle_autosaves_ten_seconds_after_thirty_second_gate() {
        let (mut app, root) = big_dirty_app("async_big_idle");
        let draft_path = root.root().join("drafts").join(app.current_draft_id());
        assert!(app.doc_buffer().byte_len() > 256 * 1024);

        // Last edit at t=25s; at t=30s the 30s gate is met but the
        // 10s idle condition is not (only 5s idle), so nothing submits.
        app.advance_virtual_time(Duration::from_secs(25));
        app.doc_buffer_mut().insert("x");
        app.mark_doc_dirty();
        app.advance_virtual_time(Duration::from_secs(5));
        app.tick_timers();
        assert!(!app.save_worker_is_busy(), "5s idle must not trigger");
        assert_eq!(fs::read_to_string(&draft_path).unwrap(), "");

        // Stopping for 10s triggers immediately (well before the 60s ceiling).
        app.advance_virtual_time(Duration::from_secs(5));
        app.tick_timers();
        assert!(app.save_worker_is_busy(), "10s idle must trigger");
        app.drain_in_flight_save();
        assert!(!app.doc_dirty());
        assert!(fs::read_to_string(&draft_path).unwrap().ends_with('x'));
        stop_test_app(app, root);
    }

    #[test]
    fn big_document_continuous_typing_forces_save_at_sixty_second_ceiling() {
        let (mut app, root) = big_dirty_app("async_big_ceiling");
        let draft_path = root.root().join("drafts").join(app.current_draft_id());

        for step in 1..=12 {
            app.advance_virtual_time(Duration::from_secs(5));
            app.doc_buffer_mut().insert("x");
            app.mark_doc_dirty();
            app.tick_timers();
            if step < 12 {
                assert!(
                    !app.save_worker_is_busy(),
                    "typing every 5s must not submit before the ceiling (step {step})"
                );
                assert_eq!(fs::read_to_string(&draft_path).unwrap(), "");
            }
        }
        assert!(
            app.save_worker_is_busy(),
            "60s ceiling must force a save despite continuous typing"
        );
        app.drain_in_flight_save();
        assert!(!app.doc_dirty());
        assert_eq!(
            fs::read_to_string(&draft_path).unwrap(),
            app.doc_buffer().text().as_ref()
        );
        stop_test_app(app, root);
    }

    #[test]
    fn draft_tab_defers_index_refresh_while_save_in_flight() {
        use crate::hardware::KoboHardware;
        use crate::ui::MenuTouchAction;

        let (mut app, root) = test_app("async_draft_tab_pending");
        app.enable_async_autosave();
        let draft_path = root.root().join("drafts").join(app.current_draft_id());
        app.doc_buffer_mut().insert("version1");
        app.mark_doc_dirty();
        app.active_document_mut().dirty_since = Some(Instant::now() - AUTOSAVE_INTERVAL);
        app.tick_timers();
        assert!(app.save_worker_is_busy());

        // A draft appearing on disk after the cached index was built.
        fs::write(
            root.root().join("drafts").join("other.txt"),
            "外部標題\n本文",
        )
        .unwrap();
        assert!(!app
            .drafts
            .summaries()
            .iter()
            .any(|summary| summary.id == "other.txt"));

        app.menu_open = true;
        let mut hw = KoboHardware::detect();
        let refresh = app.apply_menu_action(MenuTouchAction::SelectTab(MenuTab::Draft), &mut hw);
        assert_eq!(refresh, RefreshMode::QualityGc16);
        assert_eq!(app.active_tab, MenuTab::Draft);
        assert!(app.draft_index_refresh_pending);
        assert!(
            app.save_worker_is_busy(),
            "opening the Draft tab must not drain/block on the save"
        );
        assert!(!app
            .drafts
            .summaries()
            .iter()
            .any(|summary| summary.id == "other.txt"));

        app.drain_in_flight_save();
        assert!(!app.draft_index_refresh_pending);
        let other = app
            .drafts
            .summaries()
            .iter()
            .find(|summary| summary.id == "other.txt")
            .expect("deferred refresh must pick up the new draft");
        assert_eq!(other.title_preview, "外部標題");
        assert_eq!(fs::read_to_string(&draft_path).unwrap(), "version1");
        assert!(!app.doc_dirty());
        stop_test_app(app, root);
    }

    #[test]
    fn wal_background_appends_then_lifecycle_flush_compacts() {
        let (mut app, root, big) = wal_ready_app("wal_lifecycle");
        let draft_id = app.current_draft_id().to_string();
        let draft_path = root.root().join("drafts").join(&draft_id);
        let wal_path = root
            .root()
            .join("drafts")
            .join(".wal")
            .join(format!("{draft_id}.wal"));
        assert_eq!(fs::read_to_string(&draft_path).unwrap(), big);

        // First edit: 30s tick appends WAL frame 1; main file untouched.
        app.doc_buffer_mut().insert("x");
        app.mark_doc_dirty();
        app.advance_virtual_time(Duration::from_secs(30));
        app.tick_timers();
        assert!(app.save_worker_is_busy());
        app.drain_in_flight_save();
        assert!(!app.doc_dirty());
        assert!(app.active_document().has_uncompacted_wal());
        assert_eq!(app.active_document().wal_lsn, 1);
        assert!(wal_path.is_file());
        assert_eq!(
            fs::read_to_string(&draft_path).unwrap(),
            big,
            "main file must not be rewritten while WAL is active"
        );

        // Second edit: WAL accumulates frame 2.
        app.doc_buffer_mut().insert("y");
        app.mark_doc_dirty();
        app.advance_virtual_time(Duration::from_secs(30));
        app.tick_timers();
        app.drain_in_flight_save();
        assert_eq!(app.active_document().wal_lsn, 2);
        assert!(!app.doc_dirty());
        assert_eq!(fs::read_to_string(&draft_path).unwrap(), big);

        // Lifecycle boundary (Ctrl+S / suspend / exit path): compaction.
        let result = app.flush_and_save_draft_result(false);
        assert!(result.manuscript_saved());
        assert!(!app.active_document().has_uncompacted_wal());
        assert_eq!(app.active_document().wal_lsn, 0);
        assert!(!wal_path.exists());
        assert_eq!(
            fs::read_to_string(&draft_path).unwrap(),
            app.doc_buffer().text().as_ref()
        );
        stop_test_app(app, root);
    }

    #[test]
    fn wal_undo_back_to_base_clears_wal_without_rewriting_main_or_bak() {
        let (mut app, root, big) = wal_ready_app("wal_undo_base");
        let draft_id = app.current_draft_id().to_string();
        let draft_path = root.root().join("drafts").join(&draft_id);
        let bak_path = root.root().join("drafts").join(format!("{draft_id}.bak"));
        let wal_path = root
            .root()
            .join("drafts")
            .join(".wal")
            .join(format!("{draft_id}.wal"));
        let bak_before = fs::read(&bak_path).unwrap();

        app.doc_buffer_mut().insert("x");
        app.mark_doc_dirty();
        app.advance_virtual_time(Duration::from_secs(30));
        app.tick_timers();
        app.drain_in_flight_save();
        assert_eq!(app.active_document().wal_lsn, 1);
        assert!(wal_path.is_file());

        // Undo to the exact on-disk base content, then let the next
        // 30s tick run: ClearedToBase must drop the WAL with zero
        // main-file (and zero backup) writes.
        assert!(app.doc_buffer_mut().undo());
        app.mark_doc_dirty();
        app.advance_virtual_time(Duration::from_secs(30));
        app.tick_timers();
        app.drain_in_flight_save();
        assert!(!app.doc_dirty());
        assert!(!app.active_document().has_uncompacted_wal());
        assert_eq!(app.active_document().wal_lsn, 0);
        assert!(!wal_path.exists());
        assert_eq!(fs::read_to_string(&draft_path).unwrap(), big);
        assert_eq!(fs::read(&bak_path).unwrap(), bak_before);
        stop_test_app(app, root);
    }

    #[test]
    fn wal_emergency_append_preserves_edits_when_compaction_fails() {
        let (mut app, root, big) = wal_ready_app("wal_emergency");
        let draft_id = app.current_draft_id().to_string();
        let draft_path = root.root().join("drafts").join(&draft_id);
        let wal_path = root
            .root()
            .join("drafts")
            .join(".wal")
            .join(format!("{draft_id}.wal"));
        let blocker = root
            .root()
            .join("drafts")
            .join(format!("{draft_id}.tmp.save"));
        fs::create_dir(&blocker).unwrap();

        app.doc_buffer_mut().insert("z");
        app.mark_doc_dirty();
        let result = app.flush_and_save_draft_result(false);
        // Compaction failed: the suspend guard must still see failure…
        assert!(!result.manuscript_saved());
        assert!(app.doc_dirty());
        assert!(app.save_error_notice().is_some());
        // …while the emergency WAL frame preserves the latest edit.
        assert!(app.active_document().has_uncompacted_wal());
        assert_eq!(app.active_document().wal_lsn, 1);
        assert!(wal_path.is_file());
        assert_eq!(fs::read_to_string(&draft_path).unwrap(), big);

        fs::remove_dir(&blocker).unwrap();
        stop_test_app(app, root);
    }

    #[test]
    fn outline_move_section_on_large_doc_uses_compact_swap_blocks_wal_and_replays() {
        let (mut app, root) = test_app("wal_swap_e2e");
        app.enable_async_autosave();
        let chapter_a_body = "甲の本文です。\n".repeat(6000);
        let chapter_b_body = "乙の本文です。\n".repeat(6000);
        let big = format!("# 第一章\n{chapter_a_body}# 第二章\n{chapter_b_body}");
        assert!(big.len() > 256 * 1024, "big.len={}", big.len());
        app.doc_buffer_mut().set_text(big.clone(), None, true);
        app.mark_doc_dirty();
        assert!(app.flush_and_save_draft_result(false).manuscript_saved());

        let draft_id = app.current_draft_id().to_string();
        let draft_path = root.root().join("drafts").join(&draft_id);
        let wal_path = root
            .root()
            .join("drafts")
            .join(".wal")
            .join(format!("{draft_id}.wal"));
        let drafts_dir = root.root().join("drafts");

        // Move the whole second chapter above the first (paragraph
        // 6001 is "# 第二章": heading A + 6000 body paras precede it),
        // then make a one-character edit after the swap.
        assert_eq!(app.doc_buffer_mut().move_section(6001, -1), Some(0));
        app.doc_buffer_mut().insert("!");
        app.mark_doc_dirty();
        let expected_text = app.doc_buffer().to_string_full();
        let expected_hash = app.doc_buffer().paragraph_tree().doc_hash();

        app.advance_virtual_time(Duration::from_secs(30));
        app.tick_timers();
        assert!(app.save_worker_is_busy());
        app.drain_in_flight_save();
        assert!(!app.doc_dirty());
        assert!(app.active_document().has_uncompacted_wal());
        assert_eq!(app.active_document().wal_epoch, 1);
        assert_eq!(app.active_document().wal_lsn, 1);
        let wal_frame_bytes = app.active_document().wal_write_offset - 1024;
        assert!(
            wal_frame_bytes < 512,
            "swap WAL frame must stay tiny, got {wal_frame_bytes} bytes"
        );
        assert!(app.doc_buffer().pending_swaps_snapshot().is_empty());
        assert!(wal_path.is_file());
        assert_eq!(
            fs::read_to_string(&draft_path).unwrap(),
            big,
            "main file must not be compacted by the WAL append"
        );

        // Simulate power loss: drop the app without any lifecycle
        // flush, then reopen the repository — startup reconciliation
        // must replay SwapBlocks + the edit and compact the main file.
        app.bt.shutdown(Duration::from_secs(2));
        drop(app);
        let mut repo = crate::writer::DraftRepository::open(&drafts_dir);
        let events = repo.take_wal_reconcile_events();
        assert!(
            events.iter().any(|event| matches!(
                event,
                crate::writer::WalReconcileEvent::Recovered {
                    frames_replayed: 1,
                    ..
                }
            )),
            "events={events:?}"
        );
        let rec = repo.load_draft_tree(&draft_id).unwrap();
        assert_eq!(rec.tree.to_string_full(), expected_text);
        assert_eq!(rec.tree.doc_hash(), expected_hash);
        assert!(!wal_path.exists());
        drop(repo);
        drop(root);
    }

    #[test]
    fn slab_overflow_compacts_and_flips_epoch_in_place_reusing_same_slab() {
        let (mut app, root, _big) = wal_ready_app("wal_slab_overflow");
        let draft_id = app.current_draft_id().to_string();
        let draft_path = root.root().join("drafts").join(&draft_id);
        let wal_path = root
            .root()
            .join("drafts")
            .join(".wal")
            .join(format!("{draft_id}.wal"));

        // 64 tiny edits fill epoch 1's frame allowance.
        for i in 0..64 {
            app.doc_buffer_mut().insert("x");
            app.mark_doc_dirty();
            app.advance_virtual_time(Duration::from_secs(30));
            app.tick_timers();
            app.drain_in_flight_save();
            assert_eq!(app.active_document().wal_epoch, 1, "iter {i}");
            assert_eq!(app.active_document().wal_lsn, i + 1, "iter {i}");
            assert!(!app.doc_dirty(), "iter {i}");
        }
        let slab_capacity = app.active_document().wal_slab_capacity;
        assert!(slab_capacity >= 128 * 1024);
        assert_eq!(fs::metadata(&wal_path).unwrap().len(), slab_capacity);

        // The 65th edit hits the frame ceiling: background compaction
        // rewrites the main file and flips the SAME slab to epoch 2.
        app.doc_buffer_mut().insert("y");
        app.mark_doc_dirty();
        app.advance_virtual_time(Duration::from_secs(30));
        app.tick_timers();
        app.drain_in_flight_save();
        assert_eq!(app.active_document().wal_epoch, 2);
        assert_eq!(app.active_document().wal_lsn, 0);
        assert_eq!(app.active_document().wal_write_offset, 1024);
        assert_eq!(app.active_document().wal_slab_capacity, slab_capacity);
        assert!(wal_path.is_file(), "slab must be reused, not deleted");
        assert_eq!(fs::metadata(&wal_path).unwrap().len(), slab_capacity);
        assert_eq!(
            fs::read_to_string(&draft_path).unwrap(),
            app.doc_buffer().text().as_ref()
        );

        // The next edit writes epoch-2 LSN 1 into the same slab.
        app.doc_buffer_mut().insert("z");
        app.mark_doc_dirty();
        app.advance_virtual_time(Duration::from_secs(30));
        app.tick_timers();
        app.drain_in_flight_save();
        assert_eq!(app.active_document().wal_epoch, 2);
        assert_eq!(app.active_document().wal_lsn, 1);
        assert!(app.active_document().wal_write_offset > 1024);
        assert_eq!(fs::metadata(&wal_path).unwrap().len(), slab_capacity);

        // Lifecycle flush removes the slab entirely.
        let result = app.flush_and_save_draft_result(false);
        assert!(result.manuscript_saved());
        assert!(!app.active_document().has_uncompacted_wal());
        assert_eq!(app.active_document().wal_epoch, 0);
        assert!(!wal_path.exists());
        assert_eq!(
            fs::read_to_string(&draft_path).unwrap(),
            app.doc_buffer().text().as_ref()
        );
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
