use super::{RefreshMode, WriterApp};
use crate::bluetooth::BtEvent;
use crate::sys_util::{duration_us, perf_debug_enabled};
use crate::ui::MenuTab;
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
            || self.active_pane().phantom_deadline.is_some()
            || self.display.has_pending_retry()
            || self.status_notice.is_some()
            || (self.menu.open && self.menu.active_tab == MenuTab::Bluetooth)
            || self.has_active_pairing_prompt()
        {
            return true;
        }
        if self.workspace.is_split() {
            self.workspace.panes[super::PaneId::Primary.index()]
                .layout_cache
                .has_unmeasured()
                || self.workspace.panes[super::PaneId::Secondary.index()]
                    .layout_cache
                    .has_unmeasured()
        } else {
            self.active_pane().layout_cache.has_unmeasured()
        }
    }

    pub fn tick_timers(&mut self) -> RefreshMode {
        let perf = perf_debug_enabled();
        let t_total = perf.then(Instant::now);
        let now = self.now();
        // Apply any completed background save first (non-blocking poll).
        let mut refresh = RefreshMode::None;
        let done = self.persistence.try_recv_done();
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
                if !self.menu.open {
                    refresh = refresh.merge(RefreshMode::QualityGc16);
                }
            }
        }

        // 4. Retry pending display update after bounded backoff
        if let Some(retry_mode) = self.display.poll_due_retry(now) {
            refresh = refresh.merge(retry_mode);
        }

        // Refine estimated paragraph units in small idle batches. Intermediate
        // batches never repaint; only the final converged page-number change
        // requests one non-flashing GC16 update. In split mode both visible
        // panes refine (the inactive pane's cursor is its saved position).
        let panes_to_refine: Vec<super::PaneId> = if self.workspace.is_split() {
            vec![super::PaneId::Primary, super::PaneId::Secondary]
        } else {
            vec![self.workspace.active_pane]
        };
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
        let pane_idx = pane_id.index();
        let doc_id = self.workspace.panes[pane_idx].document_id;
        let Some(doc_idx) = self.workspace.document_index(doc_id) else {
            return (false, false, 0, false);
        };
        if !self.workspace.panes[pane_idx].layout_cache.has_unmeasured()
            || self.workspace.panes[pane_idx].phantom_deadline.is_some()
        {
            return (false, false, 0, false);
        }
        let t_refine = perf.then(Instant::now);
        self.workspace.panes[pane_idx]
            .layout_cache
            .sync_with_buffer(&self.workspace.documents[doc_idx].buffer);
        if !self.workspace.panes[pane_idx].layout_cache.has_unmeasured() {
            let us = t_refine.map(|t| duration_us(t.elapsed())).unwrap_or(0);
            return (false, false, us, false);
        }
        let old_pages = compute_page_numbers(
            self.workspace.panes[pane_idx]
                .viewport
                .last_displayed_start_unit,
            self.workspace.panes[pane_idx].viewport.last_units_per_page,
            self.workspace.panes[pane_idx].viewport.last_total_units,
        );
        self.workspace.panes[pane_idx]
            .layout_cache
            .refine_batch_buf(
                &self.workspace.documents[doc_idx].buffer,
                &mut |s: &str, fam: crate::config::WriterFontFamily, sz: f32, wt: i8| {
                    self.fonts.measure_text(s, fam, sz, wt)
                },
                256,
                Duration::from_millis(3),
            );
        if self.workspace.panes[pane_idx].layout_cache.has_unmeasured() {
            let us = t_refine.map(|t| duration_us(t.elapsed())).unwrap_or(0);
            return (false, true, us, true);
        }
        // Same-document inactive pane: cursor_start must use the pane's
        // saved cursor, not the shared buffer's (active pane) cursor.
        if pane_id == self.workspace.active_pane {
            self.workspace.sync_active_pane_from_buffer();
        } else {
            self.workspace.sync_pane_with_document(pane_id);
        }
        let pane_cursor = self.workspace.panes[pane_idx].cursor;
        let units_per_page = self.workspace.panes[pane_idx].viewport.last_units_per_page;
        let cursor_start = self.workspace.panes[pane_idx]
            .layout_cache
            .cursor_start_unit_buf(
                &self.workspace.documents[doc_idx].buffer,
                pane_cursor,
                units_per_page,
                &mut |s: &str, fam: crate::config::WriterFontFamily, sz: f32, wt: i8| {
                    self.fonts.measure_text(s, fam, sz, wt)
                },
            );
        self.workspace.panes[pane_idx]
            .viewport
            .last_cursor_start_unit = cursor_start;
        // Disjoint field borrows: viewport mutably, layout cache
        // immutably, both through the same pane reference.
        let pane = &mut self.workspace.panes[pane_idx];
        pane.viewport
            .refresh_after_layout_refinement(&pane.layout_cache);
        let new_pages = compute_page_numbers(
            pane.viewport.last_displayed_start_unit,
            pane.viewport.last_units_per_page,
            pane.viewport.last_total_units,
        );
        let repaint = if new_pages != old_pages
            && !self.menu.open
            && !self.has_active_pairing_prompt()
            && !self.has_pending_recovery()
        {
            self.workspace.panes[pane_idx].layout_refinement_dirty = true;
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
                    if self.menu.open && self.menu.active_tab == MenuTab::Bluetooth {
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
