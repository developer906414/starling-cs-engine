// CS Launcher host input: a frame's worth of events the host queued, played into the game the way
// a real mouse and keyboard would be.
//
// While the host drives input (`configure_host(true)`) the engine draws no touch controls and
// ignores the window's own touches: CS Launcher's overlay is the only control layer, and it
// speaks through `HorizonNative.nativeHost*`, which only queue (see
// `horizon_client_render::android_runtime::host`).
//
// Ported from the old CS Engine fork (`JoooaoooDVD/cs-engine`,
// `crates/horizon-client/src/game.rs::android_host_input`, MIT, Copyright (c) 2026 Ludovic Marie
// and the Horizon contributors). The mapping is contract: the host sends key tokens by
// Minecraft's own names (`key.keyboard.w`), look as relative pixels and cursor as window pixels,
// so a finger on its D-pad moves the player exactly as the engine's own controls would.
use super::input_trace::InputOrigin;
use super::window_handler::key_without_modifiers;
use super::{event_loop::EventLoopCtl, *};
use horizon_client::keybinds;
use horizon_client::osk::Output as OskOutput;
use horizon_client_render::android_runtime::host::{
    HostEvent, host_discard_input, host_hotbar, host_mode, host_note_processed, host_take,
};
use mod_api::KeyAction as ModKeyAction;
use winit::event::{DeviceId, ElementState, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent};
use winit::keyboard::{Key, NamedKey, PhysicalKey};

impl Game<'_> {
    /// Drains the host's queue once per frame, before the mouse's own events
    /// (`android_input_frame`), so this frame sees the host's input in the order it happened.
    pub(super) fn android_host_input(&mut self, event_loop: &dyn EventLoopCtl) {
        if !host_mode() {
            return;
        }
        let events = host_take();
        if events.is_empty() {
            return;
        }
        let Some(id) = self.window.as_ref().map(|window| window.id()) else {
            return;
        };
        let device_id = DeviceId::dummy();
        let mut processed = 0usize;
        for event in events {
            processed += 1;
            match event {
                HostEvent::Key { token, down } => self.host_key(event_loop, id, &token, down),
                HostEvent::Look { dx, dy } => {
                    // The camera turns only while the game holds the pointer, as a mouse's raw
                    // motion does (pointer_capture.rs::grabbed_mouse_motion).
                    if self.captured {
                        self.grabbed_mouse_motion(dx, dy);
                    }
                }
                HostEvent::Cursor { x, y } => self.handle_window_event(
                    event_loop,
                    id,
                    WindowEvent::CursorMoved {
                        device_id,
                        position: winit::dpi::PhysicalPosition::new(x, y),
                    },
                    InputOrigin::User,
                ),
                HostEvent::Button { button, down } => {
                    let button = host_button(button);
                    // A left click on a card drawn for fingers is a finger where the pointer is
                    // (Starling's own rule, `input_mode.rs::card_click`); the host's clicks go
                    // the same way, or a launcher button would press a card behind it.
                    if button == MouseButton::Left && self.host_card_click(down) {
                        continue;
                    }
                    self.handle_window_event(
                        event_loop,
                        id,
                        WindowEvent::MouseInput {
                            device_id,
                            state: host_state(down),
                            button,
                        },
                        InputOrigin::User,
                    );
                }
                HostEvent::Scroll { x, y } => self.handle_window_event(
                    event_loop,
                    id,
                    WindowEvent::MouseWheel {
                        device_id,
                        delta: MouseScrollDelta::LineDelta(x, y),
                        phase: TouchPhase::Moved,
                    },
                    InputOrigin::User,
                ),
                HostEvent::Text(text) => self.pad_osk_output(OskOutput::Text(text)),
                // `host_release_all_keys` already queued one release per held key and button, so
                // by the time this arrives there is nothing left to let go.
                HostEvent::ReleaseAll => {}
                HostEvent::HotbarTap { x, y } => {
                    if let Some(slot) = self.host_hotbar_slot(x, y) {
                        // The engine's own tap on the hotbar does exactly this (mobile_controls:
                        // a `Started` touch on a slot sets `selected`).
                        self.selected = slot;
                    }
                }
                HostEvent::Skin { skin, model, cape } => {
                    crate::android::cs_skins::apply(&skin, &model, &cape);
                }
            }
        }
        host_note_processed(processed);
    }

    /// One key from the host, by Minecraft's key name: the same window event a physical keyboard
    /// makes, so keybinds, screens, chat and the world all see it, and then the mods' key hook,
    /// as `window_handler.rs::window_event` runs it for a real key.
    fn host_key(
        &mut self,
        event_loop: &dyn EventLoopCtl,
        id: winit::window::WindowId,
        token: &str,
        down: bool,
    ) {
        let Some(code) = keybinds::key_code(token) else {
            // CS Launcher has no `action:` namespace (only the engine's own touch controls do):
            // one line per unknown token shows a wrong mapping on the device instead of losing it.
            log::debug!("CS host: unknown key token {token:?}");
            return;
        };
        let state = host_state(down);
        let logical = host_logical_key(code);
        let event = winit::event::KeyEvent {
            physical_key: PhysicalKey::Code(code),
            logical_key: logical,
            text: None,
            location: winit::keyboard::KeyLocation::Standard,
            state,
            repeat: false,
        };
        self.handle_window_event(
            event_loop,
            id,
            WindowEvent::KeyboardInput {
                device_id: DeviceId::dummy(),
                event: event.clone(),
                is_synthetic: false,
            },
            InputOrigin::User,
        );
        // Then the same two calls `window_handler.rs::window_event` makes for a real key, so the
        // mods' key hooks hear the host's keys too (the host's overlay has no modifier keys of
        // its own: `nativeHostKey` carries none).
        let name = match event.physical_key {
            PhysicalKey::Code(code) => keybinds::key_name(code),
            PhysicalKey::Unidentified(_) => None,
        };
        let layout_key =
            keybinds::layout_key_name(event.physical_key, &key_without_modifiers(&event));
        let raw_code = keybinds::raw_key_code(event.physical_key);
        let action = match (event.state, event.repeat) {
            (ElementState::Released, _) => ModKeyAction::Release,
            (_, false) => ModKeyAction::Press,
            (_, true) => ModKeyAction::Repeat,
        };
        self.with_user_input(true, |game| {
            game.key_input(name, layout_key, raw_code, action, 0);
            game.native_input_key_old(&event, 0);
        });
    }

    /// The hotbar slot a host tap at `(x, y)` window pixels means: the rect the game published
    /// (`host_set_hotbar`), else the hotbar's own hit area as the engine's fingers use it
    /// (`mobile_controls`: `android_controls::hotbar_slot` in the safe area).
    fn host_hotbar_slot(&self, x: f64, y: f64) -> Option<usize> {
        if let Some([rx, ry, rw, rh]) = host_hotbar() {
            if rw > 0.0 && rh > 0.0 && x >= rx && x < rx + rw && y >= ry && y < ry + rh {
                return Some((((x - rx) / rw * 9.0) as usize).min(8));
            }
            return None;
        }
        let [width, height] = self.touch_size();
        horizon_client::android_controls::hotbar_slot(width as f32, height as f32, [
            x as f32, y as f32,
        ])
    }

    /// The pointer capture of the world view, reported to the host so its touch layer knows
    /// whether it is looking around (captured) or pointing at a menu (a cursor). Called from
    /// `pointer_capture.rs::capture`, after `self.captured` is set.
    pub(super) fn note_host_grab(&self) {
        if host_mode() {
            horizon_client_render::android_runtime::host::host_set_grab(self.captured);
        }
    }

    /// The loading screen is up: the host's taps mean nothing yet, so they are thrown away
    /// rather than replayed onto the title screen's buttons when it appears.
    pub(super) fn host_discard_while_loading(&self) {
        if host_mode() {
            host_discard_input();
        }
    }
}

fn host_state(down: bool) -> ElementState {
    if down {
        ElementState::Pressed
    } else {
        ElementState::Released
    }
}

/// 0 left, 1 right, 2 middle, 3 back, 4 forward (the host's own numbering).
fn host_button(button: u8) -> MouseButton {
    match button {
        0 => MouseButton::Left,
        1 => MouseButton::Right,
        2 => MouseButton::Middle,
        3 => MouseButton::Back,
        _ => MouseButton::Forward,
    }
}

/// The logical key a physical key code stands for. Android's winit keeps no key without
/// modifiers (`KeyEventExtra` is empty there), so this is the same small list
/// `window_handler.rs` falls back to; everything else stays `Unidentified` because the engine's
/// keybinds read `physical_key` and text fields are driven by `nativeHostText`.
fn host_logical_key(code: winit::keyboard::KeyCode) -> Key {
    use winit::keyboard::{KeyCode, NativeKey};
    Key::Named(match code {
        KeyCode::Space => NamedKey::Space,
        KeyCode::Enter => NamedKey::Enter,
        KeyCode::Tab => NamedKey::Tab,
        KeyCode::Escape => NamedKey::Escape,
        KeyCode::Backspace => NamedKey::Backspace,
        KeyCode::Delete => NamedKey::Delete,
        KeyCode::ArrowUp => NamedKey::ArrowUp,
        KeyCode::ArrowDown => NamedKey::ArrowDown,
        KeyCode::ArrowLeft => NamedKey::ArrowLeft,
        KeyCode::ArrowRight => NamedKey::ArrowRight,
        KeyCode::ShiftLeft | KeyCode::ShiftRight => NamedKey::Shift,
        KeyCode::ControlLeft | KeyCode::ControlRight => NamedKey::Control,
        KeyCode::AltLeft | KeyCode::AltRight => NamedKey::Alt,
        // No named key stands for the rest (`KeyCode` has no `NamedKey` of its own): the game's
        // keybinds read `physical_key`, and the mods' hooks get the code's own name instead.
        _ => return Key::Unidentified(NativeKey::Unidentified),
    })
}
