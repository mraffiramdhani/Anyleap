//! macOS input capture — the MacBook as a **Main PC** (SPEC-36 §5.4).
//!
//! A dedicated OS thread runs a `CFRunLoop` with a `CGEventTapCreate` tap on
//! `kCGHIDEventTap`. The tap suppresses local delivery while trapped and
//! forwards mouse, button, scroll, and key events to the Linked PC.
//!
//! The tap callback stays strictly non-blocking: it only touches atomic state and
//! bounded channels. Trap transitions, cursor hiding, and `CGAssociateMouse…`
//! calls happen on the same thread around the callback, never by blocking.

use super::keymap::Platform;
use super::macos_input_state::{
    FLAG_ALPHA_SHIFT, FLAG_ALTERNATE, FLAG_COMMAND, FLAG_CONTROL, FLAG_SHIFT,
};

/// `kCGEventSourceUserData` magic used by `injector_macos` (ADR-0009 §3).
pub const INJECTED_TAG: i64 = 0x414C_4B56;

// ---------------------------------------------------------------------------
// Pure helpers (compiled and unit-tested on every platform)
// ---------------------------------------------------------------------------

/// Modifier/key chord tracked for the macOS-friendly emergency release.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EmergencyChord {
    pub ctrl: bool,
    pub alt: bool,
    pub esc: bool,
    /// Scroll Lock / Pause from an external full-size keyboard.
    pub scroll_lock: bool,
    pub pause: bool,
}

impl EmergencyChord {
    /// Sets or clears one chord component from a HID usage.
    pub fn track(&mut self, hid: u16, is_down: bool) {
        match hid {
            0xE0 | 0xE4 => self.ctrl = is_down,
            0xE2 | 0xE6 => self.alt = is_down,
            0x29 => self.esc = is_down,
            0x47 => self.scroll_lock = is_down,
            0x48 => self.pause = is_down,
            _ => {}
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// `Ctrl + Option + Esc` (always) or `Scroll Lock` / `Pause` (external keyboards).
pub fn is_emergency_release(chord: EmergencyChord) -> bool {
    (chord.ctrl && chord.alt && chord.esc) || chord.scroll_lock || chord.pause
}

/// Pass-through decision for the injected-event marker.
pub fn is_self_injected(user_data: i64) -> bool {
    user_data == INJECTED_TAG
}

// `NX_DEVICE*KEYMASK` bits (`IOLLEvent.h`): needed to tell left/right modifiers
// apart and to see a release while the other side is still held.
const DEVICE_LCTRL: u64 = 0x0000_0001;
const DEVICE_LSHIFT: u64 = 0x0000_0002;
const DEVICE_RSHIFT: u64 = 0x0000_0004;
const DEVICE_LCMD: u64 = 0x0000_0008;
const DEVICE_RCMD: u64 = 0x0000_0010;
const DEVICE_LALT: u64 = 0x0000_0020;
const DEVICE_RALT: u64 = 0x0000_0040;
const DEVICE_RCTRL: u64 = 0x0000_2000;

/// Resolves the press state of a `FlagsChanged` event from its keycode + flags.
///
/// Returns `None` for non-modifier keycodes. Caps Lock is a toggle: the event
/// that flips `kCGEventFlagMaskAlphaShift` reports a press, so the peer's
/// [`super::macos_input_state::ModifierStateTracker`] toggles exactly once per
/// physical press instead of latching.
pub fn modifier_is_down_from_flags(
    cg_keycode: u16,
    flags: u64,
    prev_caps_down: bool,
) -> Option<bool> {
    let is_down = |device: u64, family: u64, generic: u64| {
        if flags & device != 0 {
            true
        } else if flags & family != 0 {
            // The other side of this modifier still holds the generic flag.
            false
        } else {
            flags & generic != 0
        }
    };
    match cg_keycode {
        // Left / right Shift.
        56 => Some(is_down(
            DEVICE_LSHIFT,
            DEVICE_LSHIFT | DEVICE_RSHIFT,
            FLAG_SHIFT,
        )),
        60 => Some(is_down(
            DEVICE_RSHIFT,
            DEVICE_LSHIFT | DEVICE_RSHIFT,
            FLAG_SHIFT,
        )),
        // Left / right Control.
        59 => Some(is_down(
            DEVICE_LCTRL,
            DEVICE_LCTRL | DEVICE_RCTRL,
            FLAG_CONTROL,
        )),
        62 => Some(is_down(
            DEVICE_RCTRL,
            DEVICE_LCTRL | DEVICE_RCTRL,
            FLAG_CONTROL,
        )),
        // Left / right Option.
        58 => Some(is_down(
            DEVICE_LALT,
            DEVICE_LALT | DEVICE_RALT,
            FLAG_ALTERNATE,
        )),
        61 => Some(is_down(
            DEVICE_RALT,
            DEVICE_LALT | DEVICE_RALT,
            FLAG_ALTERNATE,
        )),
        // Left / right Command.
        55 => Some(is_down(
            DEVICE_LCMD,
            DEVICE_LCMD | DEVICE_RCMD,
            FLAG_COMMAND,
        )),
        54 => Some(is_down(
            DEVICE_RCMD,
            DEVICE_LCMD | DEVICE_RCMD,
            FLAG_COMMAND,
        )),
        // Caps Lock.
        57 => Some((flags & FLAG_ALPHA_SHIFT != 0) != prev_caps_down),
        _ => None,
    }
}

/// Clamps a forwarded delta so a single bad packet cannot fling the peer cursor
/// across the screen.
pub fn clamp_wire_delta(dx: i32, dy: i32, max_abs: i32) -> (i32, i32) {
    (dx.clamp(-max_abs, max_abs), dy.clamp(-max_abs, max_abs))
}

/// Relative position (0..=1) along the leap edge for a virtual cursor position.
pub fn along_edge_relative_y(pos: (f64, f64), union: (f64, f64, f64, f64)) -> f32 {
    let (_, uy, _, uh) = union;
    if uh <= 0.0 {
        return 0.5;
    }
    (((pos.1 - uy) / uh) as f32).clamp(0.0, 1.0)
}

/// True when the virtual cursor moved past `edge` of `union` by `margin` points.
pub fn crossed_bounds(
    pos: (f64, f64),
    union: (f64, f64, f64, f64),
    edge: &str,
    margin: f64,
) -> bool {
    let (ux, uy, uw, uh) = union;
    let margin = margin.max(0.0);
    match edge {
        "left" => pos.0 <= ux + margin,
        "right" => pos.0 >= ux + uw - 1.0 - margin,
        "top" => pos.1 <= uy + margin,
        "bottom" => pos.1 >= uy + uh - 1.0 - margin,
        _ => false,
    }
}

/// Edge the local cursor re-enters when it comes back from the Linked PC.
pub fn opposite_edge(edge: &str) -> &'static str {
    match edge {
        "left" => "right",
        "right" => "left",
        "top" => "bottom",
        "bottom" => "top",
        _ => "left",
    }
}

/// Converts a CoreGraphics scroll amount to Windows `±120` notch units.
pub fn scroll_to_wire_units(amount: i64, continuous: bool) -> i32 {
    let scaled = if continuous {
        amount as f64
    } else {
        amount as f64 * 40.0
    };
    scaled.round().clamp(i32::MIN as f64, i32::MAX as f64) as i32
}

/// Emergency release / cleanup that must run regardless of tap state.
pub fn restore_cursor_association() {
    #[cfg(target_os = "macos")]
    imp::restore_cursor_association();
}

/// Starts the capture thread (idempotent).
pub fn start() {
    #[cfg(target_os = "macos")]
    imp::start();
}

/// Stops the capture thread and restores the local cursor.
pub fn stop() {
    #[cfg(target_os = "macos")]
    imp::stop();
}

/// True when the CGEventTap thread is installed and running.
pub fn is_tap_running() -> bool {
    #[cfg(target_os = "macos")]
    {
        imp::is_tap_running()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// Completes a Linked-PC-initiated return: restore the local pointer, move it to
/// `(rx, ry)`, release tracked inputs, and finish the trap transition.
pub fn complete_return(rx: i32, ry: i32, expected_gen: u32) {
    #[cfg(target_os = "macos")]
    imp::complete_return(rx, ry, expected_gen);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (rx, ry, expected_gen);
    }
}

/// True when this build actually runs a CGEventTap (used by UI/logging).
pub const CAPTURE_SUPPORTED: bool = cfg!(target_os = "macos");

/// Platform of the remote peer, used for the macOS-owned modifier remap.
pub fn remap_for_peer(hid: u16, peer: Platform) -> u16 {
    #[cfg(target_os = "macos")]
    {
        super::keymap::remap_modifiers(hid, peer, super::macos_input_state::modifier_policy())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = peer;
        hid
    }
}

// ---------------------------------------------------------------------------
// macOS implementation
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
mod imp {
    use super::super::capabilities;
    use super::super::debug_log::{self, DebugEvent};
    use super::super::hooks::{
        self, apply_trap_event, load_trap_state, TrapEffect, TrapEvent, TrapPhase,
    };
    use super::super::injector;
    use super::super::input_logic::{
        detect_controller_edge, detect_controller_edge_seams, map_leap_relative_y,
    };
    use super::super::keymap::{hid_to_win, mac_cgkeycode_to_hid};
    use super::super::macos_input_state::FLAG_ALPHA_SHIFT;
    use super::super::monitors::effective_scale_at;
    use super::{
        clamp_wire_delta, is_emergency_release, is_self_injected, modifier_is_down_from_flags,
        scroll_to_wire_units, EmergencyChord,
    };
    use core_graphics::display::CGDisplay;
    use core_graphics::geometry::CGPoint;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
    use std::sync::Mutex;

    // CGEventType values (kCGEvent*).
    const EV_LEFT_DOWN: u32 = 1;
    const EV_LEFT_UP: u32 = 2;
    const EV_RIGHT_DOWN: u32 = 3;
    const EV_RIGHT_UP: u32 = 4;
    const EV_MOUSE_MOVED: u32 = 5;
    const EV_LEFT_DRAGGED: u32 = 6;
    const EV_RIGHT_DRAGGED: u32 = 7;
    const EV_KEY_DOWN: u32 = 10;
    const EV_KEY_UP: u32 = 11;
    const EV_FLAGS_CHANGED: u32 = 12;
    const EV_SCROLL: u32 = 22;
    const EV_OTHER_DOWN: u32 = 25;
    const EV_OTHER_UP: u32 = 26;
    const EV_OTHER_DRAGGED: u32 = 27;
    const EV_TAP_DISABLED_TIMEOUT: u32 = 0xFFFF_FFFE;
    const EV_TAP_DISABLED_USER: u32 = 0xFFFF_FFFF;

    // CGEventField values (kCGMouseEvent*, kCGKeyboardEvent*, kCGScrollWheelEvent*).
    const FIELD_MOUSE_DELTA_X: u32 = 4;
    const FIELD_MOUSE_DELTA_Y: u32 = 5;
    const FIELD_KEYCODE: u32 = 9;
    const FIELD_SCROLL_DELTA_AXIS_1: u32 = 11;
    const FIELD_SCROLL_DELTA_AXIS_2: u32 = 12;
    const FIELD_EVENT_SOURCE_USER_DATA: u32 = 42;
    const FIELD_SCROLL_IS_CONTINUOUS: u32 = 88;
    const FIELD_SCROLL_POINT_DELTA_AXIS_1: u32 = 96;
    const FIELD_SCROLL_POINT_DELTA_AXIS_2: u32 = 97;

    /// Maximum forwarded delta per packet (~one display width).
    const MAX_WIRE_DELTA: i32 = 4096;

    #[derive(Debug, Clone, Copy)]
    struct TrapRuntime {
        virtual_pos: (f64, f64),
        /// Scale factor of the monitor the trap engaged on (cached so the tap
        /// callback never enumerates displays).
        scale_factor: f32,
        chord: EmergencyChord,
        /// Fractional-remainder pointer scaler (SPEC-36 §4.6).
        scaler: super::super::macos_input_state::DeltaScaler,
    }

    const INITIAL_TRAP: TrapRuntime = TrapRuntime {
        virtual_pos: (0.0, 0.0),
        scale_factor: 1.0,
        scaler: super::super::macos_input_state::DeltaScaler::new(),
        chord: EmergencyChord {
            ctrl: false,
            alt: false,
            esc: false,
            scroll_lock: false,
            pause: false,
        },
    };

    static TRAP: Mutex<TrapRuntime> = Mutex::new(INITIAL_TRAP);
    static RUNLOOP: AtomicUsize = AtomicUsize::new(0);
    static TAP_REF: AtomicUsize = AtomicUsize::new(0);
    static TAP_ENABLED: AtomicBool = AtomicBool::new(false);
    static THREAD_RUNNING: AtomicBool = AtomicBool::new(false);
    static CAPTURE_STARTED: AtomicBool = AtomicBool::new(false);
    static LAST_EMERGENCY_MS: AtomicI64 = AtomicI64::new(0);
    /// `kCGEventFlagMaskAlphaShift` state seen on the previous flags event.
    static CAPS_SHIFT_ON: AtomicBool = AtomicBool::new(false);

    type CGEventRef = *mut c_void;
    type TapCallback = extern "C" fn(*mut c_void, u32, CGEventRef, *mut c_void) -> CGEventRef;

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventTapCreate(
            tap: u32,
            place: u32,
            options: u32,
            events_of_interest: u64,
            callback: TapCallback,
            user_info: *mut c_void,
        ) -> *mut c_void;
        fn CGEventTapEnable(tap: *mut c_void, enable: bool);
        fn CGEventGetIntegerValueField(event: CGEventRef, field: u32) -> i64;
        fn CGEventGetFlags(event: CGEventRef) -> u64;
        fn CGEventGetLocation(event: CGEventRef) -> CGPoint;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFMachPortCreateRunLoopSource(
            allocator: *const c_void,
            port: *mut c_void,
            order: isize,
        ) -> *mut c_void;
        fn CFRunLoopGetCurrent() -> *mut c_void;
        fn CFRunLoopAddSource(loop_ref: *mut c_void, source: *mut c_void, mode: *const c_void);
        fn CFRunLoopRun();
        fn CFRunLoopStop(loop_ref: *mut c_void);
        fn CFRelease(cf: *const c_void);
        static kCFRunLoopCommonModes: *const c_void;
    }

    fn lock_trap() -> std::sync::MutexGuard<'static, TrapRuntime> {
        TRAP.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn now_ms() -> u64 {
        debug_log::now_us() / 1000
    }

    fn tap_event_mask() -> u64 {
        let types = [
            EV_MOUSE_MOVED,
            EV_LEFT_DOWN,
            EV_LEFT_UP,
            EV_RIGHT_DOWN,
            EV_RIGHT_UP,
            EV_LEFT_DRAGGED,
            EV_RIGHT_DRAGGED,
            EV_OTHER_DOWN,
            EV_OTHER_UP,
            EV_OTHER_DRAGGED,
            EV_SCROLL,
            EV_KEY_DOWN,
            EV_KEY_UP,
            EV_FLAGS_CHANGED,
        ];
        types
            .iter()
            .fold(0u64, |mask, event_type| mask | (1u64 << *event_type))
    }

    fn hide_cursor_or_park(center: (i32, i32)) {
        let display = CGDisplay::null_display();
        if display.hide_cursor().is_err() {
            // WindowServer can refuse a background hide request; park the sprite
            // away from the working area instead (SPEC-36 §7 risk register).
            let _ = CGDisplay::warp_mouse_cursor_position(CGPoint::new(
                center.0 as f64,
                center.1 as f64,
            ));
            debug_log::note(|| {
                "MACOS_CURSOR_HIDE_FALLBACK reason=hide_ignored action=parked".to_string()
            });
        }
    }

    pub fn restore_cursor_association() {
        let _ = CGDisplay::associate_mouse_and_mouse_cursor_position(true);
        let _ = CGDisplay::null_display().show_cursor();
    }

    /// Completes a leap lease on the tap thread: commit the trap, park + hide the
    /// local pointer, cache the display scale, and tell the Linked PC it may now
    /// accept deltas.
    fn complete_engage(new_gen: u32) {
        let (_, effect) = apply_trap_event(TrapEvent::BeginEngage {
            expected_gen: new_gen,
        });
        if !matches!(effect, TrapEffect::Accepted { .. }) {
            hooks::macos_abort_pending_engage(new_gen);
            return;
        }

        // Commit before touching the pointer: a racing CursorReturn must win.
        let (_, commit) = apply_trap_event(TrapEvent::CommitEngage {
            expected_gen: new_gen,
        });
        if !matches!(commit, TrapEffect::Accepted { .. }) {
            hooks::macos_abort_pending_engage(new_gen);
            return;
        }

        let center = hooks::macos_trap_center();
        let park = hooks::macos_park_corner();
        let _ = CGDisplay::warp_mouse_cursor_position(CGPoint::new(park.0 as f64, park.1 as f64));
        let _ = CGDisplay::associate_mouse_and_mouse_cursor_position(false);
        hide_cursor_or_park(center);

        // A CursorReturn may have completed while we hid the pointer; never leave
        // the cursor hidden with a disassociated mouse in the Idle phase. A
        // ReturnRequested bumps the generation, so MarkCentered rejects it.
        let (_, centered) = apply_trap_event(TrapEvent::MarkCentered {
            expected_gen: new_gen,
        });
        if !matches!(centered, TrapEffect::Accepted { .. }) {
            restore_cursor_association();
            return;
        }

        let layout = hooks::macos_layout_snapshot();
        let scale = effective_scale_at(&layout.main_monitors, center.0, center.1);
        {
            let mut trap = lock_trap();
            trap.virtual_pos = (center.0 as f64, center.1 as f64);
            trap.scale_factor = scale;
            trap.scaler.reset();
        }

        let packet = hooks::macos_take_pending_cursor_enter_packet();
        let edge = hooks::macos_pending_entry_edge();
        hooks::macos_send_packet(packet);
        println!("MACOS_ENGAGE_SENT edge={edge}");
        debug_log::note(|| format!("MACOS_ENGAGE_SENT edge={edge}"));

        if debug_log::is_enabled() {
            debug_log::record_event(DebugEvent::Engage {
                ts_us: debug_log::now_us(),
                phase: "commit",
                edge: layout.link_from_edge,
                relative_y: 0.0,
                hwnd: debug_log::foreground_hwnd_raw(),
            });
        }
    }

    fn end_trap_local(return_pos: (f64, f64), reason: &'static str) {
        hooks::macos_force_release_trap();
        restore_cursor_association();
        let _ = CGDisplay::warp_mouse_cursor_position(CGPoint::new(return_pos.0, return_pos.1));
        hooks::macos_release_all_tracked_inputs();
        injector::release_all_macos();
        if debug_log::is_enabled() {
            debug_log::record_event(DebugEvent::Release {
                ts_us: debug_log::now_us(),
                reason,
            });
        }
        debug_log::note(|| format!("MACOS_TRAP_END reason={reason}"));
    }

    /// Linked PC handed the cursor back: re-associate the local mouse, place the
    /// sprite at the seam position, release everything we captured, then finish
    /// the `Returning -> Idle` transition.
    pub fn complete_return(rx: i32, ry: i32, expected_gen: u32) {
        restore_cursor_association();
        let _ = CGDisplay::warp_mouse_cursor_position(CGPoint::new(rx as f64, ry as f64));
        injector::release_all_macos();
        hooks::macos_release_all_tracked_inputs();
        {
            let mut trap = lock_trap();
            trap.scaler.reset();
            trap.chord.clear();
            trap.virtual_pos = (rx as f64, ry as f64);
        }
        let _ = apply_trap_event(TrapEvent::CompleteReturn { expected_gen });
        println!("MACOS_RETURN_COMPLETED x={rx} y={ry}");
        debug_log::note(|| format!("MACOS_RETURN_COMPLETED x={rx} y={ry}"));
    }

    pub fn is_tap_running() -> bool {
        CAPTURE_STARTED.load(Ordering::Acquire)
            && THREAD_RUNNING.load(Ordering::Acquire)
            && TAP_REF.load(Ordering::Acquire) != 0
    }

    fn maybe_emergency_release(chord: EmergencyChord) {
        if !is_emergency_release(chord) {
            return;
        }
        let now = now_ms() as i64;
        let last = LAST_EMERGENCY_MS.load(Ordering::Relaxed);
        if now.saturating_sub(last) < 500 {
            return;
        }
        LAST_EMERGENCY_MS.store(now, Ordering::Relaxed);
        let pos = lock_trap().virtual_pos;
        super::super::hooks::HookController::new().emergency_release();
        end_trap_local(pos, "emergency_release");
    }

    /// Idle-state edge dwell + leap arming. Returns `true` when this event
    /// triggered the leap (and must be suppressed locally).
    fn try_edge_leap(pt: (i32, i32)) -> bool {
        let layout = hooks::macos_layout_snapshot();
        if layout.main_monitors.is_empty() || !hooks::macos_has_active_link() {
            hooks::macos_reset_edge_dwell();
            return false;
        }
        let deadzone = hooks::macos_deadzone_px().max(2);

        let hit = if let Some(origin) = layout.remote_origin {
            detect_controller_edge_seams(
                pt,
                &layout.main_monitors,
                &layout.linked_monitors,
                origin,
                &layout.seams,
                deadzone,
            )
            .map(|h| {
                let m = &layout.main_monitors[h.main_monitor_index];
                (
                    m.x,
                    m.y,
                    m.width,
                    m.height,
                    h.seam.side,
                    h.seam.side.opposite(),
                    h.relative_y,
                    h.seam_index as i32,
                    Some((h.target_monitor, h.along_px)),
                )
            })
        } else {
            detect_controller_edge(pt, &layout.main_monitors, layout.link_from_edge, deadzone).map(
                |(idx, _)| {
                    let m = &layout.main_monitors[idx];
                    let clamped = (
                        pt.0.clamp(m.x, m.x + m.width - 1),
                        pt.1.clamp(m.y, m.y + m.height - 1),
                    );
                    let rel = map_leap_relative_y(
                        clamped,
                        &layout.local_union,
                        &layout.peer_union,
                        layout.link_from_edge,
                        layout.link_offset.0,
                        layout.link_offset.1,
                    );
                    (
                        m.x,
                        m.y,
                        m.width,
                        m.height,
                        layout.link_from_edge,
                        layout.link_to_edge,
                        rel,
                        -1,
                        None,
                    )
                },
            )
        };

        let Some((mx, my, mw, mh, leap_side, entry_edge, relative_y, seam_idx, seam_target)) = hit
        else {
            hooks::macos_reset_edge_dwell();
            return false;
        };
        // Never bounce straight back over a seam we just returned through.
        if hooks::macos_check_post_return_hysteresis(pt, leap_side) {
            hooks::macos_reset_edge_dwell();
            return false;
        }
        hooks::macos_update_dwell_seam(seam_idx);
        if !hooks::check_dwell_resistance(hooks::macos_resistance_ms()) {
            return false;
        }
        if hooks::macos_request_engage_leap(
            mx,
            my,
            mw,
            mh,
            leap_side,
            entry_edge,
            relative_y,
            seam_target,
        ) {
            if let Some(gen) = hooks::macos_take_pending_engage() {
                complete_engage(gen);
                return true;
            }
        }
        false
    }

    fn forward_key(cg_keycode: u16, is_down: bool) {
        let Some(hid) = mac_cgkeycode_to_hid(cg_keycode) else {
            return;
        };
        // macOS owns the cross-OS remap; same-OS links are untouched.
        let peer = capabilities::peer_platform();
        let hid = super::remap_for_peer(hid, peer);
        let (key_code, scan_code, extended) = hid_to_win(hid).unwrap_or((0, 0, false));
        hooks::macos_send_packet(super::super::protocol::KvmPacket::KeyEvent {
            key_code,
            scan_code,
            is_down,
            extended,
            hid_usage: Some(hid),
        });
    }

    fn track_modifier(hid: u16, is_down: bool) {
        let mut trap = lock_trap();
        trap.chord.track(hid, is_down);
        let chord = trap.chord;
        drop(trap);
        maybe_emergency_release(chord);
    }

    /// Handles one captured event. Returns `true` when local delivery must be
    /// suppressed (trapped).
    fn handle_event(event_type: u32, event: CGEventRef) -> bool {
        let phase = load_trap_state().phase;

        match event_type {
            EV_FLAGS_CHANGED => {
                let cg = unsafe { CGEventGetIntegerValueField(event, FIELD_KEYCODE) } as u16;
                let flags = unsafe { CGEventGetFlags(event) };
                let prev_caps = CAPS_SHIFT_ON.load(Ordering::Relaxed);
                CAPS_SHIFT_ON.store(flags & FLAG_ALPHA_SHIFT != 0, Ordering::Relaxed);
                let Some(is_down) = modifier_is_down_from_flags(cg, flags, prev_caps) else {
                    return false;
                };
                if let Some(hid) = mac_cgkeycode_to_hid(cg) {
                    track_modifier(hid, is_down);
                }
                if phase == TrapPhase::Trapped {
                    forward_key(cg, is_down);
                    return true;
                }
                false
            }
            EV_KEY_DOWN | EV_KEY_UP => {
                let cg = unsafe { CGEventGetIntegerValueField(event, FIELD_KEYCODE) } as u16;
                let is_down = event_type != EV_KEY_UP;
                if let Some(hid) = mac_cgkeycode_to_hid(cg) {
                    // Tracks modifiers *and* Esc/Scroll Lock/Pause so the emergency
                    // chord works even while untrapped.
                    track_modifier(hid, is_down);
                }
                if phase == TrapPhase::Trapped {
                    forward_key(cg, is_down);
                    return true;
                }
                false
            }
            EV_MOUSE_MOVED => {
                if phase == TrapPhase::Trapped {
                    forward_trapped_delta(event);
                    return true;
                }
                let pos = unsafe { CGEventGetLocation(event) };
                // Suppress the event that arms the leap so the local pointer
                // never slides onto the seam while the peer takes over.
                try_edge_leap((pos.x as i32, pos.y as i32))
            }
            EV_LEFT_DRAGGED | EV_RIGHT_DRAGGED | EV_OTHER_DRAGGED => {
                if phase == TrapPhase::Trapped {
                    forward_trapped_delta(event);
                    return true;
                }
                false
            }
            EV_LEFT_DOWN | EV_LEFT_UP | EV_RIGHT_DOWN | EV_RIGHT_UP | EV_OTHER_DOWN
            | EV_OTHER_UP => {
                if phase != TrapPhase::Trapped {
                    return false;
                }
                let (button, is_down) = match event_type {
                    EV_LEFT_DOWN => (1u8, true),
                    EV_LEFT_UP => (1, false),
                    EV_RIGHT_DOWN => (2, true),
                    EV_RIGHT_UP => (2, false),
                    EV_OTHER_DOWN => (3, true),
                    _ => (3, false),
                };
                hooks::macos_send_packet(super::super::protocol::KvmPacket::MouseButton {
                    button,
                    is_down,
                });
                true
            }
            EV_SCROLL => {
                if phase != TrapPhase::Trapped {
                    return false;
                }
                let continuous =
                    unsafe { CGEventGetIntegerValueField(event, FIELD_SCROLL_IS_CONTINUOUS) } != 0;
                let (vertical, horizontal) = unsafe {
                    let (v_field, h_field) = if continuous {
                        (
                            FIELD_SCROLL_POINT_DELTA_AXIS_1,
                            FIELD_SCROLL_POINT_DELTA_AXIS_2,
                        )
                    } else {
                        (FIELD_SCROLL_DELTA_AXIS_1, FIELD_SCROLL_DELTA_AXIS_2)
                    };
                    (
                        CGEventGetIntegerValueField(event, v_field),
                        CGEventGetIntegerValueField(event, h_field),
                    )
                };
                let vertical = scroll_to_wire_units(vertical, continuous);
                let horizontal = scroll_to_wire_units(horizontal, continuous);
                if vertical != 0 {
                    hooks::macos_send_packet(super::super::protocol::KvmPacket::MouseWheel {
                        delta: vertical,
                    });
                }
                if horizontal != 0 {
                    hooks::macos_send_packet(super::super::protocol::KvmPacket::MouseWheelH {
                        delta: horizontal,
                    });
                }
                true
            }
            _ => false,
        }
    }

    fn forward_trapped_delta(event: CGEventRef) {
        let (dx, dy) = unsafe {
            (
                CGEventGetIntegerValueField(event, FIELD_MOUSE_DELTA_X) as f64,
                CGEventGetIntegerValueField(event, FIELD_MOUSE_DELTA_Y) as f64,
            )
        };
        let sens = super::super::macos_input_state::pointer_sensitivity();
        let wire = {
            let mut trap = lock_trap();
            trap.virtual_pos = (trap.virtual_pos.0 + dx, trap.virtual_pos.1 + dy);
            let scale = trap.scale_factor;
            trap.scaler
                .points_to_wire(dx as f32, dy as f32, scale, sens)
        };
        let wire = clamp_wire_delta(wire.0, wire.1, MAX_WIRE_DELTA);
        if wire != (0, 0) {
            hooks::macos_send_delta(wire.0, wire.1);
        }
    }

    extern "C" fn tap_callback(
        _proxy: *mut c_void,
        event_type: u32,
        event: CGEventRef,
        _user_info: *mut c_void,
    ) -> CGEventRef {
        if !hooks::macos_has_active_link() {
            return event;
        }
        // Tap disabled by timeout/user input: immediately re-arm (SPEC-36 §5.4).
        if event_type == EV_TAP_DISABLED_TIMEOUT || event_type == EV_TAP_DISABLED_USER {
            TAP_ENABLED.store(false, Ordering::Release);
            let tap = TAP_REF.load(Ordering::Acquire) as *mut c_void;
            if !tap.is_null() {
                unsafe { CGEventTapEnable(tap, true) };
                TAP_ENABLED.store(true, Ordering::Release);
            }
            debug_log::note(|| {
                format!(
                    "MACOS_TAP_REARMED reason={}",
                    if event_type == EV_TAP_DISABLED_TIMEOUT {
                        "timeout"
                    } else {
                        "user_input"
                    }
                )
            });
            return event;
        }

        let user_data = unsafe { CGEventGetIntegerValueField(event, FIELD_EVENT_SOURCE_USER_DATA) };
        if is_self_injected(user_data) {
            return event;
        }

        let suppress = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            handle_event(event_type, event)
        }))
        .unwrap_or_else(|_| {
            let pos = lock_trap().virtual_pos;
            end_trap_local(pos, "tap_callback_panic");
            false
        });

        if suppress {
            std::ptr::null_mut()
        } else {
            event
        }
    }

    fn watchdog_tick() {
        if !hooks::macos_has_active_link() {
            return;
        }
        if !TAP_ENABLED.load(Ordering::Acquire) {
            let tap = TAP_REF.load(Ordering::Acquire) as *mut c_void;
            if !tap.is_null() {
                unsafe { CGEventTapEnable(tap, true) };
                TAP_ENABLED.store(true, Ordering::Release);
                debug_log::note(|| "MACOS_TAP_HEARTBEAT_REARM".to_string());
            }
        }
    }

    pub fn start() {
        if CAPTURE_STARTED.swap(true, Ordering::AcqRel) {
            return;
        }
        THREAD_RUNNING.store(true, Ordering::Release);
        {
            let mut trap = lock_trap();
            trap.chord.clear();
        }
        debug_log::note(|| "MACOS_TAP_START".to_string());

        std::thread::spawn(move || {
            let tap = unsafe {
                CGEventTapCreate(
                    0, // kCGHIDEventTap
                    0, // kCGHeadInsertEventTap
                    0, // kCGEventTapOptionDefault (active filter: can suppress)
                    tap_event_mask(),
                    tap_callback,
                    std::ptr::null_mut(),
                )
            };
            if tap.is_null() {
                THREAD_RUNNING.store(false, Ordering::Release);
                CAPTURE_STARTED.store(false, Ordering::Release);
                // TCC state at the exact moment the tap was refused: the UI
                // probe alone cannot tell "granted but tap raced" from "denied".
                let ax = super::super::commands::macos_platform_probe::accessibility_granted()
                    .unwrap_or(false);
                let im = super::super::commands::macos_platform_probe::input_monitoring_granted()
                    .unwrap_or(false);
                println!("MACOS_TAP_CREATE_FAILED accessibility={ax} input_monitoring={im}");
                debug_log::note(|| {
                    format!("MACOS_TAP_CREATE_FAILED ax={ax} input_monitoring={im}")
                });
                super::super::injector::note_input_blocked(
                    "tap",
                    super::super::injector::BlockReason::AccessibilityDenied,
                );
                return;
            }
            TAP_REF.store(tap as usize, Ordering::Release);
            println!("MACOS_TAP_CREATED");
            debug_log::note(|| "MACOS_TAP_CREATED".to_string());
            unsafe {
                let source = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
                let run_loop = CFRunLoopGetCurrent();
                RUNLOOP.store(run_loop as usize, Ordering::Release);
                if !source.is_null() {
                    CFRunLoopAddSource(run_loop, source, kCFRunLoopCommonModes);
                }
                CGEventTapEnable(tap, true);
                TAP_ENABLED.store(true, Ordering::Release);
                CFRunLoopRun();
                TAP_ENABLED.store(false, Ordering::Release);
                if !source.is_null() {
                    CFRelease(source);
                }
                CFRelease(tap);
            }
            TAP_REF.store(0, Ordering::Release);
            RUNLOOP.store(0, Ordering::Release);
            THREAD_RUNNING.store(false, Ordering::Release);
            CAPTURE_STARTED.store(false, Ordering::Release);
            restore_cursor_association();
            debug_log::note(|| "MACOS_TAP_STOPPED".to_string());
        });

        std::thread::spawn(|| {
            while THREAD_RUNNING.load(Ordering::Acquire) {
                std::thread::sleep(std::time::Duration::from_millis(250));
                watchdog_tick();
            }
        });
    }

    pub fn stop() {
        THREAD_RUNNING.store(false, Ordering::Release);
        let run_loop = RUNLOOP.swap(0, Ordering::AcqRel) as *mut c_void;
        if !run_loop.is_null() {
            unsafe { CFRunLoopStop(run_loop) };
        }
        // Wait for the tap thread to unwind before allowing a fresh start, so a
        // stop/start cycle can never install two taps.
        for _ in 0..50 {
            if !CAPTURE_STARTED.load(Ordering::Acquire) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        CAPTURE_STARTED.store(false, Ordering::Release);
        {
            let mut trap = lock_trap();
            trap.chord.clear();
        }
        hooks::macos_force_release_trap();
        injector::release_all_macos();
        restore_cursor_association();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emergency_chord_matches_macos_and_external_keyboards() {
        let mut chord = EmergencyChord::default();
        chord.track(0xE0, true); // left Ctrl
        chord.track(0xE2, true); // left Option
        assert!(!is_emergency_release(chord));
        chord.track(0x29, true); // Esc
        assert!(is_emergency_release(chord));

        chord.track(0x29, false);
        assert!(!is_emergency_release(chord));

        let mut scroll = EmergencyChord::default();
        scroll.track(0x47, true);
        assert!(is_emergency_release(scroll));

        let mut pause = EmergencyChord::default();
        pause.track(0x48, true);
        assert!(is_emergency_release(pause));

        let mut right_side = EmergencyChord::default();
        right_side.track(0xE4, true);
        right_side.track(0xE6, true);
        right_side.track(0x29, true);
        assert!(is_emergency_release(right_side));
    }

    #[test]
    fn self_injected_events_are_recognized() {
        assert!(is_self_injected(INJECTED_TAG));
        assert!(!is_self_injected(0));
        assert!(!is_self_injected(INJECTED_TAG + 1));
    }

    #[test]
    fn wire_delta_clamping_is_symmetric() {
        assert_eq!(clamp_wire_delta(0, 0, 100), (0, 0));
        assert_eq!(clamp_wire_delta(5000, -5000, 100), (100, -100));
        assert_eq!(clamp_wire_delta(42, -42, 100), (42, -42));
    }

    #[test]
    fn scroll_units_map_windows_notches() {
        assert_eq!(scroll_to_wire_units(3, false), 120);
        assert_eq!(scroll_to_wire_units(-3, false), -120);
        assert_eq!(scroll_to_wire_units(7, true), 7);
        assert_eq!(scroll_to_wire_units(0, false), 0);
    }

    #[test]
    fn modifier_flags_resolve_press_and_release_per_side() {
        // Left Shift press/release.
        assert_eq!(
            modifier_is_down_from_flags(56, FLAG_SHIFT | DEVICE_LSHIFT, false),
            Some(true)
        );
        assert_eq!(modifier_is_down_from_flags(56, 0, false), Some(false));
        // Right Shift held while the left one is released: stays generic-only,
        // so the left key reports "up" and never latches.
        let both = FLAG_SHIFT | DEVICE_LSHIFT | DEVICE_RSHIFT;
        assert_eq!(modifier_is_down_from_flags(56, both, false), Some(true));
        let right_only = FLAG_SHIFT | DEVICE_RSHIFT;
        assert_eq!(
            modifier_is_down_from_flags(56, right_only, false),
            Some(false)
        );
        assert_eq!(
            modifier_is_down_from_flags(60, right_only, false),
            Some(true)
        );
        // Control / Option / Command families.
        assert_eq!(
            modifier_is_down_from_flags(59, FLAG_CONTROL | DEVICE_LCTRL, false),
            Some(true)
        );
        assert_eq!(
            modifier_is_down_from_flags(62, FLAG_CONTROL | DEVICE_RCTRL, false),
            Some(true)
        );
        assert_eq!(
            modifier_is_down_from_flags(58, FLAG_ALTERNATE | DEVICE_LALT, false),
            Some(true)
        );
        assert_eq!(
            modifier_is_down_from_flags(55, FLAG_COMMAND | DEVICE_LCMD, false),
            Some(true)
        );
        // A non-modifier flags event is ignored.
        assert_eq!(modifier_is_down_from_flags(0, FLAG_SHIFT, false), None);
    }

    #[test]
    fn caps_lock_flags_event_toggles_exactly_once_per_press() {
        // Press: AlphaShift went from off -> on.
        assert_eq!(
            modifier_is_down_from_flags(57, FLAG_ALPHA_SHIFT, false),
            Some(true)
        );
        // The physical release keeps the lock on, so it must report "up".
        assert_eq!(
            modifier_is_down_from_flags(57, FLAG_ALPHA_SHIFT, true),
            Some(false)
        );
        // Second press turns the lock off; it is still a fresh press.
        assert_eq!(modifier_is_down_from_flags(57, 0, true), Some(true));
        // A stray repeated flags event with no change is not a new press.
        assert_eq!(modifier_is_down_from_flags(57, 0, false), Some(false));
    }

    #[test]
    fn relative_y_and_return_crossing() {
        let union = (0.0, 100.0, 1000.0, 500.0);
        assert_eq!(along_edge_relative_y((0.0, 350.0), union), 0.5);
        assert_eq!(along_edge_relative_y((0.0, 0.0), union), 0.0);
        assert_eq!(along_edge_relative_y((0.0, 10_000.0), union), 1.0);

        assert!(crossed_bounds((-1.0, 300.0), union, "left", 2.0));
        assert!(crossed_bounds((-2.0, 300.0), union, "left", 2.0));
        assert!(!crossed_bounds((5.0, 300.0), union, "left", 2.0));
        assert!(crossed_bounds((1000.0, 300.0), union, "right", 2.0));
        assert!(crossed_bounds((500.0, 99.0), union, "top", 2.0));
        assert!(crossed_bounds((500.0, 600.0), union, "bottom", 2.0));
        assert!(!crossed_bounds((500.0, 300.0), union, "right", 2.0));
        assert!(!crossed_bounds((500.0, 300.0), union, "diagonal", 2.0));
        assert_eq!(opposite_edge("right"), "left");
        assert_eq!(opposite_edge("left"), "right");
        assert_eq!(opposite_edge("top"), "bottom");
        assert_eq!(opposite_edge("bottom"), "top");
        assert_eq!(opposite_edge("unknown"), "left");
    }
}
