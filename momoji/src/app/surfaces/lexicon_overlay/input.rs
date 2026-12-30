use super::super::editor_overlay::EditorOverlay;
use super::super::{ModalKeyResult, ModalTouchResult};
use super::rebuild_active_candidates;
use crate::app::keymap::KeyDecision;
use crate::app::menu::TouchOutcome;
use crate::app::{RefreshMode, WriterApp, READ_ONLY_NOTICE};
use crate::kernel::{HardwareKeyStroke, KeyCode};
use crate::locale::active::{
    NOTICE_LEXICON_DRAFT_FOCUS_REPLACE as NOTICE_DRAFT_FOCUS_REPLACE,
    NOTICE_LEXICON_STALE_BINDING as NOTICE_STALE_BINDING,
};
use crate::ui::{LexiconTab, LexiconTouchAction};

fn digit_index(key: KeyCode) -> Option<usize> {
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

fn scroll_metrics(app: &WriterApp) -> (usize, usize) {
    app.last_lexicon_layout()
        .map(|l| (l.scroll_page_lines, l.scroll_total_lines))
        .unwrap_or((0, 0))
}

fn scroll_step(app: &WriterApp) -> (usize, usize) {
    let (page_lines, total_lines) = scroll_metrics(app);
    let step = page_lines.saturating_sub(1).max(1);
    let max_scroll = total_lines.saturating_sub(page_lines);
    (step, max_scroll)
}

fn apply_scroll_delta(app: &mut WriterApp, delta: isize) -> RefreshMode {
    let (_, max_scroll) = scroll_step(app);
    let Some(EditorOverlay::Lexicon(state)) = app.editor_overlay.as_mut() else {
        return RefreshMode::None;
    };
    #[deny(clippy::wildcard_enum_match_arm)]
    let slot = match state.active_tab {
        LexiconTab::Dictionary => &mut state.dict_scroll_line,
        LexiconTab::Thesaurus => &mut state.notes_scroll_line,
    };
    let next = if delta < 0 {
        slot.saturating_sub(delta.unsigned_abs())
    } else {
        slot.saturating_add(delta as usize).min(max_scroll)
    };
    if next == *slot {
        RefreshMode::None
    } else {
        *slot = next;
        RefreshMode::QualityGc16
    }
}

fn step_synonym_group(app: &mut WriterApp, delta: isize) -> RefreshMode {
    let Some(EditorOverlay::Lexicon(state)) = app.editor_overlay.as_mut() else {
        return RefreshMode::None;
    };
    if state.synonym_groups.len() <= 1 {
        return RefreshMode::None;
    }
    let count = state.synonym_groups.len() as isize;
    let cur = state.active_group_index.min(state.synonym_groups.len() - 1) as isize;
    let next = (cur + delta).rem_euclid(count) as usize;
    if next == state.active_group_index {
        return RefreshMode::None;
    }
    state.active_group_index = next;
    state.selected_index = 0;
    state.notes_scroll_line = 0;
    rebuild_active_candidates(state);
    RefreshMode::QualityGc16
}

fn handle_dictionary_key(app: &mut WriterApp, stroke: HardwareKeyStroke) -> RefreshMode {
    let (page_step, _) = scroll_step(app);
    let page_step_i = page_step as isize;
    match (stroke.shift, stroke.key) {
        (false, KeyCode::Up) => apply_scroll_delta(app, -2),
        (false, KeyCode::Down) => apply_scroll_delta(app, 2),
        (false, KeyCode::PageUp | KeyCode::Left) => apply_scroll_delta(app, -page_step_i),
        (false, KeyCode::PageDown | KeyCode::Right) => apply_scroll_delta(app, page_step_i),
        (false, KeyCode::Home) => {
            if let Some(EditorOverlay::Lexicon(state)) = app.editor_overlay.as_mut() {
                if state.dict_scroll_line != 0 {
                    state.dict_scroll_line = 0;
                    return RefreshMode::QualityGc16;
                }
            }
            RefreshMode::None
        }
        _ => RefreshMode::None,
    }
}

fn handle_thesaurus_key(app: &mut WriterApp, stroke: HardwareKeyStroke) -> ModalKeyResult {
    if !stroke.shift {
        if let Some(delta) = match stroke.key {
            KeyCode::Up => Some(-1isize),
            KeyCode::Down => Some(1isize),
            _ => None,
        } {
            let changed = match app.editor_overlay.as_mut() {
                Some(EditorOverlay::Lexicon(state)) if state.candidates.len() > 1 => {
                    let count = state.candidates.len() as isize;
                    let cur = state.selected_index.min(state.candidates.len() - 1) as isize;
                    state.selected_index = (cur + delta).rem_euclid(count) as usize;
                    state.notes_scroll_line = 0;
                    true
                }
                _ => false,
            };
            return ModalKeyResult::Consumed {
                refresh: if changed {
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                },
                decision: KeyDecision::Ignore,
            };
        }

        if let Some(delta) = match stroke.key {
            KeyCode::Left => Some(-1isize),
            KeyCode::Right => Some(1isize),
            _ => None,
        } {
            return ModalKeyResult::Consumed {
                refresh: step_synonym_group(app, delta),
                decision: KeyDecision::Ignore,
            };
        }

        let (page_step, _) = scroll_step(app);
        match stroke.key {
            KeyCode::PageUp => {
                return ModalKeyResult::Consumed {
                    refresh: apply_scroll_delta(app, -(page_step as isize)),
                    decision: KeyDecision::Ignore,
                };
            }
            KeyCode::PageDown => {
                return ModalKeyResult::Consumed {
                    refresh: apply_scroll_delta(app, page_step as isize),
                    decision: KeyDecision::Ignore,
                };
            }
            KeyCode::Home => {
                let changed = match app.editor_overlay.as_mut() {
                    Some(EditorOverlay::Lexicon(state)) if state.notes_scroll_line != 0 => {
                        state.notes_scroll_line = 0;
                        true
                    }
                    _ => false,
                };
                return ModalKeyResult::Consumed {
                    refresh: if changed {
                        RefreshMode::QualityGc16
                    } else {
                        RefreshMode::None
                    },
                    decision: KeyDecision::Ignore,
                };
            }
            _ => {}
        }

        if let Some(idx) = digit_index(stroke.key) {
            let (in_range, read_only) = match app.editor_overlay.as_mut() {
                Some(EditorOverlay::Lexicon(state)) if idx < state.candidates.len() => {
                    state.selected_index = idx;
                    (true, state.read_only)
                }
                _ => (false, false),
            };
            if !in_range {
                return ModalKeyResult::Consumed {
                    refresh: RefreshMode::None,
                    decision: KeyDecision::Ignore,
                };
            }
            if read_only {
                let notice = if app.config().draft_focus_mode {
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
            return apply_selected_lexicon_candidate(app);
        }

        if stroke.key == KeyCode::Enter {
            return apply_selected_lexicon_candidate(app);
        }
    }

    ModalKeyResult::Consumed {
        refresh: RefreshMode::None,
        decision: KeyDecision::Ignore,
    }
}

pub(in crate::app::surfaces) fn handle_lexicon_key(
    app: &mut WriterApp,
    stroke: HardwareKeyStroke,
) -> ModalKeyResult {
    if stroke.ctrl || stroke.alt {
        return ModalKeyResult::Consumed {
            refresh: RefreshMode::None,
            decision: KeyDecision::Ignore,
        };
    }

    if !stroke.shift && stroke.key == KeyCode::Escape {
        let _ = app.close_editor_overlay_inner();
        return ModalKeyResult::CloseOnly {
            refresh: RefreshMode::ForceFull,
            decision: KeyDecision::Ignore,
        };
    }

    if stroke.key == KeyCode::Tab {
        if let Some(EditorOverlay::Lexicon(state)) = app.editor_overlay.as_mut() {
            state.active_tab = state.active_tab.toggled();
            return ModalKeyResult::Consumed {
                refresh: RefreshMode::QualityGc16,
                decision: KeyDecision::Ignore,
            };
        }
    }

    let Some(active_tab) = app.editor_overlay.as_ref().and_then(|o| match o {
        EditorOverlay::Lexicon(state) => Some(state.active_tab),
        EditorOverlay::FuriganaEdit(_) | EditorOverlay::ZhuyinLookup(_) => None,
    }) else {
        return ModalKeyResult::Consumed {
            refresh: RefreshMode::None,
            decision: KeyDecision::Ignore,
        };
    };

    #[deny(clippy::wildcard_enum_match_arm)]
    match active_tab {
        LexiconTab::Dictionary => ModalKeyResult::Consumed {
            refresh: handle_dictionary_key(app, stroke),
            decision: KeyDecision::Ignore,
        },
        LexiconTab::Thesaurus => handle_thesaurus_key(app, stroke),
    }
}

fn apply_selected_lexicon_candidate(app: &mut WriterApp) -> ModalKeyResult {
    let (binding, replacement, read_only) = match app.editor_overlay.as_ref() {
        Some(EditorOverlay::Lexicon(state)) => {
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

    if read_only {
        let notice = if app.config().draft_focus_mode {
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

    if app.validate_binding_token(&binding, true).is_err() {
        let _ = app.close_editor_overlay_inner();
        app.set_notice(NOTICE_STALE_BINDING);
        return ModalKeyResult::CloseOnly {
            refresh: RefreshMode::ForceFull,
            decision: KeyDecision::Ignore,
        };
    }

    let refresh =
        app.apply_overlay_atomic_replacement(&binding, &replacement, NOTICE_STALE_BINDING);
    ModalKeyResult::CloseOnly {
        refresh,
        decision: KeyDecision::Ignore,
    }
}

pub(in crate::app::surfaces) fn handle_lexicon_touch(
    app: &mut WriterApp,
    lx: f32,
    ly: f32,
) -> ModalTouchResult {
    let Some(action) = app
        .last_lexicon_layout()
        .map(|layout| layout.hit_test(lx, ly))
    else {
        return ModalTouchResult::Outside {
            outcome: TouchOutcome::None,
            refresh: RefreshMode::None,
        };
    };

    #[deny(clippy::wildcard_enum_match_arm)]
    match action {
        LexiconTouchAction::Close | LexiconTouchAction::OutsideCard => {
            let _ = app.close_editor_overlay_inner();
            ModalTouchResult::Closed {
                outcome: TouchOutcome::LexiconOverlay(action),
                refresh: RefreshMode::ForceFull,
            }
        }
        LexiconTouchAction::SelectTab(tab) => {
            let changed = if let Some(EditorOverlay::Lexicon(state)) = app.editor_overlay.as_mut() {
                if state.active_tab != tab {
                    state.active_tab = tab;
                    true
                } else {
                    false
                }
            } else {
                false
            };
            ModalTouchResult::Consumed {
                outcome: TouchOutcome::LexiconOverlay(action),
                refresh: if changed {
                    RefreshMode::QualityGc16
                } else {
                    RefreshMode::None
                },
            }
        }
        LexiconTouchAction::PrevGroup => ModalTouchResult::Consumed {
            outcome: TouchOutcome::LexiconOverlay(action),
            refresh: step_synonym_group(app, -1),
        },
        LexiconTouchAction::NextGroup => ModalTouchResult::Consumed {
            outcome: TouchOutcome::LexiconOverlay(action),
            refresh: step_synonym_group(app, 1),
        },
        LexiconTouchAction::PrevPage => {
            let (step, _) = scroll_step(app);
            ModalTouchResult::Consumed {
                outcome: TouchOutcome::LexiconOverlay(action),
                refresh: apply_scroll_delta(app, -(step as isize)),
            }
        }
        LexiconTouchAction::NextPage => {
            let (step, _) = scroll_step(app);
            ModalTouchResult::Consumed {
                outcome: TouchOutcome::LexiconOverlay(action),
                refresh: apply_scroll_delta(app, step as isize),
            }
        }
        LexiconTouchAction::CardBackground => ModalTouchResult::Outside {
            outcome: TouchOutcome::LexiconOverlay(action),
            refresh: RefreshMode::None,
        },
        LexiconTouchAction::SelectCandidate(idx) => {
            let (in_range, read_only) = match app.editor_overlay.as_mut() {
                Some(EditorOverlay::Lexicon(state)) if idx < state.candidates.len() => {
                    state.selected_index = idx;
                    (true, state.read_only)
                }
                _ => (false, false),
            };
            if !in_range {
                return ModalTouchResult::Outside {
                    outcome: TouchOutcome::LexiconOverlay(action),
                    refresh: RefreshMode::None,
                };
            }
            if read_only {
                let notice = if app.config().draft_focus_mode {
                    NOTICE_DRAFT_FOCUS_REPLACE
                } else {
                    READ_ONLY_NOTICE
                };
                app.set_notice(notice);
                return ModalTouchResult::Consumed {
                    outcome: TouchOutcome::LexiconOverlay(action),
                    refresh: RefreshMode::QualityGc16,
                };
            }
            #[deny(clippy::wildcard_enum_match_arm)]
            match apply_selected_lexicon_candidate(app) {
                ModalKeyResult::Consumed { refresh, .. } => ModalTouchResult::Consumed {
                    outcome: TouchOutcome::LexiconOverlay(action),
                    refresh,
                },
                ModalKeyResult::CloseOnly { refresh, .. } => ModalTouchResult::Closed {
                    outcome: TouchOutcome::LexiconOverlay(action),
                    refresh,
                },
                ModalKeyResult::CloseAndForward => ModalTouchResult::Closed {
                    outcome: TouchOutcome::LexiconOverlay(action),
                    refresh: RefreshMode::ForceFull,
                },
            }
        }
    }
}
