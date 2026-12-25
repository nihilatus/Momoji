use std::env;

pub const ENV_HOME: &str = "MOMOJI_HOME";
pub const ENV_MANAGED_LAUNCHER: &str = "MOMOJI_MANAGED_LAUNCHER";
pub const ENV_PERF_DEBUG: &str = "MOMOJI_PERF_DEBUG";
pub const ENV_BT_DEBUG: &str = "MOMOJI_BT_DEBUG";
pub const ENV_BT_POWER_OFF_ON_SUSPEND: &str = "MOMOJI_BT_POWER_OFF_ON_SUSPEND";
pub const ENV_INPUT_DEBUG: &str = "MOMOJI_INPUT_DEBUG";
pub const ENV_TOUCH_DEV: &str = "MOMOJI_TOUCH_DEV";
pub const ENV_TOUCH_SWAP_XY: &str = "MOMOJI_TOUCH_SWAP_XY";
pub const ENV_TOUCH_MIRROR_X: &str = "MOMOJI_TOUCH_MIRROR_X";
pub const ENV_TOUCH_MIRROR_Y: &str = "MOMOJI_TOUCH_MIRROR_Y";
pub const ENV_BRIGHTNESS_PATH: &str = "MOMOJI_BRIGHTNESS_PATH";
pub const ENV_BRIGHTNESS_MAX: &str = "MOMOJI_BRIGHTNESS_MAX";
pub const ENV_BRIGHTNESS_INVERTED: &str = "MOMOJI_BRIGHTNESS_INVERTED";
pub const ENV_WARMTH_PATH: &str = "MOMOJI_WARMTH_PATH";
pub const ENV_WARMTH_MAX: &str = "MOMOJI_WARMTH_MAX";
pub const ENV_WARMTH_INVERTED: &str = "MOMOJI_WARMTH_INVERTED";
pub const ENV_REQUIRE_REAL_ASSETS: &str = "MOMOJI_REQUIRE_REAL_ASSETS";

/// Process-environment interface shared by the runtime, host tools, and tests.
/// Launcher-private shell variables deliberately do not belong in this list.
pub const ENV_VAR_REGISTRY: &[&str] = &[
    ENV_HOME,
    ENV_MANAGED_LAUNCHER,
    ENV_PERF_DEBUG,
    ENV_BT_DEBUG,
    ENV_BT_POWER_OFF_ON_SUSPEND,
    ENV_INPUT_DEBUG,
    ENV_TOUCH_DEV,
    ENV_TOUCH_SWAP_XY,
    ENV_TOUCH_MIRROR_X,
    ENV_TOUCH_MIRROR_Y,
    ENV_BRIGHTNESS_PATH,
    ENV_BRIGHTNESS_MAX,
    ENV_BRIGHTNESS_INVERTED,
    ENV_WARMTH_PATH,
    ENV_WARMTH_MAX,
    ENV_WARMTH_INVERTED,
    ENV_REQUIRE_REAL_ASSETS,
];

pub fn parse_bool_str(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

pub(super) fn parse_env_bool_value(key: &str, value: &str) -> Result<bool, String> {
    parse_bool_str(value).ok_or_else(|| {
        format!("invalid {key} value {value:?}; expected 1/0, true/false, yes/no, or on/off")
    })
}

/// Reads a boolean without conflating an unset variable with an invalid value.
pub fn env_bool_checked(key: &str) -> Result<Option<bool>, String> {
    match env::var(key) {
        Ok(value) => parse_env_bool_value(key, &value).map(Some),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => Err(format!(
            "{key} must be valid UTF-8 when set; expected 1/0, true/false, yes/no, or on/off"
        )),
    }
}

/// Reads an optional override. Invalid values warn before falling back to the
/// caller's default; use `env_bool_checked` when invalid input must be an error.
pub fn env_bool(key: &str) -> Option<bool> {
    match env_bool_checked(key) {
        Ok(value) => value,
        Err(error) => {
            eprintln!("[env] {error}; using the caller's default");
            None
        }
    }
}

pub fn env_flag_enabled(key: &str) -> bool {
    env_bool(key).unwrap_or(false)
}

pub fn env_bool_or(key: &str, default: bool) -> bool {
    env_bool(key).unwrap_or(default)
}

#[cfg(test)]
pub(super) fn real_assets_required_from_value(value: Option<&str>) -> Result<bool, String> {
    match value {
        None => Ok(true),
        Some(value) => parse_env_bool_value(ENV_REQUIRE_REAL_ASSETS, value)
            .map_err(|error| format!("{error} (unset defaults to required)")),
    }
}

/// Real-asset tests are strict by default. Setting the flag to false is an
/// explicit request for partial tests; an invalid value is never a skip opt-out.
#[cfg(test)]
pub(crate) fn real_assets_required_for_tests() -> bool {
    let result = match env::var(ENV_REQUIRE_REAL_ASSETS) {
        Ok(value) => real_assets_required_from_value(Some(&value)),
        Err(env::VarError::NotPresent) => real_assets_required_from_value(None),
        Err(env::VarError::NotUnicode(_)) => Err(format!(
            "{ENV_REQUIRE_REAL_ASSETS} must be valid UTF-8 when set; expected 1/0, true/false, yes/no, or on/off (unset defaults to required)"
        )),
    };
    match result {
        Ok(required) => required,
        Err(error) => panic!("{error}"),
    }
}
