//! The CS profile's own skin and cape (`nativeHostSkin`, and `launch.skin` / `skin_model` /
//! `cape`): the local player's texture where no account or server texture wins.
//!
//! Starling's account skins are per account (`accounts::{player_skin, reflect_cape}`,
//! `ha_launcher::skins`); a CS profile is not an account, so this is a small overlay of its own,
//! checked after the account's. Wired into the skin lookup in a later step
//! (`crate::android::cs_skins::current`); what is here is the storage + validation, which is
//! what both entry points need.
//!
//! Lives here rather than in horizon-android because the game's input path
//! (`game/starling/host_input.rs`, `HostEvent::Skin`) applies it; `cs_bridge` writes it from the
//! launch request and from `nativeHostSkin`.
//!
//! Not gated on `cs-host`: the game's input path compiles either way (`host_input.rs`), and the
//! store is inert state until `cs_bridge` writes it.

use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};

/// A skin or a cape the host chose: a PNG on disk, and the model for a skin.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Choice {
    /// The PNG's path; empty when the profile has none.
    pub path: String,
    /// `slim` (Alex) or `classic` (Steve); empty means the account's model, else classic.
    pub model: String,
}

static CURRENT: LazyLock<Mutex<(Choice, Choice)>> = LazyLock::new(Mutex::default);

fn lock() -> std::sync::MutexGuard<'static, (Choice, Choice)> {
    CURRENT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The CS profile's skin and cape, when it has them.
pub fn current() -> (Option<PathBuf>, Option<PathBuf>) {
    let (skin, cape) = lock().clone();
    (existing(&skin.path), existing(&cape.path))
}

fn existing(path: &str) -> Option<PathBuf> {
    if path.is_empty() {
        return None;
    }
    let path = PathBuf::from(path);
    path.is_file().then_some(path)
}

/// The model the CS skin is drawn with: `slim` when the host said so, else classic.
pub fn slim() -> bool {
    lock().0.model.eq_ignore_ascii_case("slim")
}

/// Applies the host's choice. A path that is missing or not a PNG is left out with one log line:
/// the profile keeps its account's textures rather than losing them to a bad path.
pub fn apply(skin: &str, model: &str, cape: &str) {
    let mut state = lock();
    let skin = checked(skin, "skin").unwrap_or_default();
    let cape = checked(cape, "cape").unwrap_or_default();
    let model = if skin.is_empty() {
        String::new()
    } else if model.eq_ignore_ascii_case("slim") {
        "slim".to_owned()
    } else {
        "classic".to_owned()
    };
    *state = (
        Choice { path: skin, model },
        Choice {
            path: cape,
            model: String::new(),
        },
    );
}

fn checked(path: &str, what: &str) -> Option<String> {
    if path.is_empty() {
        return None;
    }
    let file = Path::new(path);
    if !file.is_file() {
        log::warn!("CS {what} is not there: {path}");
        return None;
    }
    if file
        .extension()
        .is_none_or(|extension| !extension.eq_ignore_ascii_case("png"))
    {
        log::warn!("CS {what} is not a PNG: {path}");
        return None;
    }
    Some(path.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_file_is_left_out_and_the_account_keeps_its_texture() {
        apply("/nonexistent/skin.png", "slim", "");
        assert_eq!(current(), (None, None));
        assert!(!slim());
    }

    #[test]
    fn a_png_on_disk_is_taken_with_its_model() {
        let dir = std::env::temp_dir().join("cs-skins-test");
        std::fs::create_dir_all(&dir).unwrap();
        let skin = dir.join("skin.png");
        std::fs::write(&skin, b"\x89PNG\r\n").unwrap();
        apply(&skin.display().to_string(), "slim", "");
        assert_eq!(current().0.as_deref(), Some(skin.as_path()));
        assert!(slim());
        apply("", "", "");
        assert_eq!(current(), (None, None));
    }
}
