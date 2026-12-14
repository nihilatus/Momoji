use super::{FlushOptions, RefreshMode, WriterApp, AUTOSAVE_INTERVAL};
use crate::bluetooth::BtEvent;
use crate::ui::MenuTab;
use std::time::Instant;

impl WriterApp {
    pub fn tick_timers(&mut self) -> RefreshMode {
        let now = Instant::now();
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

        // All persistent state shares a quiet period measured from its first dirty change.
        self.sync_learning_dirty();
        let retry_ready = self
            .flush_retry_after
            .map_or(true, |retry_after| now >= retry_after);
        if retry_ready
            && self.dirty_since.map_or(false, |dirty_since| {
                now.duration_since(dirty_since) >= AUTOSAVE_INTERVAL
            })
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
