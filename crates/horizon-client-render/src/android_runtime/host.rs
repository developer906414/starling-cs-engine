// CS Launcher host input: the queue CS Launcher's overlay feeds, and the game drains once per
// frame (`crate::game::starling::host_input`).
//
// Ported from the old CS Engine fork (`JoooaoooDVD/cs-engine`,
// `crates/horizon-client-render/src/android_runtime.rs`, MIT, Copyright (c) 2026 Ludovic Marie
// and the Horizon contributors). The event names, the coalescing, the 400 ms stale-click drop
// and the flag bits of `host_poll_bits` are contract: CS Launcher's `HorizonBackend` already
// pushes through them, so they may not be renamed.
//
// Nothing here talks to the OS: pure state, so it builds and is unit-tested on every platform.
// Only the Android build feeds it.
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// One thing the host did, in the engine's own terms.
#[derive(Debug, Clone, PartialEq)]
pub enum HostEvent {
    /// A touch began on the hotbar (window pixels): select that slot.
    HotbarTap { x: f64, y: f64 },
    /// A key by its `key.keyboard.*` name, pressed or released.
    Key { token: String, down: bool },
    /// Relative mouse motion in window pixels (the camera while the pointer is captured).
    Look { dx: f64, dy: f64 },
    /// Absolute pointer position in window pixels (menus, inventory).
    Cursor { x: f64, y: f64 },
    /// Mouse button: 0 left, 1 right, 2 middle, 3 back, 4 forward.
    Button { button: u8, down: bool },
    /// Wheel lines: positive `y` scrolls up.
    Scroll { x: f32, y: f32 },
    /// Typed text (from the host's keyboard) for chat, signs, fields.
    Text(String),
    /// Release every key and button the host pressed (focus loss).
    ReleaseAll,
    /// The local player's own skin / cape changed in the host: PNG paths (empty = none) and
    /// `slim`/`classic`. Applied only where no account or server texture wins.
    Skin {
        skin: String,
        model: String,
        cape: String,
    },
}

/// A click older than this when the game gets to it was meant for a screen that is gone (a stall,
/// the loading screen): it is dropped rather than replayed onto whatever now sits there.
const CLICK_STALE: Duration = Duration::from_millis(400);
/// A burst of host events kept for a game that is not reading them (a save on quit).
const QUEUE_LIMIT: usize = 4096;

static HOST_MODE: AtomicBool = AtomicBool::new(false);
static HOST_GRAB: AtomicBool = AtomicBool::new(false);
static HOST_KEYBOARD: AtomicBool = AtomicBool::new(false);
static HOST_TEXT_FIELD: AtomicBool = AtomicBool::new(false);
static EVENTS: LazyLock<Mutex<Vec<(Instant, HostEvent)>>> = LazyLock::new(Mutex::default);

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The launcher drives input: the engine draws no touch controls and ignores window touches.
pub fn configure_host(enabled: bool) {
    HOST_MODE.store(enabled, Ordering::Relaxed);
}

/// Whether the host drives input.
pub fn host_mode() -> bool {
    HOST_MODE.load(Ordering::Relaxed)
}

/// The keys and buttons the host currently holds down. The engine tracks its own held keys, but
/// a `ReleaseAll` (focus loss, the app in the background) must let go of exactly what the host
/// pressed, so the host's side is remembered here and turned into explicit releases.
#[derive(Default)]
struct Held {
    keys: std::collections::HashSet<String>,
    /// Bit 0 left, 1 right, 2 middle, 3 back, 4 forward.
    buttons: u8,
}

static HELD: LazyLock<Mutex<Held>> = LazyLock::new(Mutex::default);

fn note_held(event: &HostEvent) {
    let mut held = lock(&HELD);
    match event {
        HostEvent::Key { token, down } => {
            if *down {
                held.keys.insert(token.clone());
            } else {
                held.keys.remove(token);
            }
        }
        HostEvent::Button { button, down } => {
            let bit = 1u8 << button.min(&4);
            if *down {
                held.buttons |= bit;
            } else {
                held.buttons &= !bit;
            }
        }
        _ => {}
    }
}

/// Queue the releases a `ReleaseAll` stands for (the host lost focus): the old `HostEvent` stays
/// in the enum for the contract, but the engine wants one event per key and one per button.
pub fn host_release_all_keys() {
    let (keys, buttons) = {
        let mut held = lock(&HELD);
        (
            std::mem::take(&mut held.keys),
            std::mem::replace(&mut held.buttons, 0),
        )
    };
    for token in keys {
        host_push(HostEvent::Key { token, down: false });
    }
    for button in 0..=4u8 {
        if buttons & (1 << button) != 0 {
            host_push(HostEvent::Button {
                button,
                down: false,
            });
        }
    }
}

/// Queue an event from the host's thread. Look and Cursor coalesce, so a slow frame does not
/// replay a long tail of deltas late.
pub fn host_push(event: HostEvent) {
    note_held(&event);
    HOST_PUSHED.fetch_add(1, Ordering::Relaxed);
    let mut events = lock(&EVENTS);
    let now = Instant::now();
    match (&event, events.last_mut()) {
        (HostEvent::Look { dx, dy }, Some((_, HostEvent::Look { dx: px, dy: py }))) => {
            *px += dx;
            *py += dy;
        }
        (HostEvent::Cursor { .. }, Some((at, last @ HostEvent::Cursor { .. }))) => {
            *last = event;
            *at = now;
        }
        _ => {
            if events.len() < QUEUE_LIMIT {
                events.push((now, event));
            }
        }
    }
}

/// The queued host events, once per frame. Clicks and hotbar taps that waited longer than
/// [`CLICK_STALE`] are dropped.
pub fn host_take() -> Vec<HostEvent> {
    let now = Instant::now();
    std::mem::take(&mut *lock(&EVENTS))
        .into_iter()
        .filter(|(at, event)| {
            !(matches!(
                event,
                HostEvent::Button { down: true, .. } | HostEvent::HotbarTap { .. }
            ) && now.duration_since(*at) > CLICK_STALE)
        })
        .map(|(_, event)| event)
        .collect()
}

/// While the loading screen is up the game reads no input: everything but the skin (sent once at
/// launch) is thrown away, so it does not land on the title screen's buttons.
pub fn host_discard_input() {
    lock(&EVENTS).retain(|(_, event)| matches!(event, HostEvent::Skin { .. }));
}

/// The game wants the pointer captured (world view) rather than a visible cursor (menus).
pub fn host_set_grab(grabbed: bool) {
    HOST_GRAB.store(grabbed, Ordering::Relaxed);
}

pub fn host_grab() -> bool {
    HOST_GRAB.load(Ordering::Relaxed)
}

/// The game asked for a text keyboard (chat, a sign, a field): the host shows its own.
pub fn host_set_keyboard(wanted: bool) {
    HOST_KEYBOARD.store(wanted, Ordering::Relaxed);
}

pub fn host_keyboard() -> bool {
    HOST_KEYBOARD.load(Ordering::Relaxed)
}

/// A text field has the focus, whether or not the on-screen keyboard was asked for: the host
/// forwards hardware-keyboard characters as text while this is set.
pub fn host_set_text_field(focused: bool) {
    HOST_TEXT_FIELD.store(focused, Ordering::Relaxed);
}

pub fn host_text_field() -> bool {
    HOST_TEXT_FIELD.load(Ordering::Relaxed)
}

/// Where the hotbar was drawn last frame, in overlay-window pixels `[x, y, w, h]` (None when no
/// hotbar is on screen): the host's touch layer swallows touches there and hands them over as
/// [`HostEvent::HotbarTap`].
static HOST_HOTBAR: LazyLock<Mutex<Option<[f64; 4]>>> = LazyLock::new(Mutex::default);

pub fn host_set_hotbar(rect: Option<[f64; 4]>) {
    *lock(&HOST_HOTBAR) = rect;
}

pub fn host_hotbar() -> Option<[f64; 4]> {
    *lock(&HOST_HOTBAR)
}

/// How host pointer coordinates (overlay window pixels) map onto the render target; read back
/// into `cs-exit.json` so a device where taps vanish shows where.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HostGeometry {
    /// Native window (surface) size in pixels.
    pub window: [u32; 2],
    /// Render target size (the window at the render scale).
    pub render: [u32; 2],
    /// Content rectangle's origin inside the window (safe insets, aspect letterbox).
    pub origin: [u32; 2],
    /// Pixel scale from window content to the render target.
    pub scale: [f64; 2],
}

static HOST_GEOMETRY: LazyLock<Mutex<Option<HostGeometry>>> = LazyLock::new(Mutex::default);
static HOST_PUSHED: AtomicU64 = AtomicU64::new(0);
static HOST_PROCESSED: AtomicU64 = AtomicU64::new(0);

pub fn host_set_geometry(geometry: HostGeometry) -> bool {
    let mut current = lock(&HOST_GEOMETRY);
    if *current == Some(geometry) {
        return false;
    }
    *current = Some(geometry);
    true
}

pub fn host_geometry() -> Option<HostGeometry> {
    *lock(&HOST_GEOMETRY)
}

/// The game consumed `count` host events (the exit report's `processed`).
pub fn host_note_processed(count: usize) {
    HOST_PROCESSED.fetch_add(count as u64, Ordering::Relaxed);
}

/// `(pushed by the host, consumed by the game)`.
pub fn host_stats() -> (u64, u64) {
    (
        HOST_PUSHED.load(Ordering::Relaxed),
        HOST_PROCESSED.load(Ordering::Relaxed),
    )
}

/// The world's public address (e4mc) while it is published, for the host's invites.
static HOST_PUBLISHED: LazyLock<Mutex<Option<String>>> = LazyLock::new(Mutex::default);

pub fn host_note_published(address: Option<&str>) {
    *lock(&HOST_PUBLISHED) = address.map(str::to_owned);
}

pub fn host_published() -> Option<String> {
    lock(&HOST_PUBLISHED).clone()
}

/// What the player is doing, for the host's Discord Rich Presence and play time:
/// `scene\tworld\tserver\tplayers`, scene one of `menu`, `singleplayer`, `hosting`, `multiplayer`.
static HOST_STATUS: LazyLock<Mutex<String>> = LazyLock::new(Mutex::default);

pub fn host_set_status(status: &str) {
    let mut current = lock(&HOST_STATUS);
    if *current != status {
        current.clear();
        current.push_str(status);
    }
}

pub fn host_status() -> String {
    lock(&HOST_STATUS).clone()
}

/// Notices for the host's system notifications (`title\ntext`), oldest first; the host polls them
/// one at a time.
static HOST_NOTICES: LazyLock<Mutex<Vec<String>>> = LazyLock::new(Mutex::default);

pub fn host_push_notice(title: &str, text: &str) {
    let mut notices = lock(&HOST_NOTICES);
    if notices.len() < 32 {
        notices.push(format!("{title}\n{text}"));
    }
}

pub fn host_take_notice() -> Option<String> {
    let mut notices = lock(&HOST_NOTICES);
    (!notices.is_empty()).then(|| notices.remove(0))
}

/// The title's Customize button (the host's Skin & Cape panel): the host opens its dialog once.
static HOST_SKIN_REQUEST: AtomicBool = AtomicBool::new(false);

pub fn host_request_skin() {
    HOST_SKIN_REQUEST.store(true, Ordering::Relaxed);
}

pub fn host_take_skin_request() -> bool {
    HOST_SKIN_REQUEST.swap(false, Ordering::Relaxed)
}

/// Voice chat wants the microphone: the host asks for `RECORD_AUDIO`.
static HOST_MIC_REQUEST: AtomicBool = AtomicBool::new(false);
static HOST_MIC_WANTED: AtomicBool = AtomicBool::new(false);
/// 0 idle, 1 recording, 2 failed (no permission, no device).
static HOST_MIC_STATE: AtomicU8 = AtomicU8::new(0);
static HOST_MIC_LEVEL: AtomicU32 = AtomicU32::new(0);
static HOST_MIC_SAMPLES: LazyLock<Mutex<Vec<i16>>> = LazyLock::new(Mutex::default);

pub fn host_request_mic() {
    HOST_MIC_REQUEST.store(true, Ordering::Relaxed);
}

pub fn host_take_mic_request() -> bool {
    HOST_MIC_REQUEST.swap(false, Ordering::Relaxed)
}

pub fn host_mic_want(wanted: bool) {
    HOST_MIC_WANTED.store(wanted, Ordering::Relaxed);
    if !wanted {
        lock(&HOST_MIC_SAMPLES).clear();
        HOST_MIC_STATE.store(0, Ordering::Relaxed);
    }
}

pub fn host_mic_wanted() -> bool {
    HOST_MIC_WANTED.load(Ordering::Relaxed)
}

pub fn host_mic_set_state(state: u8) {
    HOST_MIC_STATE.store(state, Ordering::Relaxed);
}

pub fn host_mic_state() -> u8 {
    HOST_MIC_STATE.load(Ordering::Relaxed)
}

/// The host's samples (16 kHz mono PCM16); at most a second is kept.
pub fn host_mic_push(samples: &[i16]) {
    let peak = samples
        .iter()
        .map(|s| i32::from(*s).unsigned_abs())
        .max()
        .unwrap_or(0);
    HOST_MIC_LEVEL.store(peak, Ordering::Relaxed);
    let mut kept = lock(&HOST_MIC_SAMPLES);
    kept.extend_from_slice(samples);
    if kept.len() > 16_000 {
        let extra = kept.len() - 16_000;
        kept.drain(..extra);
    }
}

pub fn host_mic_take() -> Vec<i16> {
    std::mem::take(&mut *lock(&HOST_MIC_SAMPLES))
}

/// The last push's peak, 0 to 1.
pub fn host_mic_level() -> f32 {
    HOST_MIC_LEVEL.load(Ordering::Relaxed) as f32 / 32768.0
}

/// `nativeHostPoll`'s bitset.
pub fn host_poll_bits() -> i32 {
    let mut flags = 0;
    if host_grab() {
        flags |= 1;
    }
    if host_keyboard() {
        flags |= 2;
    }
    if host_take_skin_request() {
        flags |= 4;
    }
    if host_take_mic_request() {
        flags |= 8;
    }
    if host_mic_wanted() {
        flags |= 16;
    }
    if host_text_field() {
        flags |= 32;
    }
    flags
}

/// The engine's own cache and overlay folders, which the host names.
static CACHE_DIR: OnceLock<std::path::PathBuf> = OnceLock::new();

pub fn configure_cache_dir(path: std::path::PathBuf) {
    let _ = CACHE_DIR.set(path);
}

pub fn cache_dir() -> Option<&'static std::path::Path> {
    CACHE_DIR.get().map(std::path::PathBuf::as_path)
}

/// Where resource-pack and content-mod overlay roots are built. The profile may live on
/// external/FUSE storage, where `symlink()` fails with EPERM and every pack reload fails; the
/// host points this at internal storage. Unset: beside `options.txt`, as upstream.
static OVERLAY_DIR: OnceLock<std::path::PathBuf> = OnceLock::new();

pub fn configure_overlay_dir(path: std::path::PathBuf) {
    let _ = OVERLAY_DIR.set(path);
}

pub fn overlay_dir() -> Option<&'static std::path::Path> {
    OVERLAY_DIR.get().map(std::path::PathBuf::as_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The queue is one process-wide `static`, so the tests in this file take turns: they
    /// clear and fill it, and a test running beside another would see its events.
    static TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn turn() -> std::sync::MutexGuard<'static, ()> {
        TESTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn clear() {
        host_take();
        host_discard_input();
        host_set_grab(false);
        host_set_keyboard(false);
        host_set_text_field(false);
        host_set_hotbar(None);
    }

    #[test]
    fn look_and_cursor_coalesce_into_one_event() {
        let _turn = turn();
        clear();
        host_push(HostEvent::Look { dx: 1.0, dy: 2.0 });
        host_push(HostEvent::Look { dx: 3.0, dy: 4.0 });
        host_push(HostEvent::Cursor { x: 5.0, y: 6.0 });
        host_push(HostEvent::Cursor { x: 7.0, y: 8.0 });
        assert_eq!(
            host_take(),
            vec![
                HostEvent::Look { dx: 4.0, dy: 6.0 },
                HostEvent::Cursor { x: 7.0, y: 8.0 },
            ]
        );
    }

    #[test]
    fn a_stale_click_is_dropped_but_a_key_is_kept() {
        let _turn = turn();
        clear();
        host_push(HostEvent::Button {
            button: 0,
            down: true,
        });
        host_push(HostEvent::Key {
            token: "key.keyboard.w".into(),
            down: true,
        });
        // Age every event past the stale window by rewriting its timestamp in place.
        for (at, _) in lock(&EVENTS).iter_mut() {
            *at -= CLICK_STALE + Duration::from_millis(1);
        }
        assert_eq!(
            host_take(),
            vec![HostEvent::Key {
                token: "key.keyboard.w".into(),
                down: true
            }]
        );
    }

    #[test]
    fn discarding_input_keeps_only_the_skin() {
        let _turn = turn();
        clear();
        host_push(HostEvent::Skin {
            skin: "/tmp/skin.png".into(),
            model: "slim".into(),
            cape: String::new(),
        });
        host_push(HostEvent::Text("hello".into()));
        host_discard_input();
        assert_eq!(
            host_take(),
            vec![HostEvent::Skin {
                skin: "/tmp/skin.png".into(),
                model: "slim".into(),
                cape: String::new(),
            }]
        );
    }

    #[test]
    fn release_all_turns_into_one_release_per_held_key_and_button() {
        let _turn = turn();
        clear();
        host_push(HostEvent::Key {
            token: "key.keyboard.w".into(),
            down: true,
        });
        host_push(HostEvent::Key {
            token: "key.keyboard.space".into(),
            down: true,
        });
        host_push(HostEvent::Key {
            token: "key.keyboard.space".into(),
            down: false,
        });
        host_push(HostEvent::Button {
            button: 0,
            down: true,
        });
        let _ = host_take();
        host_release_all_keys();
        assert_eq!(
            host_take(),
            vec![
                HostEvent::Key {
                    token: "key.keyboard.w".into(),
                    down: false
                },
                HostEvent::Button {
                    button: 0,
                    down: false
                },
            ]
        );
        // Nothing is held afterwards, so a second release queues nothing.
        host_release_all_keys();
        assert!(host_take().is_empty());
    }

    #[test]
    fn poll_bits_report_and_consume_the_requests() {
        let _turn = turn();
        clear();
        host_request_skin();
        host_request_mic();
        host_set_grab(true);
        host_set_keyboard(true);
        host_set_text_field(true);
        assert_eq!(host_poll_bits(), 1 | 2 | 4 | 8 | 32);
        // The requests are one-shot; the standing flags are not.
        assert_eq!(host_poll_bits(), 1 | 2 | 32);
    }

    #[test]
    fn the_mic_keeps_at_most_a_second() {
        let _turn = turn();
        host_mic_want(true);
        host_mic_push(&vec![100i16; 20_000]);
        assert_eq!(host_mic_take().len(), 16_000);
        assert!(host_mic_level() > 0.0);
        host_mic_want(false);
        assert!(host_mic_take().is_empty());
    }
}
