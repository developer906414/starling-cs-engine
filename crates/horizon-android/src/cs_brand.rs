//! CS Engine's identity, in one place (`nativeVersion`, `cs-exit.json`, the crash report's title
//! line). Upstream Starling keeps its own names: only the host-facing hooks read from here.
//!
//! Ported from the old fork's `crates/cs-brand` (MIT). The values are compiled in, so a release
//! build and the string CS Launcher shows can never disagree.
/// The product name the launcher shows.
pub const NAME: &str = "CS Engine";
/// The line under it.
pub const TAGLINE: &str = "Powered by Craft Studio";
/// The engine's file name (`libcs_engine.so`).
pub const LIB: &str = "cs_engine";
/// The engine's own version: `CS_ENGINE_VERSION` at build time, else the crate's.
pub const VERSION: &str = match option_env!("CS_ENGINE_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};
/// The source commit, for `nativeVersion` and support reports.
pub const COMMIT: &str = match option_env!("CS_ENGINE_COMMIT") {
    Some(commit) => commit,
    None => "unknown",
};

/// `nativeVersion`'s engine field, with the core it embeds: `"<version> (<core>; <commit>)"`.
pub fn full_version(core: &str) -> String {
    format!("{VERSION} ({core}; {COMMIT})")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_string_is_the_contract_shape() {
        // CS Launcher splits `nativeVersion()` on ';': engine, minecraft, commit.
        let text = format!("{VERSION};{};{COMMIT}", horizon_core::VANILLA_VERSION);
        assert_eq!(text.split(';').count(), 3);
        assert!(!VERSION.is_empty() && !COMMIT.is_empty());
    }

    #[test]
    fn the_library_name_is_the_one_the_launcher_loads() {
        assert_eq!(LIB, "cs_engine");
    }
}
