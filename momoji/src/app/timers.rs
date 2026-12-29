use super::{RefreshMode, TeardownReason, WorkspaceMode, WriterApp};
use crate::bluetooth::BtEvent;
use crate::sys_util::{duration_us, perf_debug_enabled};
use crate::writer::compute_page_numbers;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, Default)]
pub struct TickPerfBreakdown {
    pub total_us: u64,
    pub refine_us: u64,
    pub refine_ran: bool,
    pub refine_unmeasured_left: bool,
}

impl WriterApp {
    pub fn take_last_tick_perf(&mut self) -> Option<TickPerfBreakdown> {
        self.last_tick_perf.take()
    }

    /// Returns `true` when the main loop should wake frequently (80 ms) to
    /// advance active timers, background saves, notices, display retries,
    /// Bluetooth UI state, or incremental layout refinement.
    pub fn needs_fast_timer_tick(&self) -> bool {
        if self.save_worker_is_busy()
            || self.active_pane().phantom_deadline().is_some()
            || self.display.has_pending_retry()
            || self.status_notice.is_some()
            || self.any_modal_needs_fast_tick()
        {
            return true;
        }
        self.workspace.has_unmeasured_layout()
    }

    pub fn tick_timers(&mut self) -> RefreshMode {
        let perf = perf_debug_enabled();
        let t_total = perf.then(Instant::now);
        let now = self.now();
        // 1. Apply any completed background save first (non-blocking poll).
        let mut refresh = RefreshMode::None;
        let done = self.persistence.try_recv_done();
        if let Some(done) = done {
            refresh = refresh.merge(self.apply_async_save_done(done));
        }

        // 2. Poll Bluetooth events.
        refresh = refresh.merge(self.poll_bt_events());

        // 3. Phantom deletion deferred reflow (active pane only).
        if let Some(deadline) = self.active_pane().phantom_deadline() {
            if now >= deadline {
                self.clear_phantom_gap();
                refresh = refresh.merge(RefreshMode::QualityGc16);
            }
        }

        // 4. Expire transient status notice.
        if let Some((_, expires)) = &self.status_notice {
            if now >= *expires {
                self.status_notice = None;
                if !self.has_any_modal() {
                    refresh = refresh.merge(RefreshMode::QualityGc16);
                }
            }
        }

        // 5. Retry pending display update after bounded backoff.
        if let Some(retry_mode) = self.display.poll_due_retry(now) {
            refresh = refresh.merge(retry_mode);
        }

        // 6. Refine estimated paragraph units in small idle batches. Intermediate
        // batches never repaint; only the final converged page-number change
        // requests one non-flashing GC16 update. In split mode both visible
        // panes refine (the inactive pane's cursor is its saved position).
        let panes_to_refine = self.panes_to_refine();
        let mut refine_us_sum = 0u64;
        let mut refine_ran_any = false;
        let mut refine_unmeasured_any = false;
        for pane_id in panes_to_refine {
            let (repaint, ran, refine_us, unmeasured_left) = self.refine_pane_layout(pane_id, perf);
            if perf {
                refine_us_sum = refine_us_sum.saturating_add(refine_us);
                refine_ran_any |= ran;
                refine_unmeasured_any |= unmeasured_left;
            }
            if repaint {
                refresh = refresh.merge(RefreshMode::QualityGc16);
            }
        }

        // 7. Schedule debounced autosave (always after save-completion handling).
        refresh = refresh.merge(self.tick_autosave(now));
        if let Some(t0) = t_total {
            self.last_tick_perf = Some(TickPerfBreakdown {
                total_us: duration_us(t0.elapsed()),
                refine_us: refine_us_sum,
                refine_ran: refine_ran_any,
                refine_unmeasured_left: refine_unmeasured_any,
            });
        }
        refresh
    }

    /// Refines one pane's estimated layout in a small idle batch.
    /// Returns `(repaint, ran, elapsed_us, has_unmeasured_left)`.
    fn refine_pane_layout(
        &mut self,
        pane_id: super::PaneId,
        perf: bool,
    ) -> (bool, bool, u64, bool) {
        if !self.workspace.pane(pane_id).layout_cache().has_unmeasured()
            || self.workspace.pane(pane_id).phantom_deadline().is_some()
        {
            return (false, false, 0, false);
        }
        if self.workspace.pane_and_doc_mut(pane_id).is_none() {
            return (false, false, 0, false);
        }
        let t_refine = perf.then(Instant::now);
        self.workspace.sync_pane_layout_cache(pane_id);
        if !self.workspace.pane(pane_id).layout_cache().has_unmeasured() {
            let us = t_refine.map(|t| duration_us(t.elapsed())).unwrap_or(0);
            return (false, false, us, false);
        }
        let old_pages = {
            let (start, per_page, total) = self.workspace.pane(pane_id).viewport().page_window();
            compute_page_numbers(start, per_page, total)
        };
        let has_unmeasured_left = {
            let (pane, doc) = self
                .workspace
                .pane_and_doc_mut(pane_id)
                .expect("checked above");
            pane.layout_cache_mut().refine_batch_buf(
                &doc.buffer,
                &mut self.fonts,
                256,
                Duration::from_millis(3),
            );
            pane.layout_cache().has_unmeasured()
        };
        if has_unmeasured_left {
            let us = t_refine.map(|t| duration_us(t.elapsed())).unwrap_or(0);
            return (false, true, us, true);
        }
        // Same-document inactive pane: cursor_start must use the pane's
        // saved cursor, not the shared buffer's (active pane) cursor.
        if pane_id == self.workspace.active_pane_id() {
            self.workspace.sync_active_pane_from_buffer();
        } else {
            self.workspace.sync_pane_with_document(pane_id);
        }
        let new_pages = {
            let (pane, doc) = self
                .workspace
                .pane_and_doc_mut(pane_id)
                .expect("checked above");
            let pane_cursor = pane.cursor();
            let (viewport, cache) = pane.viewport_and_cache_mut();
            let cursor_start = cache.cursor_start_unit_buf(
                &doc.buffer,
                pane_cursor,
                viewport.units_per_page(),
                &mut self.fonts,
            );
            viewport.apply_layout_refinement(cursor_start, cache);
            let (start, per_page, total) = viewport.page_window();
            compute_page_numbers(start, per_page, total)
        };
        let repaint = if new_pages != old_pages && !self.has_any_modal() {
            self.workspace
                .pane_mut(pane_id)
                .set_layout_refinement_dirty(true);
            true
        } else {
            false
        };
        let us = t_refine.map(|t| duration_us(t.elapsed())).unwrap_or(0);
        (repaint, true, us, false)
    }

    fn poll_bt_events(&mut self) -> RefreshMode {
        let mut refresh = RefreshMode::None;
        let bt_events = self.bt.poll_events();
        for ev in bt_events {
            match ev {
                BtEvent::StatusUpdated(_) => {
                    if self.menu.is_bluetooth_tab_open() {
                        refresh = refresh.merge(RefreshMode::QualityGc16);
                    }
                }
                BtEvent::PairingPromptChanged(prompt) => {
                    if prompt.is_some() {
                        let closed_overlay =
                            self.teardown_transient_modes(TeardownReason::SystemModalPreempt);
                        refresh = refresh.merge(if closed_overlay {
                            RefreshMode::ForceFull
                        } else {
                            RefreshMode::QualityGc16
                        });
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
                    self.set_notice(crate::locale::active::NOTICE_BT_BOND_INVALID);
                    refresh = refresh.merge(RefreshMode::QualityGc16);
                }
                BtEvent::Notice(notice) => {
                    self.set_notice(crate::locale::active::bt_notice_text(
                        &notice,
                        self.device_name,
                    ));
                    refresh = refresh.merge(RefreshMode::QualityGc16);
                }
            }
        }
        refresh
    }

    #[deny(clippy::wildcard_enum_match_arm)]
    fn panes_to_refine(&self) -> Vec<super::PaneId> {
        match self.workspace.mode() {
            WorkspaceMode::Split { .. } => vec![super::PaneId::Primary, super::PaneId::Secondary],
            WorkspaceMode::Single | WorkspaceMode::Outline { .. } => {
                vec![self.workspace.active_pane_id()]
            }
        }
    }
}
