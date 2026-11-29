# Developer handoff — make Starling work exactly like the old CS Engine

Audience: a developer who has **only the source code** and was not part of the earlier work.
Goal: replace the old `libcs_engine.so` with a Starling-built engine **without changing how CS Launcher
works**. The launcher must still own accounts, downloads, controls, settings and the in-game menu;
the engine must be a headless host behind the existing `HorizonNative` JNI bridge.

---

## 1. The one sentence version

The old engine was not plain Horizon: it was a fork with a cargo feature **`cs-host`**. That feature
is the whole trick. Port `cs-host` from `JoooaoooDVD/cs-engine` into this Starling fork, keep the
**same library name, JNI class name, intent extra and JSON**, and the launcher needs no code changes
at all — only its download URL/SHA pin changes.

---

## 2. How the old system worked (read this first)

### 2.1 Repository and layer map

| Thing | Old engine | This repo (Starling) |
|---|---|---|
| Repo | `JoooaoooDVD/cs-engine`, branch `main` (upstream Horizon Android 0.7.7) | fork of `starling-client/starling`, branch `starling` (newer engine architecture) |
| Library | `libcs_engine.so` | currently `libhorizon_android.so` — **must be renamed to `cs_engine` for drop-in use** |
| JNI class | `com.craftstudio.cslauncher.engine.horizon.HorizonNative` | currently `io.github.juanluci.starling.StarlingActivity` — **must be replaced** |
| Launch | `cs_launch` JSON extra | currently `csl-launch.json` file / `GAME_HOME` extra |
| UI | fork's Rust launcher is bypassed | Starling's own Rust launcher/account/controls are shown — **must be bypassed** |

All reference files from the old fork are already imported here under `reference/cs-host/`:

- `cs_bridge.rs` (805 lines) — the host bridge.
- `CS-FORK-NOTES.md` — the contract in plain English.
- `CS-ENGINE-ROADMAP.md` — architecture, hook locations, risks.
- `android_main.rs` — shows exactly where the bypass is wired.
- `android_runtime.rs` — the host-event queue.
- `cs-engine.yml` — old CI (tests/clippy gate + published assets).
- `horizon-android-Cargo.toml` — the `cs-host` feature and library name.

### 2.2 The `cs-host` feature

`crates/horizon-android/Cargo.toml` (old fork):

- cargo feature `cs-host`;
- `[lib] name = "cs_engine"` so the APK carries `libcs_engine.so`;
- when `cs-host` is off, the library behaves exactly like upstream Horizon Android.

`crates/horizon-client/src/android_main.rs`:

```rust
#[cfg(feature = "cs-host")]
#[path = "android/cs_bridge.rs"]
mod cs_bridge;
...
if let Some(launch) = cs_bridge::launch_from_intent(&app) {
    cs_bridge::run(app, launch);      // host mode: straight into the game
    return;
}
// otherwise: upstream's own Rust launcher (not used by CS Launcher)
```

### 2.3 The launch request

`reference/cs-host/cs_bridge.rs`:

- `pub const INTENT_EXTRA: &str = "cs_launch";`
- `Launch` struct deserializes this JSON; fields:
  `home`, `cache`, `game_home`, `resources`, `engine_data`, `session_file`, `offline_name`,
  `server`, `renderer`, `extra_arguments`, `host_input`, `render_scale`, `skin`, `skin_model`, `cape`.
- `launch_from_intent(app)` reads the extra via the Android intent JNI.
- `run(app, launch)`:
  - creates `home` and `game_home`;
  - initializes diagnostics + secure store (Android Keystore);
  - stages `engine-data.zip` if newer;
  - writes/uses the Microsoft session file (0600) or offline name;
  - applies renderer and `render_scale`;
  - if `host_input` → `android_runtime::configure_host(true)`;
  - calls `Game::...` directly and **never shows the Rust launcher**;
  - on exit writes `cs-exit.json` so the launcher can show a report.

The launcher side that builds this JSON already exists and must stay unchanged:
`freecsl/app/src/main/kotlin/pro/cslauncher/app/engine/CsEngineLaunch.kt` (`CsEngineLaunchRequest`).

### 2.4 The JNI contract (keep these names exactly)

`freecsl/app/src/main/java/com/craftstudio/cslauncher/engine/horizon/HorizonNative.java` declares
18 `public static native` methods:

```
nativeInstall(String home, String cache, String engineData, InstallListener listener) : String?
nativeReady(String home) : boolean
nativeVersion() : String
nativeDiagnosticsSummary(String home) : String
nativeHostSkin(String skin, String model, String cape)
nativeHostKey(String token, boolean down)
nativeHostLook(double dx, double dy)
nativeHostCursor(double x, double y)
nativeHostButton(int button, boolean down)
nativeHostScroll(float x, float y)
nativeHostText(String text)
nativeHostReleaseAll()
nativeHostPoll() : int
nativeHostMic(short[] data, int count)
nativeHostMicState(int state)
nativeHostPublished() : String
nativeHostNotice() : String
nativeHostStatus() : String
nativeHostHotbarTap(double x, double y) : int
```

Corresponding exported symbols are
`Java_com_craftstudio_cslauncher_engine_horizon_HorizonNative_<method>`.
`nativeHostPoll()` returns a bitset: 1 pointer grabbed, 2 keyboard wanted, 4 skin dialog,
8 mic permission, 16 mic wanted.

### 2.5 Host input (why the controls feel like CS Launcher's)

Old `crates/horizon-client-render/src/android_runtime.rs` adds:

- `enum HostEvent { HotbarTap, Key, Look, Cursor, Button, Scroll, Text, ReleaseAll, Skin }`;
- static queue + `host_push`, `host_take`, `host_discard_input`;
- coalescing for `Look`/`Cursor`, stale-click drop (400 ms);
- `configure_host`, `host_mode`, `host_set_grab`/`host_grab`, `host_geometry`, stats,
  notices, status, published address, hotbar rect.

`Game::android_host_input()` drains `host_take()` **once per frame** and maps:

| Event | Engine effect |
|---|---|
| `Key { token, down }` | `TouchControls::host_key` → `android_custom_events` |
| `Look { dx, dy }` | `MouseLook::on_move` while captured |
| `Cursor { x, y }` | synthetic `WindowEvent::CursorMoved` |
| `Button { b, down }` | synthetic `WindowEvent::MouseInput` |
| `Scroll { x, y }` | synthetic `WindowEvent::MouseWheel` |
| `Text(s)` | `pad_osk_output(Output::Text)` |
| `ReleaseAll` | releases held keys/buttons |
| `HotbarTap` | selects the hotbar slot under that point |
| `Skin` | applies local skin/cape where no account/server texture wins |

With `host_input = true` the engine forces KeyboardMouse mode, ignores window touches and draws
**no touch HUD**. That is why the only visible controls are CS Launcher's own overlay.

### 2.6 Installation / downloads

`nativeInstall` wraps `official_install::install_with_progress`:

- callbacks `onProgress(stage, done, total)` on every stage change and **at least once/second**;
- stages: `Checking Minecraft version` → `Downloading game resources and sound` → `Unpacking verified files` →
  `Preparing worlds and registries` → `Downloading touch controls` → `Finishing installation`;
- `isCancelled()` polled every second; stops at the next stage boundary;
- returns `null` only after `ready()` passed; the **only** installed signal is `nativeReady(home) == true`;
- `engine-data.zip` + `BUILD.json` are packaged in the APK assets and staged into `home`.

Launcher side (unchanged): `CsEngineInstallService`, `CsEngineInstaller`, `app/src/main/assets/horizon/*`,
`tools/fetch_cs_engine.sh`, CI fetch step and APK assertions.

---

## 3. What to implement in THIS repo

### Step 1 — feature and identity (easy)

- Add `cs-host` feature to `crates/horizon-android/Cargo.toml`.
- When enabled, set `[lib] name = "cs_engine"` and include the bridge module:
  `#[cfg(feature = "cs-host")] #[path = "android/cs_bridge.rs"] mod cs_bridge;`
- Keep default upstream behaviour when the feature is off.

### Step 2 — port `cs_bridge.rs` (medium/large)

Copy `reference/cs-host/cs_bridge.rs` into
`crates/horizon-client/src/android/cs_bridge.rs` and replace old APIs with Starling equivalents:

| Old API | Starling equivalent / action |
|---|---|
| `crate::backend::initialize` | find current initializer in `crates/horizon-client/src/entry.rs` / `android.rs` |
| `crate::diagnostics::initialize` | `crates/horizon-client/src/diagnostics.rs`, `game/starling/diagnostics.rs` |
| `crate::secure_store::initialize` | current Keystore bridge in `android.rs` (`seal_secret` / `open_secret`) |
| `crate::APP` | `android::APP` (`OnceLock<AndroidApp>`) |
| `Game::android_host_input` | add the hook (step 3) |
| `official_install::install_with_progress` | `crates/horizon-prepare` / current install path; adapt progress |
| `horizon_client::android_runtime::{host_push, HostEvent}` | add them (step 3) |

Keep byte-for-byte: `INTENT_EXTRA`, `Launch` field names, JNI symbol names, exit file name.

Wire the bypass in Starling's start path:
`crates/horizon-client/src/android.rs::on_create` → `android_lib.rs::start(startup)` →
`entry::start(...)`. Insert the `launch_from_intent(&app)` check as early as the `AndroidApp`
is available, before `ha_launcher::start()` decides to show Starling's own launcher.

### Step 3 — host event queue + game loop hook (hardest part)

- Port the `HostEvent` section of `reference/cs-host/android_runtime.rs` into
  `crates/horizon-client-render/src/android_runtime.rs` (Starling's current file has only
  gamepad/keypad helpers — no host queue).
- Add `pub fn android_host_input(&mut self)` to `Game` in
  `crates/horizon-client/src/game.rs`; call it once per frame, next to the existing
  `WindowEvent::MouseInput / MouseWheel / CursorMoved / DeviceEvent::MouseMotion` handling
  (see `game.rs` around lines 9280–9950).
- Map `HostEvent` to Starling's current input APIs (`crates/horizon-client-input`,
  `game/interface`, mouse-look path). Preserve stale-click dropping and `host_discard_input()`
  while the loading screen is up.

### Step 4 — build and publish

- Build with the feature: `cargo ndk -t arm64-v8a --platform 26 build --profile quick -p horizon-android --features cs-host`.
- Extend `.github/workflows/build-engine.yml`:
  - `cargo test` + `cargo clippy` gate before publish;
  - produce `libcs_engine.so`, `assets/horizon/BUILD.json`, `engine-data.zip`, `LICENSE.txt`,
    `THIRD_PARTY_NOTICES.md`, `SHA256SUMS.txt`;
  - verify exports with `llvm-nm -D`: all 18 `Java_com_craftstudio_cslauncher_engine_horizon_HorizonNative_*`
    plus `ANativeActivity_onCreate`;
  - publish on tag `cs-engine-*`.

### Step 5 — one-line launcher change (after engine CI is green)

In `freecsl`, only `tools/fetch_cs_engine.sh` changes:

- `CS_ENGINE_REPO` default → `developer906414/starling-cs-engine`
- `CS_ENGINE_TAG` default → the new pinned tag (e.g. `cs-engine-1.0`)
- keep the same file names and SHA-256 verification.

Do **not** restore the Starling Java layer, `StarlingActivity`, `GameActivity`, providers,
`csl-launch.json`, or `StarlingLaunch.kt`. The launcher must keep `CsEngineGameActivity` +
`HorizonNative` + the old overlay/install/menu code.

---

## 4. Acceptance checklist

1. APK contains `lib/arm64-v8a/libcs_engine.so`, `assets/horizon/BUILD.json`, `assets/horizon/engine-data.zip`.
2. Profile creation shows the engine as supported; **Create** works.
3. **Play** goes straight into the game — no Starling launcher, no Starling account screen, no Starling controls.
4. Install/download progress appears in the launcher's Downloads screen; Cancel works.
5. CS logo floating button, CS control layout, gyro, in-game menu, screenshot, recording all work in-game.
6. Friends/Discord status, notices, skin & cape, report and mods work through the existing bridges.
7. `cs-exit.json` is written on exit and is readable by the report screen.
8. Pure `cargo test` + `clippy` pass on every push; release build is SHA-pinned.

## 5. Rules / gotchas

- Keep JNI package/class **exactly** `com.craftstudio.cslauncher.engine.horizon.HorizonNative`.
  If any symbol name changes, `HorizonNative.java` must change too — avoid it.
- Keep `host_input` semantics: no engine touch HUD, no window touches, KeyboardMouse forced.
- `nativeReady(home)` is the only "installed" signal; never substitute a file check in the launcher.
- Install progress needs the 1 s heartbeat or the launcher assumes the engine process died.
- Stale clicks (>400 ms) must be dropped, otherwise taps land on whatever screen appears later.
- Never ship Mojang assets; keep MIT + third-party notices; keep the non-affiliation notice.
- Feature must be **off by default** so normal Starling builds still work.
- All builds happen in GitHub Actions (Rust 1.90, cargo-ndk 3.5.4, NDK 28.2.13676358, JDK 25).
