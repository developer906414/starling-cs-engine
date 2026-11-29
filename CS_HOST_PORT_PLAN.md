# Porting the old `cs-host` mode to Starling

## What the old engine actually did

The old CS Engine was **not plain Horizon**. It was `JoooaoooDVD/cs-engine`, a fork with a cargo
feature `cs-host` (see `reference/cs-host/CS-FORK-NOTES.md`). That is exactly why CS Launcher could
show its own account screen, its own download/install flow, its own controls and its own in-game menu:

1. CS Launcher started a `NativeActivity` with the string extra **`cs_launch`** (JSON).
   `android_main` handed it to `cs_bridge::run`, which bypassed the Rust launcher UI and went
   straight into the game.
2. The library exported **`Java_com_craftstudio_cslauncher_engine_horizon_HorizonNative_*`**
   (18 methods): install with progress callback, `nativeReady`, `nativeVersion`, and host input
   (`nativeHostKey/Look/Cursor/Button/Scroll/Text/ReleaseAll/Poll/Mic/Skin/Status/Notice/...`).
3. With `host_input = true` the engine forced KeyboardMouse input, ignored window touches, drew
   no touch HUD, and drained a queue of CS events once per frame (`Game::android_host_input`).
   So every button, gyro value and menu action came from CS Launcher's own overlay.
4. Installation was driven by CS Launcher's foreground service; the engine reported stage
   progress through `InstallListener.onProgress(stage, done, total)` with a 1 s heartbeat.
   The engine itself never showed its account panel or store.

Source of truth imported here for reference: `reference/cs-host/cs_bridge.rs` (805 lines),
the fork notes, roadmap, build workflow and `horizon-android/Cargo.toml`.

## Why the current integration is wrong for this requirement

Plain Starling has no `cs-host`: it has its own Rust launcher, its own account UI, its own touch
controls and only 5 Java bridge methods. Importing its whole Android layer (current `main` of
`freecsl`) therefore shows a **separate Starling screen** and uses Starling's account/controls —
exactly what the user does not want.

## Work required in this repo (engine side)

1. Add cargo feature `cs-host` to `crates/horizon-android/Cargo.toml`; include the new bridge module
   and keep the default upstream behaviour unchanged when the feature is off.
2. Port `reference/cs-host/cs_bridge.rs` to Starling's newer APIs:
   - `Launch` struct / `cs_launch` JSON (same field names, so CS Launcher's existing
     `CsEngineLaunchRequest` can be reused unchanged).
   - JNI exports for `com.craftstudio.cslauncher.engine.horizon.HorizonNative`.
   - `run()` bypass of `ha_launcher::start` when the extra is present.
   - Host input queue: map `HostEvent::{Key,Look,Cursor,Button,Scroll,Text,ReleaseAll}` to Starling's
     current input paths (`crates/horizon-client/src/android.rs`, `game/interface`, `client-input`).
   - Install API through Starling's `horizon_prepare` / `official_install` equivalent with the same
     progress callback contract (stage names + heartbeat + `isCancelled`).
3. Build with `--cs-host`; publish `libhorizon_android.so` (or rename to `libcs_engine.so` for
   drop-in compatibility) plus `BUILD.json` and `SHA256SUMS.txt` on a pinned release.
4. CI: `cargo test` + `clippy` gate before publish (as in `reference/cs-host/cs-engine.yml`).

## Work required in `freecsl` (launcher side)

The launcher-side code was deliberately left in the tree during the Starling switch:

- `HorizonNative.java` (JNI binding), `CsEngineInstallService`, `CsEngineInstaller`,
  `CsEngineGameActivity`, `CsEngineInputSink`, `CsEngineOverlayUi`, `CsEngineMic`, `CsEngineSkins`,
  `CsEngineMods`, `CsEngineReport`, `CsEngineScreens`.
- `CsEngineLaunch` / `CsEngineLaunchRequest` already build the exact `cs_launch` JSON.
- So the fix is to point Play back at `CsEngineGameActivity`, restore the engine asset fetch
  (`BUILD.json`, `engine-data.zip`) and the original manifest `lib_name`, then remove the imported
  Starling Android layer and the `cs_launch.json` hand-off stub.

After that, account, installs/downloads, controls and the in-game menu are all CS Launcher's again,
and the engine is a headless host — as in the old system.

## Order of work

1. Engine repo: port `cs-host` into Starling; CI green; publish pinned build. *(largest step)*
2. Launcher repo: switch back to host-mode engine binary + restore original engine activity path.
3. Device test: title→game directly, no Starling UI; CS controls, CS menu, CS account, install progress.
