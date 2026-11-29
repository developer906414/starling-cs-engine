# Starling as the CS Launcher engine

This repository is an import of [starling-client/starling](https://github.com/starling-client/starling)
(`starling` branch). Upstream is kept as the `upstream` remote; all CS Launcher-specific work happens on
`starling` / `main` here.

## What is built here

`.github/workflows/build-engine.yml` builds **only** the native game library:

- crate: `crates/horizon-android` (`cdylib`, entry source `crates/horizon-client/src/android_lib.rs`)
- output: `libhorizon_android.so` for `arm64-v8a`
- profile: `quick` (Starling's iteration profile)
- entry points verified with `llvm-nm`: `android_main`, `starling_on_create`

The full Starling APK (Java launcher, resources, mod tooling) is upstream's job; CS Launcher only needs
this `.so` plus the prepared game resources.

## Why the old engine cannot simply be swapped

The old CS Engine (`libcs_engine.so`, from `JoooaoooDVD/cs-engine`) has a launcher-specific contract:

- 18 `Java_com_craftstudio_cslauncher_engine_horizon_HorizonNative_*` exports, including `nativeInstall`,
  `nativeReady`, `nativeHostKey/Look/Cursor/Button/Scroll/Text/Poll/Mic/Skin/Status/Notice/…`
- a `cs_launch` JSON request (`home`, `cache`, `game_home`, `resources`, `engine_data`, `session_file`,
  `renderer`, `host_input`, `render_scale`, `skin`, …)
- an install service and `assets/horizon/engine-data.zip`, `cs-ready.json`, `horizon-mods.txt`

Starling's library exports `android_main` / `starling_on_create` and only 5 Java bridge methods
(`onImeHeight`, `onSafeInsets`, `onStorage`, `onPointerCaptureLost`, `nativeDocumentResult`). It owns its
setup, accounts, touch controls and menu. Therefore the integration route chosen for CS Launcher is:

> **Starling `.so` + launcher rewrite** — replace CS Launcher's engine path with a Starling path;
> Starling provides the in-game UI and controls.

## Toolchain pins (from upstream `packaging/android/build_apk.py`)

- Rust 1.90 with `rust-src` and `aarch64-linux-android`
- `cargo-ndk` 3.5.4
- NDK `28.2.13676358`, build-tools `35.0.0`, platform 36
- JDK 25, Python 3.12
- `RUSTC_BOOTSTRAP=1`, `-Zbuild-std=std,panic_unwind`, `-Z has-thread-local=yes`
- page-size 16384 alignment and a SHA-1 BuildId

These are encoded in the workflow so a phone never has to run the build.

## Remaining work in the launcher repository

1. Replace the `HorizonNative` JNI binding / `:horizon` NativeActivity with a Starling NativeActivity
   (`android.app.lib_name=horizon_android`, `android.app.func_name=starling_on_create`).
2. Replace `CsEngineInstallService`/`CsEngineInstaller` and `assets/horizon/*` with Starling's setup flow
   (prepared resources are fetched by Starling itself; no `engine-data.zip`).
3. Point the "CS Engine" profile at the new engine, keeping old profiles readable (no data deletion).
4. Remove engine fetch/CI assertions from the launcher (`tools/fetch_cs_engine.sh`, `android.yml`).
5. Update docs, licences and credits (both projects are MIT; keep both notices).
