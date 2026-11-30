//! CS Launcher host mode (cargo feature `cs-host`): the game behind `HorizonNative`, with none
//! of Starling's own screens.
//!
//! CS Launcher embeds `libcs_engine.so` and drives it from its own UI: Starling's launcher,
//! account screen, setup flow and touch controls are never shown. Two entry points exist:
//!
//! * **Play.** CS starts the activity with the string extra [`INTENT_EXTRA`] (JSON, [`Launch`]).
//!   `android_main` (`android_lib.rs`) hands it to [`run`], which prepares the process exactly as
//!   Starling's `android::main` does for a game start and then loads the engine: the game is the
//!   only thing that runs. Leaving the game writes `cs-exit.json` and ends the process.
//! * **Install.** CS calls [`Java_..._nativeInstall`] from a foreground service (no window). It
//!   drives Starling's two-phase download + on-device prepare and reports the contract's six
//!   stages back to Java, with the 1 s heartbeat and `isCancelled`.
//!
//! Everything else (renderer, input, diagnostics, gameplay) is Starling's own code. The names in
//! [`CONTRACT`] may not change: `HorizonNative.java` and `CsEngineLaunch.kt` in the launcher are
//! written against them, and the launcher is not being modified.
//!
//! Ported from the old CS Engine fork (`JoooaoooDVD/cs-engine`,
//! `crates/horizon-client/src/android/cs_bridge.rs`, MIT, Copyright (c) 2026 Ludovic Marie and the
//! Horizon contributors). What changed is only where each step lives in Starling.
#![cfg(all(target_os = "android", feature = "cs-host"))]

use jni::{
    JNIEnv, JavaVM,
    objects::{JClass, JObject, JString, JValue},
    sys::{jboolean, jint, jstring},
};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use winit::platform::android::activity::AndroidApp;

/// Intent extra carrying the launch request. **Contract.**
pub const INTENT_EXTRA: &str = "cs_launch";
/// Written in `home` when the game ends; CS reads it after the activity finishes. **Contract.**
const EXIT_FILE: &str = "cs-exit.json";

/// Index of the fields the launcher fills, for the record:
/// `home cache game_home resources engine_data session_file offline_name server renderer
///  extra_arguments host_input render_scale skin skin_model cape`.
///
/// The launch request CS Launcher serialises into the `cs_launch` extra. Paths are absolute;
/// missing optional fields take Starling's defaults. **Field names are contract.**
#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub struct Launch {
    /// Engine home: `engine-data.zip`, prepared resources, logs, diagnostics.
    pub home: String,
    /// Download / shader cache directory (`Context.getCacheDir()` or a sub-folder).
    pub cache: String,
    /// Game folder of the CS profile: saves, options.txt, resourcepacks, shaderpacks, mods.
    pub game_home: String,
    /// Prepared resources; defaults to `<game_home>/resources` (where the preparer publishes).
    pub resources: String,
    /// Path of the `engine-data.zip` shipped with the engine (copied into `home` when different).
    pub engine_data: String,
    /// Session file written by CS (Launch API format, mode 0600). Empty for offline play.
    pub session_file: String,
    /// Offline player name when no session file is given.
    pub offline_name: String,
    /// `host[:port]` to join at start.
    pub server: String,
    /// `vulkan`, `vulkan-compatibility` (default) or `opengl`. Empty keeps the profile's choice.
    pub renderer: String,
    /// Extra `horizon-client` options (`--render-distance 8`, `--quickPlaySingleplayer World`).
    pub extra_arguments: Vec<String>,
    /// CS Launcher's own touch controls drive the game: the engine draws no touch overlay and
    /// ignores window touches.
    pub host_input: bool,
    /// Resolution scale in percent (25–100); 0 keeps the value in `horizon-graphics.txt`.
    pub render_scale: u32,
    /// Local skin PNG (64x64 or 64x32) where no account or server texture applies.
    pub skin: String,
    /// `slim` (Alex) or `classic` (Steve) for `skin`.
    pub skin_model: String,
    /// Local cape PNG (64x32 or 22x17) where the profile has none.
    pub cape: String,
}

impl Launch {
    fn home(&self) -> PathBuf {
        PathBuf::from(&self.home)
    }

    fn game_home(&self) -> PathBuf {
        PathBuf::from(&self.game_home)
    }

    /// Where the prepared game files are: `resources` when the launcher named it, else the
    /// `<game_home>/resources` folder the on-device preparer publishes
    /// (`preparer_install.rs::activate`).
    fn resources(&self) -> PathBuf {
        if self.resources.is_empty() {
            self.game_home().join("resources")
        } else {
            PathBuf::from(&self.resources)
        }
    }

    /// The graphics API this profile asks for, as Starling's `HORIZON_GRAPHICS_API` name
    /// (`graphics::GraphicsApi::with_env`). `None` keeps the profile's `options.txt` choice.
    fn graphics_api(&self) -> Option<&'static str> {
        match self.renderer.as_str() {
            // GPU batching is Starling's Vulkan path; compatibility is Vulkan without it.
            "vulkan" | "vulkan-compatibility" => Some("vulkan"),
            "opengl" => Some("opengl"),
            _ => None,
        }
    }
}

/// Reads the `cs_launch` intent extra of the hosting activity, if CS started it.
pub fn launch_from_intent(app: &AndroidApp) -> Option<Launch> {
    let json = intent_extra(app, INTENT_EXTRA)?;
    match serde_json::from_str::<Launch>(&json) {
        Ok(launch) if !launch.home.is_empty() && !launch.game_home.is_empty() => Some(launch),
        Ok(_) => {
            log::error!("cs_launch: home and game_home are required");
            None
        }
        Err(error) => {
            log::error!("cs_launch: invalid JSON: {error}");
            None
        }
    }
}

fn intent_extra(app: &AndroidApp, key: &str) -> Option<String> {
    // SAFETY: the VM and the activity are NativeActivity's, alive as long as the process.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }.ok()?;
    let mut env = vm.attach_current_thread().ok()?;
    let result = env.with_local_frame(16, |env| -> jni::errors::Result<Option<String>> {
        let activity = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
        let intent = env
            .call_method(&activity, "getIntent", "()Landroid/content/Intent;", &[])?
            .l()?;
        if intent.is_null() {
            return Ok(None);
        }
        let name = env.new_string(key)?;
        let value = env
            .call_method(
                &intent,
                "getStringExtra",
                "(Ljava/lang/String;)Ljava/lang/String;",
                &[JValue::Object(&name)],
            )?
            .l()?;
        if value.is_null() {
            return Ok(None);
        }
        let text: String = env.get_string(&JString::from(value))?.into();
        Ok(Some(text))
    });
    match result {
        Ok(value) => value,
        Err(error) => {
            let _ = env.exception_clear();
            log::warn!("cs_launch intent: {error}");
            None
        }
    }
}

/// Copies the engine's own files into `home` when missing or different in size (the launcher
/// ships them in its APK: `engine-data.zip`, which `preparer` reads before the APK's assets).
fn stage_engine_data(source: &str, home: &Path) -> std::io::Result<()> {
    if source.is_empty() {
        return Ok(());
    }
    let source = Path::new(source);
    let target = home.join("engine-data.zip");
    let same = match (std::fs::metadata(source), std::fs::metadata(&target)) {
        (Ok(a), Ok(b)) => a.len() == b.len(),
        _ => false,
    };
    if same {
        return Ok(());
    }
    std::fs::create_dir_all(home)?;
    let partial = home.join("engine-data.partial");
    std::fs::copy(source, &partial)?;
    std::fs::rename(partial, target)
}

/// A short, stable folder name for a profile's overlay cache (FNV-1a of its path).
fn overlay_key(game_home: &Path) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in game_home.to_string_lossy().bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    let name = game_home
        .file_name()
        .map(|n| {
            n.to_string_lossy()
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .take(24)
                .collect::<String>()
        })
        .unwrap_or_default();
    format!("{name}-{hash:016x}")
}

/// `cs-exit.json`: the report CS shows after the game ends. **Shape is contract.**
fn write_exit(home: &Path, error: Option<&str>) {
    let (pushed, processed) = horizon_client_render::android_runtime::host::host_stats();
    let geometry = horizon_client_render::android_runtime::host::host_geometry().map(|g| {
        serde_json::json!({
            "window": g.window, "render": g.render, "origin": g.origin, "scale": g.scale,
        })
    });
    let body = serde_json::json!({
        "ok": error.is_none(),
        "error": error,
        "engine": crate::cs_brand::VERSION,
        "cs_engine": crate::cs_brand::full_version(crate::cs_brand::VERSION),
        "minecraft": horizon_core::VANILLA_VERSION,
        "host_input": { "pushed": pushed, "processed": processed, "geometry": geometry },
    });
    let _ = std::fs::write(home.join(EXIT_FILE), body.to_string());
}

/// Whether the game's files are complete: the prepared resources' manifest, and the official
/// files they were made from. This is the question the *game* answers when it starts, so a Play
/// that passes here never falls back to Starling's setup screen.
pub fn ready(home: &Path, game_home: &Path) -> bool {
    game_home.join("resources/horizon-resources.json").is_file()
        && horizon_client::accounts::files() == horizon_client::accounts::Files::Ready
        && !home.as_os_str().is_empty()
}

/// Runs the game for a CS launch request. Never returns: the process exits like `android_main`.
pub fn run(app: AndroidApp, launch: Launch) {
    let home = launch.home();
    let game_home = launch.game_home();
    let private = app
        .internal_data_path()
        .unwrap_or_else(|| PathBuf::from("/data/local/tmp/cs-engine"));
    let _ = std::fs::create_dir_all(&private);
    if let Err(error) =
        std::fs::create_dir_all(&home).and_then(|()| std::fs::create_dir_all(&game_home))
    {
        log::error!("Cannot create {}: {error}", home.display());
        write_exit(&home, Some(&error.to_string()));
        std::process::exit(2);
    }

    // 1. The folders Starling reads: `HORIZON_HOME` is the engine home, `HORIZON_PRIVATE` the
    //    app's own files. There is no StarlingActivity.onStorage, so the profile folder is the
    //    game folder: no shared-storage folder, no gallery hiding.
    let cache = if launch.cache.is_empty() {
        private.join("cache")
    } else {
        PathBuf::from(&launch.cache)
    };
    let _ = std::fs::create_dir_all(&cache);
    // SAFETY: no other thread of ours runs yet; the game reads these from its threads afterwards.
    unsafe {
        std::env::set_var("HORIZON_HOME", &home);
        std::env::set_var("HORIZON_PRIVATE", &private);
        // Starling is not Horizon: no live-count ping, no Discord (as `android::main` sets them).
        std::env::set_var("HORIZON_TELEMETRY_URL", "off");
        std::env::set_var("HORIZON_NO_DISCORD", "1");
        if let Some(api) = launch.graphics_api() {
            std::env::set_var("HORIZON_GRAPHICS_API", api);
        }
    }
    if let Err(error) = std::env::set_current_dir(&home) {
        log::error!("Cannot enter {}: {error}", home.display());
        write_exit(&home, Some(&error.to_string()));
        std::process::exit(2);
    }

    // 2. The engine's own folders, which the host names: caches, and the profile's overlay roots
    //    (resource packs, content mods need symlinks, which FUSE storage on the SD card refuses).
    horizon_client_render::android_runtime::host::configure_cache_dir(cache.clone());
    let overlay = home.join("overlay").join(overlay_key(&game_home));
    let _ = std::fs::create_dir_all(&overlay);
    horizon_client_render::android_runtime::host::configure_overlay_dir(overlay);

    // 3. Host input before anything reads the input mode: no touch HUD, no window touches,
    //    keyboard + mouse semantics (a cursor in menus, a captured look in the world).
    if launch.host_input {
        horizon_client::android::set_host_mode();
        horizon_client_render::android_runtime::configure_input(
            horizon_client_render::android_gamepad::InputMode::KeyboardMouse,
        );
        horizon_client_render::android_runtime::host::configure_host(true);
        // CS's activity owns the clipboard: the engine's own (a text field in chat, a sign)
        // uses an empty one until the host forwards text through `nativeHostText`.
        horizon_client::clipboard::set_platform((|| None, |_| false));
    }

    // 4. Ready? The contract's only installed signal is `nativeReady`; refuse early and say so.
    if !ready(&home, &game_home) {
        log::error!("Horizon (CS host): the game files are not installed");
        write_exit(
            &home,
            Some("Horizon engine is not installed. Install it from CS Launcher first."),
        );
        std::process::exit(2);
    }

    // 5. The skin the profile chose, the session, the name, the server, the extra arguments.
    horizon_client::android::cs_skins::apply(&launch.skin, &launch.skin_model, &launch.cape);
    if let Err(error) = stage_engine_data(&launch.engine_data, &home) {
        log::error!("Cannot stage engine data: {error}");
    }
    match std::fs::write(
        private.join("horizon-args.txt"),
        arguments(&launch, &home, &game_home).join("\n"),
    ) {
        Ok(()) => {}
        Err(error) => log::error!("Cannot write the game's arguments: {error}"),
    }
    // `entry::prepare` reads the command line through `android::args()` (empty for a process
    // `android::main` did not start). Hand it ours, once.
    horizon_client::android::set_args(arguments(&launch, &home, &game_home));
    write_render_scale(&game_home, launch.render_scale);

    // 6. The engine, exactly as `android::main` starts a game: the platform hooks, the seal and
    //    the mod platform socket, the native mod libraries, then `entry`.
    //    `android::main` is bypassed on purpose (it would run Starling's launcher); the folders
    //    and the environment it sets are set above, and `entry::prepare` reads the arguments from
    //    `horizon-args.txt` through `android::args`, which is empty here, so they are read from
    //    the file directly below.
    horizon_client::platform::set(horizon_client::android::cs_platform_hooks());
    let _ = &app;
    horizon_client::android::set_launcher_home(home.clone());
    if let Err(error) = horizon_client::diagnostics::initialize(
        &private,
        serde_json::json!({ "host": "cs-launcher", "profile": launch.game_home }),
    ) {
        log::warn!("Cannot initialize diagnostics: {error}");
    }
    horizon_client::crash::install(home.clone(), "client");
    let _ = std::fs::remove_file(home.join("android-error.txt"));
    let _ = std::fs::remove_file(home.join(EXIT_FILE));

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if let Err(error) = (crate::install_platform)() {
            panic!("Horizon: {error}");
        }
        let (entries, slots, native) = crate::native_libraries();
        let startup = horizon_client::entry::prepare();
        horizon_client::entry::start(
            native,
            move |native, launch| horizon_mod_host::load_code(entries, &slots, native, launch),
            horizon_mod_host::code_runtime(),
            startup,
        );
    }));

    match result {
        Ok(()) => write_exit(&home, None),
        Err(payload) => {
            let message = payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                .or_else(|| std::fs::read_to_string(home.join("android-error.txt")).ok())
                .unwrap_or_else(|| "the engine stopped".into());
            write_exit(&home, Some(&message));
        }
    }
    // The activity is CS's: finish nothing, end the process as `finish_and_exit` does.
    horizon_client_render::logging::flush();
    // SAFETY: ends the process at once, so winit's one event loop per process is not reused.
    unsafe { _exit(0) }
}

unsafe extern "C" {
    fn _exit(code: i32) -> !;
}

/// The command line the game would get from `android::main`: `--resources` first, then the
/// profile's own arguments, one per line of `horizon-args.txt`.
fn arguments(launch: &Launch, home: &Path, game_home: &Path) -> Vec<String> {
    let mut args = vec![
        "--resources".to_owned(),
        launch.resources().display().to_string(),
        "--game-dir".to_owned(),
        game_home.display().to_string(),
    ];
    if !launch.session_file.is_empty() {
        args.push("--session-file".to_owned());
        args.push(launch.session_file.clone());
    }
    if !launch.offline_name.is_empty() {
        args.push("--name".to_owned());
        args.push(launch.offline_name.clone());
    }
    if !launch.server.is_empty() {
        args.push("--server".to_owned());
        args.push(launch.server.clone());
    }
    args.extend(launch.extra_arguments.iter().cloned());
    // `home` is the engine's; the log and crash reports follow `HORIZON_HOME`, already set.
    let _ = home;
    args
}

/// `render_scale` (25–100) as the profile's `resolutionScale` in `horizon-graphics.txt`, which the
/// game reads at start (`graphics::Graphics`). Only when the profile asked for one.
fn write_render_scale(game_home: &Path, percent: u32) {
    if percent == 0 {
        return;
    }
    let percent = percent.clamp(25, 100);
    let path = game_home.join(horizon_client_render::graphics::FILE);
    let _ = std::fs::create_dir_all(game_home);
    let mut graphics = horizon_client_render::graphics::Graphics::load(game_home);
    if graphics.resolution_scale == percent {
        return;
    }
    graphics.resolution_scale = percent;
    graphics.save(game_home);
    let _ = path;
}

// ---------------------------------------------------------------------------
// JNI: install / query without a window (called from a CS foreground service)
// ---------------------------------------------------------------------------

fn jstring_arg(env: &mut JNIEnv<'_>, value: &JString<'_>) -> String {
    if value.is_null() {
        return String::new();
    }
    env.get_string(value).map(Into::into).unwrap_or_default()
}

fn jstring_result(env: &mut JNIEnv<'_>, text: Option<String>) -> jstring {
    match text {
        Some(text) => env
            .new_string(text)
            .map(|s| s.into_raw())
            .unwrap_or(std::ptr::null_mut()),
        None => std::ptr::null_mut(),
    }
}

// The install service has no NativeActivity, so android.rs's platform hooks are never set there.
// The InstallListener is itself an Android Context (CsEngineInstallService extends Service): keep a
// global ref to it and answer the two hooks the on-device preparer needs from that Context.
static HEADLESS_VM: OnceLock<JavaVM> = OnceLock::new();
static HEADLESS_CONTEXT: OnceLock<jni::objects::GlobalRef> = OnceLock::new();

fn install_headless_hooks(env: &mut JNIEnv<'_>, context: &JObject<'_>) {
    if let Ok(vm) = env.get_java_vm() {
        let _ = HEADLESS_VM.set(vm);
    }
    if let Ok(global) = env.new_global_ref(context) {
        let _ = HEADLESS_CONTEXT.set(global);
    }
    let _ = horizon_client::platform::set(horizon_client::platform::Hooks {
        open_folder: |_| false,
        pick_file: || false,
        clipboard_get: || None,
        clipboard_set: |_| false,
        open_link: |_| false,
        seal: |_| None,
        open: |_| None,
        library_dir: headless_library_dir,
        asset: headless_asset,
        keep_working: |_, _, _| {},
    });
}

fn with_headless_env<T>(f: impl for<'local> FnOnce(&mut JNIEnv<'local>) -> Option<T>) -> Option<T> {
    let vm = HEADLESS_VM.get()?;
    let mut env = vm.attach_current_thread().ok()?;
    f(&mut env)
}

fn headless_library_dir() -> Option<PathBuf> {
    with_headless_env(|env| {
        let context = HEADLESS_CONTEXT.get()?.as_obj();
        let info = env
            .call_method(
                context,
                "getApplicationInfo",
                "()Landroid/content/pm/ApplicationInfo;",
                &[],
            )
            .ok()?
            .l()
            .ok()?;
        let dir = env
            .get_field(&info, "nativeLibraryDir", "Ljava/lang/String;")
            .ok()?
            .l()
            .ok()?;
        Some(PathBuf::from(String::from(
            env.get_string(&dir.into()).ok()?,
        )))
    })
}

fn headless_asset(name: &str) -> Option<Vec<u8>> {
    with_headless_env(|env| {
        let context = HEADLESS_CONTEXT.get()?.as_obj();
        let assets = env
            .call_method(
                context,
                "getAssets",
                "()Landroid/content/res/AssetManager;",
                &[],
            )
            .ok()?
            .l()
            .ok()?;
        let name = env.new_string(name).ok()?;
        let stream = env
            .call_method(
                &assets,
                "open",
                "(Ljava/lang/String;)Ljava/io/InputStream;",
                &[JValue::Object(&name.into())],
            )
            .ok()?
            .l()
            .ok()?;
        let mut out = Vec::new();
        loop {
            let buf = env.byte_array_from_slice(&[0u8; 8192]).ok()?;
            // Borrow the array for JValue; `into()` would move it and we still need it below.
            let array = unsafe { JObject::from_raw(buf.as_raw()) };
            let read = env
                .call_method(&stream, "read", "([B)I", &[JValue::Object(&array)])
                .ok()?
                .i()
                .ok()?;
            if read <= 0 {
                break;
            }
            let bytes = env.convert_byte_array(&buf).ok()?;
            out.extend_from_slice(&bytes[..read as usize]);
        }
        Some(out)
    })
}

/// `String nativeInstall(String home, String cache, String engineData, InstallListener listener)`
///
/// Returns `null` on success, otherwise the error text. `listener.onProgress(String stage, long
/// done, long total)` is called on this thread for every change and **at least once a second**;
/// `listener.isCancelled()` is polled every second and stops the installer at the next stage.
/// The stages are the contract's six, in order:
/// `Checking Minecraft version` → `Downloading game resources and sound` →
/// `Unpacking verified files` → `Preparing worlds and registries` →
/// `Downloading touch controls` → `Finishing installation`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_craftstudio_cslauncher_engine_horizon_HorizonNative_nativeInstall<
    'l,
>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    home: JString<'l>,
    cache: JString<'l>,
    engine_data: JString<'l>,
    listener: JObject<'l>,
) -> jstring {
    let home = PathBuf::from(jstring_arg(&mut env, &home));
    let cache = PathBuf::from(jstring_arg(&mut env, &cache));
    let engine_data = jstring_arg(&mut env, &engine_data);
    if home.as_os_str().is_empty() || cache.as_os_str().is_empty() {
        return jstring_result(&mut env, Some("home and cache are required".into()));
    }
    if let Err(error) =
        std::fs::create_dir_all(&home).and_then(|()| std::fs::create_dir_all(&cache))
    {
        return jstring_result(
            &mut env,
            Some(format!("Cannot create engine folders: {error}")),
        );
    }
    // The service is a Context: install the platform hooks the on-device preparer needs.
    install_headless_hooks(&mut env, &listener);
    if let Err(error) = stage_engine_data(&engine_data, &home) {
        return jstring_result(&mut env, Some(format!("Cannot stage engine data: {error}")));
    }
    unsafe {
        std::env::set_var("HORIZON_PRIVATE", &home);
        std::env::set_var("HORIZON_HOME", &home);
    }
    horizon_client_render::android_runtime::host::configure_cache_dir(cache.clone());

    let report = |env: &mut JNIEnv<'l>, stage: &str, done: u64, total: u64| {
        if listener.is_null() {
            return;
        }
        let _ = env.with_local_frame(8, |env| -> jni::errors::Result<()> {
            let text = env.new_string(stage)?;
            env.call_method(
                &listener,
                "onProgress",
                "(Ljava/lang/String;JJ)V",
                &[
                    JValue::Object(&text),
                    JValue::Long(done as i64),
                    JValue::Long(total as i64),
                ],
            )?;
            Ok(())
        });
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
    };
    let cancelled = |env: &mut JNIEnv<'l>| {
        if listener.is_null() {
            return false;
        }
        let result = env
            .call_method(&listener, "isCancelled", "()Z", &[])
            .and_then(|v| v.z())
            .unwrap_or(false);
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
        result
    };

    // Starling prepares the game in two phases on its own threads, and this one loop follows
    // them: the official files (`accounts`: they need the profile's sign-in, so the launcher
    // starts the download after `nativeInstall` too, and a second call picks up where that left
    // off), then `preparer` over them.
    if !matches!(
        horizon_client::accounts::files(),
        horizon_client::accounts::Files::Checking
            | horizon_client::accounts::Files::Downloading(_)
            | horizon_client::accounts::Files::Ready
    ) {
        horizon_client::accounts::download_files();
    }
    let started = std::time::Instant::now();
    let mut last = (String::new(), 0u64, 0u64);
    let mut last_report = std::time::Instant::now();
    let mut preparing = false;
    loop {
        if cancelled(&mut env) {
            horizon_client::accounts::cancel_download();
            // The contract's error text, exactly.
            return jstring_result(&mut env, Some("Installation cancelled".into()));
        }
        let (stage, done, total) = install_progress();
        // The files are down: hand them to the preparer, once, as Starling's setup screen does.
        if !preparing
            && stage == UNPACKING
            && horizon_client::accounts::files() == horizon_client::accounts::Files::Ready
        {
            preparing = true;
            horizon_client::preparer::start(home.join("resources"));
        }
        if stage != last.0 || done != last.1 || total != last.2 {
            last = (stage.clone(), done, total);
            last_report = std::time::Instant::now();
            report(&mut env, &stage, done, total);
        } else if last_report.elapsed() >= std::time::Duration::from_secs(1) {
            // Heartbeat: a silent stage (unpacking, world data) still proves the installer lives.
            last_report = std::time::Instant::now();
            report(&mut env, &last.0, last.1, last.2);
        }
        if stage == FINISHING && ready(&home, &home) {
            return jstring_result(&mut env, None);
        }
        if let Some(error) = install_failure() {
            return jstring_result(&mut env, Some(error));
        }
        if started.elapsed() > std::time::Duration::from_secs(60 * 60) {
            return jstring_result(
                &mut env,
                Some("Installation timed out after an hour".into()),
            );
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

const CHECKING: &str = "Checking Minecraft version";
const DOWNLOADING: &str = "Downloading game resources and sound";
const UNPACKING: &str = "Unpacking verified files";
const PREPARING: &str = "Preparing worlds and registries";
const CONTROLS: &str = "Downloading touch controls";
const FINISHING: &str = "Finishing installation";

/// Starling's two installers, translated into the contract's six stages. `done`/`total` are bytes
/// for the download and files for the rest, as the launcher's progress bar expects.
fn install_progress() -> (String, u64, u64) {
    use horizon_client::accounts::{self, Files};
    use horizon_client::preparer::{self, Stage};
    match preparer::stage() {
        Stage::Idle => match accounts::files() {
            Files::Missing => (CHECKING.into(), 0, 0),
            Files::Checking => (CHECKING.into(), 0, 0),
            Files::Downloading(progress) => {
                (DOWNLOADING.into(), progress.bytes, progress.bytes_total)
            }
            Files::Ready => (UNPACKING.into(), 0, 0),
            Files::Failed(error) => (CHECKING.into(), 0, 0).with_failure(error),
        },
        Stage::Java(done, total, _) => (UNPACKING.into(), done, total),
        Stage::Unpacking => (UNPACKING.into(), 0, 0),
        Stage::Preparing(line) => {
            let stage = match line.as_str() {
                l if l.starts_with("Control textures") => CONTROLS,
                l if l.starts_with("Starting Java") => UNPACKING,
                _ => PREPARING,
            };
            (stage.into(), 0, 0)
        }
        Stage::Done => (FINISHING.into(), 1, 1),
        Stage::Failed(error) => (FINISHING.into(), 0, 0).with_failure(error),
    }
}

/// One error, kept for the loop's next tick (`install_failure`).
static INSTALL_FAILURE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

trait WithFailure {
    fn with_failure(self, error: String) -> Self;
}

impl WithFailure for (String, u64, u64) {
    fn with_failure(self, error: String) -> Self {
        *INSTALL_FAILURE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(error);
        self
    }
}

fn install_failure() -> Option<String> {
    INSTALL_FAILURE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
}

/// `boolean nativeReady(String home)` — the prepared resources and their files are complete.
/// **The only installed signal.**
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_craftstudio_cslauncher_engine_horizon_HorizonNative_nativeReady<
    'l,
>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    home: JString<'l>,
) -> jboolean {
    let home = PathBuf::from(jstring_arg(&mut env, &home));
    u8::from(ready(&home, &home))
}

/// `String nativeVersion()` — `"<engine version>;<minecraft version>;<build commit>"`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_craftstudio_cslauncher_engine_horizon_HorizonNative_nativeVersion<
    'l,
>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
) -> jstring {
    let text = format!(
        "{};{};{}",
        crate::cs_brand::VERSION,
        horizon_core::VANILLA_VERSION,
        crate::cs_brand::COMMIT
    );
    jstring_result(&mut env, Some(text))
}

/// `String nativeDiagnosticsSummary(String home)` — the launcher's one-line summary of the last
/// session, else `null`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_craftstudio_cslauncher_engine_horizon_HorizonNative_nativeDiagnosticsSummary<
    'l,
>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    home: JString<'l>,
) -> jstring {
    let home = PathBuf::from(jstring_arg(&mut env, &home));
    if home.as_os_str().is_empty() {
        return jstring_result(&mut env, None);
    }
    let summary = horizon_client::diagnostics::summary(&home);
    jstring_result(&mut env, (!summary.is_empty()).then_some(summary))
}

// ---------------------------------------------------------------------------
// Host input natives (CS control system -> engine). Cheap: they only queue.
// ---------------------------------------------------------------------------
use horizon_client_render::android_runtime::host::{HostEvent, host_push};

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_craftstudio_cslauncher_engine_horizon_HorizonNative_nativeHostKey<
    'l,
>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    token: JString<'l>,
    down: jboolean,
) {
    let token = jstring_arg(&mut env, &token);
    if !token.is_empty() {
        host_push(HostEvent::Key {
            token,
            down: down != 0,
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_craftstudio_cslauncher_engine_horizon_HorizonNative_nativeHostLook<
    'l,
>(
    _env: JNIEnv<'l>,
    _class: JClass<'l>,
    dx: jni::sys::jdouble,
    dy: jni::sys::jdouble,
) {
    if dx != 0.0 || dy != 0.0 {
        host_push(HostEvent::Look { dx, dy });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_craftstudio_cslauncher_engine_horizon_HorizonNative_nativeHostCursor<
    'l,
>(
    _env: JNIEnv<'l>,
    _class: JClass<'l>,
    x: jni::sys::jdouble,
    y: jni::sys::jdouble,
) {
    host_push(HostEvent::Cursor { x, y });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_craftstudio_cslauncher_engine_horizon_HorizonNative_nativeHostButton<
    'l,
>(
    _env: JNIEnv<'l>,
    _class: JClass<'l>,
    button: jint,
    down: jboolean,
) {
    host_push(HostEvent::Button {
        button: button.clamp(0, 255) as u8,
        down: down != 0,
    });
}

/// A touch began at (x, y) window pixels while the world has the pointer: if it lies on the
/// hotbar drawn last frame, the engine selects that slot and the slot index (0..8) comes back so
/// the launcher swallows the touch; -1 otherwise.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_craftstudio_cslauncher_engine_horizon_HorizonNative_nativeHostHotbarTap<
    'l,
>(
    _env: JNIEnv<'l>,
    _class: JClass<'l>,
    x: jni::sys::jdouble,
    y: jni::sys::jdouble,
) -> jint {
    let Some([rx, ry, rw, rh]) = horizon_client_render::android_runtime::host::host_hotbar() else {
        return -1;
    };
    if rw <= 0.0 || rh <= 0.0 || x < rx || x >= rx + rw || y < ry || y >= ry + rh {
        return -1;
    }
    host_push(HostEvent::HotbarTap { x, y });
    (((x - rx) / rw * 9.0) as i32).clamp(0, 8)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_craftstudio_cslauncher_engine_horizon_HorizonNative_nativeHostScroll<
    'l,
>(
    _env: JNIEnv<'l>,
    _class: JClass<'l>,
    x: jni::sys::jfloat,
    y: jni::sys::jfloat,
) {
    host_push(HostEvent::Scroll { x, y });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_craftstudio_cslauncher_engine_horizon_HorizonNative_nativeHostText<
    'l,
>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    text: JString<'l>,
) {
    let text = jstring_arg(&mut env, &text);
    if !text.is_empty() {
        host_push(HostEvent::Text(text));
    }
}

/// Voice chat: the host's microphone samples (16 kHz mono PCM16).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_craftstudio_cslauncher_engine_horizon_HorizonNative_nativeHostMic<
    'l,
>(
    env: JNIEnv<'l>,
    _class: JClass<'l>,
    data: jni::objects::JShortArray<'l>,
    count: jint,
) {
    let count = count.max(0) as usize;
    let mut buffer = vec![0i16; count];
    if count > 0 && env.get_short_array_region(&data, 0, &mut buffer).is_ok() {
        horizon_client_render::android_runtime::host::host_mic_push(&buffer);
    }
}

/// Voice chat: the host's microphone state (0 idle, 1 recording, 2 failed).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_craftstudio_cslauncher_engine_horizon_HorizonNative_nativeHostMicState<
    'l,
>(
    _env: JNIEnv<'l>,
    _class: JClass<'l>,
    state: jint,
) {
    horizon_client_render::android_runtime::host::host_mic_set_state(state.clamp(0, 2) as u8);
}

/// Skin & Cape changed in the host: PNG paths (empty = none) and `slim`/`classic`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_craftstudio_cslauncher_engine_horizon_HorizonNative_nativeHostSkin<
    'l,
>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    skin: JString<'l>,
    model: JString<'l>,
    cape: JString<'l>,
) {
    host_push(HostEvent::Skin {
        skin: jstring_arg(&mut env, &skin),
        model: jstring_arg(&mut env, &model),
        cape: jstring_arg(&mut env, &cape),
    });
}

/// Release every key and button the host pressed (its focus loss).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_craftstudio_cslauncher_engine_horizon_HorizonNative_nativeHostReleaseAll<
    'l,
>(
    _env: JNIEnv<'l>,
    _class: JClass<'l>,
) {
    horizon_client_render::android_runtime::host::host_release_all_keys();
    host_push(HostEvent::ReleaseAll);
}

/// The world's public address while it is published, else `null`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_craftstudio_cslauncher_engine_horizon_HorizonNative_nativeHostPublished<
    'l,
>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
) -> jstring {
    jstring_result(
        &mut env,
        horizon_client_render::android_runtime::host::host_published(),
    )
}

/// The next notice (`title\ntext`) for a system notification, else `null`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_craftstudio_cslauncher_engine_horizon_HorizonNative_nativeHostNotice<
    'l,
>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
) -> jstring {
    jstring_result(
        &mut env,
        horizon_client_render::android_runtime::host::host_take_notice(),
    )
}

/// What the player is doing (`scene\tworld\tserver\tplayers`), for the host's rich presence.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_craftstudio_cslauncher_engine_horizon_HorizonNative_nativeHostStatus<
    'l,
>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
) -> jstring {
    jstring_result(
        &mut env,
        Some(horizon_client_render::android_runtime::host::host_status()),
    )
}

/// Bit 0 pointer captured · bit 1 keyboard wanted · bit 4 skin dialog · bit 8 mic permission ·
/// bit 16 mic wanted · bit 32 text field. **Bit values are contract.**
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_craftstudio_cslauncher_engine_horizon_HorizonNative_nativeHostPoll<
    'l,
>(
    _env: JNIEnv<'l>,
    _class: JClass<'l>,
) -> jint {
    horizon_client_render::android_runtime::host::host_poll_bits()
}
