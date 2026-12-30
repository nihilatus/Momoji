use crate::assets::AssetId;
use crate::ime::KkcDictionary;
use crate::render::SwashFontEngine;
use crate::sys_util;
use std::env;
use std::io;
use std::path::{Component, Path, PathBuf};

pub const DEFAULT_BASE_DIR: &str = super::board::KOBO_DEFAULT_BASE_DIR;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaseDirRequirement {
    DefaultAllowed,
    IsolatedWalProbe,
}

fn normalize_probe_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => normalized.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Normal(part) => normalized.push(part),
        }
    }
    normalized
}

pub(crate) fn resolve_base_dir_from_value_with_default(
    value: Option<&str>,
    requirement: BaseDirRequirement,
    default_base_dir: &str,
) -> Result<PathBuf, String> {
    let Some(value) = value else {
        return match requirement {
            BaseDirRequirement::DefaultAllowed => Ok(PathBuf::from(default_base_dir)),
            BaseDirRequirement::IsolatedWalProbe => Err(format!(
                "--probe-wal requires {} to name an isolated absolute directory; refusing the production default {}",
                sys_util::ENV_HOME,
                default_base_dir
            )),
        };
    };
    if value.trim().is_empty() {
        return Err(format!(
            "{} is set but empty; refusing to fall back to {}",
            sys_util::ENV_HOME,
            default_base_dir
        ));
    }

    let path = PathBuf::from(value);
    if requirement == BaseDirRequirement::DefaultAllowed {
        return Ok(path);
    }
    if !path.is_absolute() {
        return Err(format!(
            "--probe-wal requires an absolute {}; got {value:?}",
            sys_util::ENV_HOME
        ));
    }
    let normalized = normalize_probe_path(&path);
    if normalized == Path::new("/") {
        return Err(format!(
            "--probe-wal refuses the filesystem root as {}",
            sys_util::ENV_HOME
        ));
    }
    if normalized.starts_with(default_base_dir) {
        return Err(format!(
            "--probe-wal refuses the production {} or one of its descendants: {}",
            sys_util::ENV_HOME,
            normalized.display()
        ));
    }
    Ok(normalized)
}

#[cfg(test)]
pub(crate) fn resolve_base_dir_from_value(
    value: Option<&str>,
    requirement: BaseDirRequirement,
) -> Result<PathBuf, String> {
    resolve_base_dir_from_value_with_default(value, requirement, DEFAULT_BASE_DIR)
}

fn resolve_base_dir_with_default(
    requirement: BaseDirRequirement,
    default_base_dir: &str,
) -> Result<PathBuf, String> {
    match env::var(sys_util::ENV_HOME) {
        Ok(value) => {
            resolve_base_dir_from_value_with_default(Some(&value), requirement, default_base_dir)
        }
        Err(env::VarError::NotPresent) => {
            resolve_base_dir_from_value_with_default(None, requirement, default_base_dir)
        }
        Err(env::VarError::NotUnicode(_)) => Err(format!(
            "{} must be valid UTF-8 when set",
            sys_util::ENV_HOME
        )),
    }
}

pub fn base_dir_or_exit_with_default(
    requirement: BaseDirRequirement,
    default_base_dir: &str,
) -> PathBuf {
    resolve_base_dir_with_default(requirement, default_base_dir).unwrap_or_else(|error| {
        eprintln!("[env] {error}");
        std::process::exit(1);
    })
}

pub fn base_dir_or_exit(requirement: BaseDirRequirement) -> PathBuf {
    base_dir_or_exit_with_default(requirement, DEFAULT_BASE_DIR)
}

pub fn load_dictionary(base_dir: &Path) -> io::Result<Box<dyn KkcDictionary + Send + Sync>> {
    crate::ime::load_dictionary(base_dir)
}

pub fn exit_missing_required_asset(error: &io::Error) -> ! {
    eprintln!("[assets] Cannot start Momoji: {error}");
    eprintln!("[assets] Install the full momoji-release package; no asset fallback is allowed");
    std::process::exit(1);
}

/// Validates production assets without opening fbdev, input devices, D-Bus, or
/// any persistent user-data files. NickelMenu runs this before terminating Nickel.
#[deny(clippy::wildcard_enum_match_arm)]
pub fn validate_required_assets(base_dir: &Path) -> io::Result<()> {
    let mut ime_ok = false;
    for id in AssetId::ALL.into_iter().filter(|id| id.spec().required) {
        match id {
            AssetId::FontMincho | AssetId::FontGothic | AssetId::FontKyokasho => {
                SwashFontEngine::validate_font_file(&id.path_under_base(base_dir))?;
            }
            AssetId::MozcDict | AssetId::MozcConn if !ime_ok => {
                crate::ime::validate_required_assets(base_dir)?;
                ime_ok = true;
            }
            AssetId::MozcDict | AssetId::MozcConn | AssetId::LexiconDict | AssetId::ZhuyinIndex => {
            }
        }
    }
    Ok(())
}
