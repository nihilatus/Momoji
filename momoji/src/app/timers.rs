use super::{FlushOptions, RefreshMode, WriterApp, AUTOSAVE_INTERVAL};
use crate::bluetooth::BtEvent;
use crate::ui::MenuTab;
use crate::writer::compute_page_numbers;
use std::time::Duration;

impl WriterApp {
    pub fn tick_timers(&mut self) -> RefreshMode {
        let now = self.now();
        let mut refresh = self.poll_bt_events();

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
            let old_pages = compute_page_numbers(
                self.viewport.last_displayed_start_unit,
                self.viewport.last_units_per_page,
                self.viewport.last_total_units,
            );
            self.layout_cache.refine_batch(
                self.doc_buffer.text(),
                &mut self.fonts,
                256,
                Duration::from_millis(3),
            );
            if !self.layout_cache.has_unmeasured() {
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
}
