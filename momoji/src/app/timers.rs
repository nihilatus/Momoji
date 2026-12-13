use super::{RefreshMode, WriterApp, AUTOSAVE_INTERVAL};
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

        // 4. 30-second silent background autosave (zero screen flash on success!)
        if self.doc_dirty && self.last_autosave_at.elapsed() >= AUTOSAVE_INTERVAL {
            let text_snapshot = self.doc_buffer.text().to_string();
            self.last_autosave_at = Instant::now();
            match self
                .drafts
                .save_draft(&self.current_draft_id, &text_snapshot)
            {
                Ok(_) => {
                    self.doc_dirty = false;
                    let cleared_error = self.save_error_notice.take().is_some();
                    self.exit_save_failure_confirmed = false;
                    eprintln!("[autosave] Silently saved {}", self.current_draft_id);
                    if cleared_error && !self.menu_open {
                        refresh = refresh.merge(RefreshMode::QualityGc16);
                    }
                }
                Err(err) => {
                    self.doc_dirty = true;
                    let msg = format!("自動保存失敗(未保存): {}", err);
                    eprintln!(
                        "[autosave] Failed to save {}: {}",
                        self.current_draft_id, err
                    );
                    self.save_error_notice = Some(msg.clone());
                    self.set_notice(msg);
                    if !self.menu_open {
                        refresh = refresh.merge(RefreshMode::QualityGc16);
                    }
                }
            }
        }

        // 5. Deferred batch flush for IME learned frequencies (learned_freq.tsv)
        match self.ime.kkc_engine.user_store.flush_learning_if_due() {
            Ok(true) => {
                eprintln!("[user_dict] Flushed learned_freq.tsv");
            }
            Ok(false) => {}
            Err(err) => {
                eprintln!("[user_dict] Failed to flush learned_freq.tsv: {}", err);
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
                BtEvent::DeviceConnected { mac, name, paired } => {
                    if paired {
                        self.config.bt_last_mac = Some(mac);
                        self.config.bt_last_name = Some(name);
                        self.save_config();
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
