use super::super::editor_overlay::EditorOverlay;
use super::super::lexicon_overlay::build_lexicon_overlay_state;
use super::super::{ModalKeyResult, ModalTouchResult};
use super::refresh_zhuyin_candidates;
use crate::app::keymap::KeyDecision;
use crate::app::menu::TouchOutcome;
use crate::app::{RefreshMode, WriterApp, READ_ONLY_NOTICE};
use crate::kernel::{HardwareKeyStroke, KeyCode};
use crate::lexicon::zhuyin::map_daqian_key;
use crate::locale::active::{
    NOTICE_LEXICON_DRAFT_FOCUS_REPLACE as NOTICE_DRAFT_FOCUS_REPLACE,
    NOTICE_LEXICON_STALE_BINDING as NOTICE_STALE_BINDING,
};
use crate::ui::ZhuyinTouchAction;

fn alt_digit_index(key: KeyCode) -> Option<usize> {
    Some(match key {
        KeyCode::Num1 => 0,
        KeyCode::Num2 => 1,
        KeyCode::Num3 => 2,
        KeyCode::Num4 => 3,
        KeyCode::Num5 => 4,
        KeyCode::Num6 => 5,
        KeyCode::Num7 => 6,
        KeyCode::Num8 => 7,
        KeyCode::Num9 => 8,
        _ => return None,
    })
}

fn page_step(app: &WriterApp) -> usize {
    app.last_zhuyin_layout()
        .map(|l| l.visible_rows.max(1))
        .unwrap_or(4)
}

fn move_selection(app: &mut WriterApp, delta: isize) -> RefreshMode {
    let Some(EditorOverlay::ZhuyinLookup(state)) = app.editor_overlay.as_mut() else {
        return RefreshMode::None;
    };
    if state.candidates.len() <= 1 {
        return RefreshMode::None;
    }
    let count = state.candidates.len() as isize;
    let cur = state.selected_index.min(state.candidates.len() - 1) as isize;
    let next = (cur + delta).rem_euclid(count) as usize;
    if next == state.selected_index {
        RefreshMode::None
    } else {
        state.selected_index = next;
        RefreshMode::QualityGc16
    }
}

fn step_page(app: &mut WriterApp, forward: bool) -> RefreshMode {
    let step = page_step(app);
    let Some(EditorOverlay::ZhuyinLookup(state)) = app.editor_overlay.as_mut() else {
        return RefreshMode::None;
    };
    if state.candidates.is_empty() {
        return RefreshMode::None;
    }
    let last = state.candidates.len() - 1;
    let next = if forward {
        (state.selected_index + step).min(last)
    } else {
        state.selected_index.saturating_sub(step)
    };
    if next == state.selected_index {
        RefreshMode::None
    } else {
        state.selected_index = next;
        RefreshMode::QualityGc16
    }
}

fn jump_to_lexicon(app: &mut WriterApp) -> ModalKeyResult {
    let (binding, surface, reading, read_only) = match app.editor_overlay.as_ref() {
        Some(EditorOverlay::ZhuyinLookup(state)) => {
            let Some(cand) = state.candidates.get(state.selected_index) else {
                return ModalKeyResult::Consumed {
                    refresh: RefreshMode::None,
                    decision: KeyDecision::Ignore,
                };
            };
            let reading = (!cand.reading.trim().is_empty()).then(|| cand.reading.clone());
            (
                state.binding.clone(),
                cand.surface.clone(),
                reading,
                state.read_only,
            )
        }
        _ => {
            return ModalKeyResult::Consumed {
                refresh: RefreshMode::None,
                decision: KeyDecision::Ignore,
            };
        }
    };
    let overlay_read_only = read_only || app.active_document().is_read_only();
    let lex_state =
        build_lexicon_overlay_state(binding, surface, reading, overlay_read_only, app.lexicon());
    app.last_editor_overlay_layout = None;
    app.editor_overlay = Some(EditorOverlay::Lexicon(lex_state));
    ModalKeyResult::Consumed {
        refresh: RefreshMode::ForceFull,
        decision: KeyDecision::Ignore,
    }
}

fn insert_selected_candidate(app: &mut WriterApp) -> ModalKeyResult {
    let (binding, surface, read_only) = match app.editor_overlay.as_ref() {
        Some(EditorOverlay::ZhuyinLookup(state)) => {
            let Some(cand) = state.candidates.get(state.selected_index) else {
                return ModalKeyResult::Consumed {
                    refresh: RefreshMode::None,
                    decision: KeyDecision::Ignore,
                };
            };
            (state.binding.clone(), cand.surface.clone(), state.read_only)
        }
        _ => {
            return ModalKeyResult::Consumed {
                refresh: RefreshMode::None,
                decision: KeyDecision::Ignore,
            };
        }
    };

    let is_selection = binding.raw_range.start < binding.raw_range.end;
    let doc_read_only = app.active_document().is_read_only();
    let focus_blocked = is_selection && app.config().draft_focus_mode;
    if read_only || doc_read_only || focus_blocked {
        let notice = if focus_blocked {
            NOTICE_DRAFT_FOCUS_REPLACE
        } else {
            READ_ONLY_NOTICE
        };
        app.set_notice(notice);
        return ModalKeyResult::Consumed {
            refresh: RefreshMode::QualityGc16,
            decision: KeyDecision::Ignore,
        };
    }

    if app.validate_binding_token(&binding, false).is_err() {
        let _ = app.close_editor_overlay_inner();
        app.set_notice(NOTICE_STALE_BINDING);
        return ModalKeyResult::CloseOnly {
            refresh: RefreshMode::ForceFull,
            decision: KeyDecision::Ignore,
        };
    }

    let refresh = app.apply_overlay_atomic_replacement(&binding, &surface, NOTICE_STALE_BINDING);
    ModalKeyResult::CloseOnly {
        refresh,
        decision: KeyDecision::Ignore,
    }
}

fn clear_composer(app: &mut WriterApp) -> RefreshMode {
    let lexicon = std::sync::Arc::clone(&app.lexicon);
    let Some(EditorOverlay::ZhuyinLookup(state)) = app.editor_overlay.as_mut() else {
        return RefreshMode::None;
    };
    if state.composer.clear() {
        refresh_zhuyin_candidates(state, &lexicon);
        RefreshMode::QualityGc16
    } else {
        RefreshMode::None
    }
}

pub(in crate::app::surfaces) fn handle_zhuyin_key(
    app: &mut WriterApp,
    stroke: HardwareKeyStroke,
) -> ModalKeyResult {
    // Alt+1..9 picks visible candidate slot 0..8 without colliding with Daqian digits.
    if stroke.alt && !stroke.ctrl && !stroke.shift {
        if let Some(slot) = alt_digit_index(stroke.key) {
            let step = page_step(app);
            let picked = match app.editor_overlay.as_mut() {
                Some(EditorOverlay::ZhuyinLookup(state)) if !state.candidates.is_empty() => {
                    let safe_sel = state.selected_index.min(state.candidates.len() - 1);
                    let win_start = (safe_sel / step) * step;
                    let idx = win_start + slot;
                    if idx < state.candidates.len() {
                        state.selected_index = idx;
                        true
                    } else {
                        false
                    }
                }
                _ => false,
            };
            if picked {
                return insert_selected_candidate(app);
            }
        }
        return ModalKeyResult::Consumed {
            refresh: RefreshMode::None,
            decision: KeyDecision::Ignore,
        };
    }

    if stroke.ctrl && !stroke.alt && !stroke.shift && stroke.key == KeyCode::Backspace {
        return ModalKeyResult::Consumed {
            refresh: clear_composer(app),
            decision: KeyDecision::Ignore,
        };
    }

    if stroke.ctrl || stroke.alt {
        return ModalKeyResult::Consumed {
            refresh: RefreshMode::None,
            decision: KeyDecision::Ignore,
        };
    }

    match stroke.key {
        KeyCode::Escape => {
            let _ = app.close_editor_overlay_inner();
            ModalKeyResult::CloseOnly {
                refresh: RefreshMode::ForceFull,
                decision: KeyDecision::Ignore,
            }
        }
        KeyCode::Backspace => {
            let lexicon = std::sync::Arc::clone(&app.lexicon);
            let refresh =
                if let Some(EditorOverlay::ZhuyinLookup(state)) = app.editor_overlay.as_mut() {
                    if state.composer.backspace() {
                        refresh_zhuyin_candidates(state, &lexicon);
                        RefreshMode::QualityGc16
                    } else {
                        RefreshMode::None
                    }
                } else {
                    RefreshMode::None
                };
            ModalKeyResult::Consumed {
                refresh,
                decision: KeyDecision::Ignore,
            }
        }
        KeyCode::ForwardDelete => ModalKeyResult::Consumed {
            refresh: clear_composer(app),
            decision: KeyDecision::Ignore,
        },
        KeyCode::Up => ModalKeyResult::Consumed {
            refresh: move_selection(app, -1),
            decision: KeyDecision::Ignore,
        },
        KeyCode::Down => ModalKeyResult::Consumed {
            refresh: move_selection(app, 1),
            decision: KeyDecision::Ignore,
        },
        KeyCode::PageUp => ModalKeyResult::Consumed {
            refresh: step_page(app, false),
            decision: KeyDecision::Ignore,
        },
        KeyCode::PageDown => ModalKeyResult::Consumed {
            refresh: step_page(app, true),
            decision: KeyDecision::Ignore,
        },
        KeyCode::Home => {
            let changed = match app.editor_overlay.as_mut() {
                Some(EditorOverlay::ZhuyinLookup(state)) if state.selected_index != 0 => {
                    state.selected_index = 0;
                    true
                }
                _ => false,
            };
            ModalKeyResult::Consumed {
                refresh: if changed {
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                },
                decision: KeyDecision::Ignore,
            }
        }
        KeyCode::Tab => jump_to_lexicon(app),
        KeyCode::Enter => insert_selected_candidate(app),
        key if map_daqian_key(key).is_some() => {
            let lexicon = std::sync::Arc::clone(&app.lexicon);
            let refresh =
                if let Some(EditorOverlay::ZhuyinLookup(state)) = app.editor_overlay.as_mut() {
                    if state.composer.feed_key(key) {
                        refresh_zhuyin_candidates(state, &lexicon);
                        RefreshMode::QualityGc16
                    } else {
                        RefreshMode::None
                    }
                } else {
                    RefreshMode::None
                };
            ModalKeyResult::Consumed {
                refresh,
                decision: KeyDecision::Ignore,
            }
        }
        _ => ModalKeyResult::Consumed {
            refresh: RefreshMode::None,
            decision: KeyDecision::Ignore,
        },
    }
}

pub(in crate::app::surfaces) fn handle_zhuyin_touch(
    app: &mut WriterApp,
    lx: f32,
    ly: f32,
) -> ModalTouchResult {
    let Some(action) = app
        .last_zhuyin_layout()
        .map(|layout| layout.hit_test(lx, ly))
    else {
        return ModalTouchResult::Outside {
            outcome: TouchOutcome::None,
            refresh: RefreshMode::None,
        };
    };

    #[deny(clippy::wildcard_enum_match_arm)]
    match action {
        ZhuyinTouchAction::Close | ZhuyinTouchAction::OutsideCard => {
            let _ = app.close_editor_overlay_inner();
            ModalTouchResult::Closed {
                outcome: TouchOutcome::ZhuyinOverlay(action),
                refresh: RefreshMode::ForceFull,
            }
        }
        ZhuyinTouchAction::ClearInput => ModalTouchResult::Consumed {
            outcome: TouchOutcome::ZhuyinOverlay(action),
            refresh: clear_composer(app),
        },
        ZhuyinTouchAction::OpenLexicon => {
            let res = jump_to_lexicon(app);
            let refresh = match res {
                ModalKeyResult::Consumed { refresh, .. }
                | ModalKeyResult::CloseOnly { refresh, .. } => refresh,
                ModalKeyResult::CloseAndForward => RefreshMode::ForceFull,
            };
            ModalTouchResult::Consumed {
                outcome: TouchOutcome::ZhuyinOverlay(action),
                refresh,
            }
        }
        ZhuyinTouchAction::PrevPage => ModalTouchResult::Consumed {
            outcome: TouchOutcome::ZhuyinOverlay(action),
            refresh: step_page(app, false),
        },
        ZhuyinTouchAction::NextPage => ModalTouchResult::Consumed {
            outcome: TouchOutcome::ZhuyinOverlay(action),
            refresh: step_page(app, true),
        },
        ZhuyinTouchAction::CardBackground => ModalTouchResult::Outside {
            outcome: TouchOutcome::ZhuyinOverlay(action),
            refresh: RefreshMode::None,
        },
        ZhuyinTouchAction::SelectCandidate(idx) => {
            let in_range = match app.editor_overlay.as_mut() {
                Some(EditorOverlay::ZhuyinLookup(state)) if idx < state.candidates.len() => {
                    state.selected_index = idx;
                    true
                }
                _ => false,
            };
            if !in_range {
                return ModalTouchResult::Outside {
                    outcome: TouchOutcome::ZhuyinOverlay(action),
                    refresh: RefreshMode::None,
                };
            }
            #[deny(clippy::wildcard_enum_match_arm)]
            match insert_selected_candidate(app) {
                ModalKeyResult::Consumed { refresh, .. } => ModalTouchResult::Consumed {
                    outcome: TouchOutcome::ZhuyinOverlay(action),
                    refresh,
                },
                ModalKeyResult::CloseOnly { refresh, .. } => ModalTouchResult::Closed {
                    outcome: TouchOutcome::ZhuyinOverlay(action),
                    refresh,
                },
                ModalKeyResult::CloseAndForward => ModalTouchResult::Closed {
                    outcome: TouchOutcome::ZhuyinOverlay(action),
                    refresh: RefreshMode::ForceFull,
                },
            }
        }
    }
}
