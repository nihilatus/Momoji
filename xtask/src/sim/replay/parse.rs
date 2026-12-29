use momoji::app::{ExitReason, ImeTarget};
use momoji::display::Waveform;
use momoji::ime::ImePhase;
use momoji::input::KeyboardLifecycle;
use momoji::kernel::{
    KeyCode, PairingPromptKind, PhysicalKeyboardLayout, ScreenOrientation, SpaceWidthMode,
    VerticalImeArrowMode, WriterFontFamily, WritingDirection,
};
use momoji::ui::{MenuTab, MenuTouchAction};

pub(super) fn parse_key_code(name: &str) -> Result<KeyCode, String> {
    match name {
        "Enter" => Ok(KeyCode::Enter),
        "Space" => Ok(KeyCode::Space),
        "Backspace" => Ok(KeyCode::Backspace),
        "Tab" => Ok(KeyCode::Tab),
        "Home" => Ok(KeyCode::Home),
        "End" => Ok(KeyCode::End),
        "Up" => Ok(KeyCode::Up),
        "Down" => Ok(KeyCode::Down),
        "Left" => Ok(KeyCode::Left),
        "Right" => Ok(KeyCode::Right),
        "Escape" => Ok(KeyCode::Escape),
        "LeftBracket" => Ok(KeyCode::LeftBracket),
        "RightBracket" => Ok(KeyCode::RightBracket),
        "Z" => Ok(KeyCode::Z),
        "Y" => Ok(KeyCode::Y),
        "W" => Ok(KeyCode::W),
        "S" => Ok(KeyCode::S),
        "L" => Ok(KeyCode::L),
        "D" => Ok(KeyCode::D),
        "O" => Ok(KeyCode::O),
        "G" => Ok(KeyCode::G),
        "E" => Ok(KeyCode::E),
        "B" => Ok(KeyCode::B),
        "J" => Ok(KeyCode::J),
        "T" => Ok(KeyCode::T),
        "PageUp" => Ok(KeyCode::PageUp),
        "PageDown" => Ok(KeyCode::PageDown),
        other => Err(format!("unsupported replay KeyCode: {other:?}")),
    }
}

pub(super) fn parse_menu_tab(name: &str) -> Result<MenuTab, String> {
    match name {
        "Basic" => Ok(MenuTab::Basic),
        "Text" => Ok(MenuTab::Text),
        "Input" => Ok(MenuTab::Input),
        "Draft" => Ok(MenuTab::Draft),
        "Bluetooth" => Ok(MenuTab::Bluetooth),
        other => Err(format!("unknown MenuTab: {other:?}")),
    }
}

pub(super) fn parse_keyboard_layout(name: &str) -> Result<PhysicalKeyboardLayout, String> {
    match name {
        "Us" => Ok(PhysicalKeyboardLayout::Us),
        "Jis" => Ok(PhysicalKeyboardLayout::Jis),
        other => Err(format!("unknown PhysicalKeyboardLayout: {other:?}")),
    }
}

pub(super) fn parse_font_family(name: &str) -> Result<WriterFontFamily, String> {
    match name {
        "Mincho" => Ok(WriterFontFamily::Mincho),
        "Gothic" => Ok(WriterFontFamily::Gothic),
        "Kyokasho" => Ok(WriterFontFamily::Kyokasho),
        other => Err(format!("unknown WriterFontFamily: {other:?}")),
    }
}

pub(super) fn parse_space_width_mode(name: &str) -> Result<SpaceWidthMode, String> {
    match name {
        "GenkoFullWidth" => Ok(SpaceWidthMode::GenkoFullWidth),
        "MarkdownHalfWidth" => Ok(SpaceWidthMode::MarkdownHalfWidth),
        other => Err(format!("unknown SpaceWidthMode: {other:?}")),
    }
}

pub(super) fn parse_vertical_arrow_mode(name: &str) -> Result<VerticalImeArrowMode, String> {
    match name {
        "StandardIme" => Ok(VerticalImeArrowMode::StandardIme),
        "VisualDirection" => Ok(VerticalImeArrowMode::VisualDirection),
        other => Err(format!("unknown VerticalImeArrowMode: {other:?}")),
    }
}

pub(super) fn parse_orientation(name: &str) -> Result<ScreenOrientation, String> {
    match name {
        "Portrait0" => Ok(ScreenOrientation::Portrait0),
        "Landscape90" => Ok(ScreenOrientation::Landscape90),
        "Portrait180" => Ok(ScreenOrientation::Portrait180),
        "Landscape270" => Ok(ScreenOrientation::Landscape270),
        other => Err(format!("unknown ScreenOrientation: {other:?}")),
    }
}

pub(super) fn parse_direction(name: &str) -> Result<WritingDirection, String> {
    match name {
        "VerticalRl" => Ok(WritingDirection::VerticalRl),
        "Horizontal" => Ok(WritingDirection::Horizontal),
        other => Err(format!("unknown WritingDirection: {other:?}")),
    }
}

pub(super) fn parse_ime_phase(name: &str) -> Result<ImePhase, String> {
    match name {
        "Idle" => Ok(ImePhase::Idle),
        "PreEdit" => Ok(ImePhase::PreEdit),
        "InlineConvert" => Ok(ImePhase::InlineConvert),
        "CandidateBar" => Ok(ImePhase::CandidateBar),
        other => Err(format!("unknown ImePhase: {other:?}")),
    }
}

pub(super) fn parse_ime_target(name: &str) -> Result<ImeTarget, String> {
    match name {
        "BodyEditor" => Ok(ImeTarget::BodyEditor),
        "RubyField" => Ok(ImeTarget::RubyField),
        other => Err(format!("unknown ImeTarget: {other:?}")),
    }
}

pub(super) fn parse_waveform(name: &str) -> Result<Waveform, String> {
    match name {
        "Gc16" => Ok(Waveform::Gc16),
        "Du" => Ok(Waveform::Du),
        "A2" => Ok(Waveform::A2),
        "Auto" => Ok(Waveform::Auto),
        other => Err(format!("unknown Waveform: {other:?}")),
    }
}

pub(super) fn parse_exit_reason(name: &str) -> Result<ExitReason, String> {
    match name {
        "ReturnToKobo" => Ok(ExitReason::ReturnToKobo),
        "LowBattery" => Ok(ExitReason::LowBattery),
        other => Err(format!("unknown ExitReason: {other:?}")),
    }
}

pub(super) fn parse_lifecycle(name: &str) -> Result<KeyboardLifecycle, String> {
    match name {
        "ReaderAttached" => Ok(KeyboardLifecycle::ReaderAttached),
        "InputObserved" => Ok(KeyboardLifecycle::InputObserved),
        "Disconnected" => Ok(KeyboardLifecycle::Disconnected),
        other => Err(format!("unknown KeyboardLifecycle: {other:?}")),
    }
}

pub(super) fn parse_pairing_kind(name: &str) -> Result<PairingPromptKind, String> {
    match name {
        "ConfirmPasskey" => Ok(PairingPromptKind::ConfirmPasskey),
        "EnterOnKeyboard" => Ok(PairingPromptKind::EnterOnKeyboard),
        "Authorizing" => Ok(PairingPromptKind::Authorizing),
        other => Err(format!("unknown PairingPromptKind: {other:?}")),
    }
}

pub(super) fn build_menu_action(
    action: &str,
    arg_str: Option<&str>,
    arg_int: Option<i64>,
    arg_bool: Option<bool>,
) -> Result<MenuTouchAction, String> {
    match action {
        "SelectTab" => {
            let tab = arg_str.ok_or("SelectTab requires arg_str")?;
            Ok(MenuTouchAction::SelectTab(parse_menu_tab(tab)?))
        }
        "SetKeyboardLayout" => {
            let layout = arg_str.ok_or("SetKeyboardLayout requires arg_str")?;
            Ok(MenuTouchAction::SetKeyboardLayout(parse_keyboard_layout(
                layout,
            )?))
        }
        "CloseMenu" => Ok(MenuTouchAction::CloseMenu),
        "SetNativeImeMode" | "SetJapaneseMode" => {
            let enabled = arg_bool.ok_or("SetNativeImeMode requires arg_bool")?;
            Ok(MenuTouchAction::SetNativeImeMode(enabled))
        }
        "SetFontFamily" => {
            let fam = arg_str.ok_or("SetFontFamily requires arg_str")?;
            Ok(MenuTouchAction::SetFontFamily(parse_font_family(fam)?))
        }
        "SetFontWeight" => {
            let w = arg_int.ok_or("SetFontWeight requires arg_int")?;
            let w_i8 = i8::try_from(w).map_err(|_| format!("invalid font weight: {w}"))?;
            Ok(MenuTouchAction::SetFontWeight(w_i8))
        }
        "SetBrightness" => {
            let b = arg_int.ok_or("SetBrightness requires arg_int")?;
            let b_u8 = u8::try_from(b).map_err(|_| format!("invalid brightness: {b}"))?;
            Ok(MenuTouchAction::SetBrightness(b_u8))
        }
        "SetWarmth" => {
            let w = arg_int.ok_or("SetWarmth requires arg_int")?;
            let w_u8 = u8::try_from(w).map_err(|_| format!("invalid warmth: {w}"))?;
            Ok(MenuTouchAction::SetWarmth(w_u8))
        }
        "SetSpaceWidthMode" => {
            let m = arg_str.ok_or("SetSpaceWidthMode requires arg_str")?;
            Ok(MenuTouchAction::SetSpaceWidthMode(parse_space_width_mode(
                m,
            )?))
        }
        "SetVerticalArrowMode" => {
            let m = arg_str.ok_or("SetVerticalArrowMode requires arg_str")?;
            Ok(MenuTouchAction::SetVerticalArrowMode(
                parse_vertical_arrow_mode(m)?,
            ))
        }
        "ToggleOpenDraftInSecondary" => Ok(MenuTouchAction::ToggleOpenDraftInSecondary),
        "OpenDraftInSecondary" => {
            let id = arg_str.ok_or("OpenDraftInSecondary requires arg_str")?;
            Ok(MenuTouchAction::OpenDraftInSecondary(id.to_string()))
        }
        "ArmExitConfirm" => Ok(MenuTouchAction::ArmExitConfirm),
        "ConfirmExit" => Ok(MenuTouchAction::ConfirmExit),
        other => Err(format!("unknown MenuTouchAction: {other:?}")),
    }
}
