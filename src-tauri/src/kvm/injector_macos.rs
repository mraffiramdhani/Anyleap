//! macOS input injection — the MacBook as a **Linked PC** (SPEC-36 §5.3).
//!
//! Every synthesized event is created from a CoreGraphics HID-system event source
//! and stamped with [`INJECTED_TAG`] (`kCGEventSourceUserData`) so the local
//! `CGEventTap` in `hooks_macos` can recognize and ignore its own injections
//! (ADR-0009 §3). All non-CG logic (scaling, click state, modifier flags) lives in
//! `macos_input_state`, which is unit-tested on every platform.

// --- cross-platform surface (dispatched by `injector.rs`) ---

pub fn inject_mouse_move_absolute(x: i32, y: i32) -> bool {
    #[cfg(target_os = "macos")]
    {
        imp::inject_mouse_move_absolute(x, y)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (x, y);
        false
    }
}

pub fn inject_mouse_delta(dx: i32, dy: i32) {
    #[cfg(target_os = "macos")]
    imp::inject_mouse_delta(dx, dy);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (dx, dy);
    }
}

pub fn set_cursor_position(x: i32, y: i32) {
    #[cfg(target_os = "macos")]
    imp::set_cursor_position(x, y);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (x, y);
    }
}

pub fn inject_mouse_button(button: u8, is_down: bool) -> (u32, u32) {
    #[cfg(target_os = "macos")]
    {
        imp::inject_mouse_button(button, is_down)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (button, is_down);
        (0, 0)
    }
}

pub fn inject_mouse_wheel(delta: i32) {
    #[cfg(target_os = "macos")]
    imp::inject_mouse_wheel(delta);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = delta;
    }
}

pub fn inject_mouse_wheel_h(delta: i32) {
    #[cfg(target_os = "macos")]
    imp::inject_mouse_wheel_h(delta);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = delta;
    }
}

pub fn inject_key(
    key_code: u16,
    scan_code: u16,
    is_down: bool,
    extended: bool,
    hid_usage: Option<u16>,
) -> (u32, u32) {
    #[cfg(target_os = "macos")]
    {
        imp::inject_key(key_code, scan_code, is_down, extended, hid_usage)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (key_code, scan_code, is_down, extended, hid_usage);
        (0, 0)
    }
}

pub fn release_all() {
    #[cfg(target_os = "macos")]
    imp::release_all();
}

pub fn set_target_monitor(monitors: &[super::monitors::MonitorDisplay], x: i32, y: i32) {
    #[cfg(target_os = "macos")]
    imp::set_target_monitor(monitors, x, y);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (monitors, x, y);
    }
}

pub fn scale_wire_delta(dx: i32, dy: i32) -> (i32, i32) {
    #[cfg(target_os = "macos")]
    {
        imp::scale_wire_delta(dx, dy)
    }
    #[cfg(not(target_os = "macos"))]
    {
        (dx, dy)
    }
}

pub fn reset_state() {
    #[cfg(target_os = "macos")]
    imp::reset_state();
}

pub fn get_cursor_pos() -> Option<(i32, i32)> {
    #[cfg(target_os = "macos")]
    {
        imp::get_cursor_pos()
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// `kCGEventSourceUserData` magic: `"ALKV"`.
pub const INJECTED_TAG: i64 = 0x414C_4B56;

// --- macOS implementation ---

#[cfg(target_os = "macos")]
mod imp {
    use super::super::capabilities;
    use super::super::injector::{note_input_blocked, BlockReason};
    use super::super::keymap::{hid_to_mac_cgkeycode, remap_modifiers, win_scancode_to_hid};
    use super::super::macos_input_state::{
        self, ClickStateTracker, DeltaScaler, ModifierStateTracker,
    };
    use super::super::monitors::{effective_scale_at, MonitorDisplay};
    use super::INJECTED_TAG;
    use core_graphics::display::CGDisplay;
    use core_graphics::event::{
        CGEvent, CGEventFlags, CGEventTapLocation, CGEventType, CGMouseButton, EventField,
    };
    use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
    use core_graphics::geometry::CGPoint;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Mutex;

    /// `MOUSEEVENTF_*`-style button bits tracked while dragging.
    const BUTTON_LEFT: u8 = 1;
    const BUTTON_RIGHT: u8 = 2;
    const BUTTON_MIDDLE: u8 = 4;

    struct InjectorState {
        cursor: (f64, f64),
        bounds: (f64, f64, f64, f64),
        buttons_down: u8,
        scale_factor: f32,
        scaler: DeltaScaler,
        clicks: ClickStateTracker,
        modifiers: ModifierStateTracker,
    }

    const INITIAL_STATE: InjectorState = InjectorState {
        cursor: (0.0, 0.0),
        bounds: (0.0, 0.0, 1920.0, 1080.0),
        buttons_down: 0,
        scale_factor: 1.0,
        scaler: DeltaScaler::new(),
        clicks: ClickStateTracker::new(),
        modifiers: ModifierStateTracker::new(),
    };

    static STATE: Mutex<InjectorState> = Mutex::new(INITIAL_STATE);
    static LAST_PRECHECK_MS: AtomicU64 = AtomicU64::new(0);
    const PRECHECK_INTERVAL_MS: u64 = 2000;

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> bool;
    }

    #[link(name = "Carbon", kind = "framework")]
    extern "C" {
        fn IsSecureEventInputEnabled() -> bool;
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventCreateScrollWheelEvent2(
            source: *const c_void,
            units: u32,
            wheel_count: u32,
            wheel1: i32,
            wheel2: i32,
            wheel3: i32,
        ) -> *mut c_void;
        fn CGEventPost(location: u32, event: *mut c_void);
        fn CGEventSetIntegerValueField(event: *mut c_void, field: u32, value: i64);
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(cf: *const c_void);
    }

    fn lock_state() -> std::sync::MutexGuard<'static, InjectorState> {
        STATE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn now_ms() -> u64 {
        super::super::debug_log::now_us() / 1000
    }

    fn event_source() -> Option<CGEventSource> {
        CGEventSource::new(CGEventSourceStateID::HIDSystemState).ok()
    }

    fn stamp(event: &CGEvent) {
        event.set_integer_value_field(EventField::EVENT_SOURCE_USER_DATA, INJECTED_TAG);
    }

    fn dragged_type(buttons: u8) -> CGEventType {
        if buttons & BUTTON_LEFT != 0 {
            CGEventType::LeftMouseDragged
        } else if buttons & BUTTON_RIGHT != 0 {
            CGEventType::RightMouseDragged
        } else {
            CGEventType::OtherMouseDragged
        }
    }

    /// Button carried by a drag event; must match the one held down or macOS
    /// drops the drag.
    fn drag_button(buttons: u8) -> CGMouseButton {
        if buttons & BUTTON_LEFT != 0 {
            CGMouseButton::Left
        } else if buttons & BUTTON_RIGHT != 0 {
            CGMouseButton::Right
        } else if buttons & BUTTON_MIDDLE != 0 {
            CGMouseButton::Center
        } else {
            CGMouseButton::Left
        }
    }

    /// Posts a move/drag event at `pos`, carrying the delta the peer sent.
    fn post_move(pos: CGPoint, dx: i32, dy: i32, buttons: u8) {
        let kind = if buttons == 0 {
            CGEventType::MouseMoved
        } else {
            dragged_type(buttons)
        };
        let Some(source) = event_source() else {
            return;
        };
        if let Ok(event) = CGEvent::new_mouse_event(source, kind, pos, drag_button(buttons)) {
            event.set_integer_value_field(EventField::MOUSE_EVENT_DELTA_X, dx as i64);
            event.set_integer_value_field(EventField::MOUSE_EVENT_DELTA_Y, dy as i64);
            stamp(&event);
            event.post(CGEventTapLocation::HID);
        }
    }

    fn button_bit(button: u8) -> u8 {
        match button {
            1 => BUTTON_LEFT,
            2 => BUTTON_RIGHT,
            3 => BUTTON_MIDDLE,
            _ => 0,
        }
    }

    fn button_types(button: u8, is_down: bool) -> Option<(CGEventType, CGMouseButton)> {
        match (button, is_down) {
            (1, true) => Some((CGEventType::LeftMouseDown, CGMouseButton::Left)),
            (1, false) => Some((CGEventType::LeftMouseUp, CGMouseButton::Left)),
            (2, true) => Some((CGEventType::RightMouseDown, CGMouseButton::Right)),
            (2, false) => Some((CGEventType::RightMouseUp, CGMouseButton::Right)),
            (3, true) => Some((CGEventType::OtherMouseDown, CGMouseButton::Center)),
            (3, false) => Some((CGEventType::OtherMouseUp, CGMouseButton::Center)),
            _ => None,
        }
    }

    /// Bounds and scale of the monitor under `(x, y)`; `None` when the list is
    /// empty (keep the previous cache).
    fn monitor_bounds_at(
        monitors: &[MonitorDisplay],
        x: f64,
        y: f64,
    ) -> Option<((f64, f64, f64, f64), f32)> {
        let monitor = monitors
            .iter()
            .find(|m| {
                x >= m.x as f64
                    && x < (m.x + m.width) as f64
                    && y >= m.y as f64
                    && y < (m.y + m.height) as f64
            })
            .or_else(|| monitors.iter().find(|m| m.is_primary))?;
        Some((
            (
                monitor.x as f64,
                monitor.y as f64,
                monitor.width as f64,
                monitor.height as f64,
            ),
            effective_scale_at(monitors, x as i32, y as i32),
        ))
    }

    fn clamp_to_bounds(cursor: (f64, f64), bounds: (f64, f64, f64, f64)) -> (f64, f64) {
        let (bx, by, bw, bh) = bounds;
        (
            cursor.0.clamp(bx, bx + (bw - 1.0).max(0.0)),
            cursor.1.clamp(by, by + (bh - 1.0).max(0.0)),
        )
    }

    pub fn set_target_monitor(monitors: &[MonitorDisplay], x: i32, y: i32) {
        let Some((bounds, scale)) = monitor_bounds_at(monitors, x as f64, y as f64) else {
            return;
        };
        let mut state = lock_state();
        state.bounds = bounds;
        state.scale_factor = scale;
    }

    pub fn scale_wire_delta(dx: i32, dy: i32) -> (i32, i32) {
        let mut state = lock_state();
        let sens = macos_input_state::pointer_sensitivity();
        let scale = state.scale_factor;
        state.scaler.wire_to_points(dx, dy, scale, sens)
    }

    pub fn reset_state() {
        let mut state = lock_state();
        state.cursor = (0.0, 0.0);
        state.buttons_down = 0;
        state.scaler.reset();
        state.clicks.reset();
        state.modifiers.reset();
        state.scale_factor = 1.0;
    }

    pub fn set_cursor_position(x: i32, y: i32) {
        let (pos, mask) = {
            let mut state = lock_state();
            let pos = clamp_to_bounds((x as f64, y as f64), state.bounds);
            state.cursor = pos;
            state.scaler.reset();
            (pos, state.buttons_down)
        };
        let _ = CGDisplay::warp_mouse_cursor_position(CGPoint::new(pos.0, pos.1));
        let _ = CGDisplay::associate_mouse_and_mouse_cursor_position(true);
        post_move(CGPoint::new(pos.0, pos.1), 0, 0, mask);
    }

    pub fn inject_mouse_move_absolute(x: i32, y: i32) -> bool {
        set_cursor_position(x, y);
        true
    }

    pub fn inject_mouse_delta(dx: i32, dy: i32) {
        let (pos, px, py, mask) = {
            let mut state = lock_state();
            let sens = macos_input_state::pointer_sensitivity();
            let scale_factor = state.scale_factor;
            let (px, py) = state.scaler.wire_to_points(dx, dy, scale_factor, sens);
            let next = clamp_to_bounds(
                (state.cursor.0 + px as f64, state.cursor.1 + py as f64),
                state.bounds,
            );
            let moved = next != state.cursor;
            state.cursor = next;
            (
                next,
                if moved { px } else { 0 },
                if moved { py } else { 0 },
                state.buttons_down,
            )
        };
        if px == 0 && py == 0 {
            return;
        }
        let _ = CGDisplay::warp_mouse_cursor_position(CGPoint::new(pos.0, pos.1));
        let _ = CGDisplay::associate_mouse_and_mouse_cursor_position(true);
        post_move(CGPoint::new(pos.0, pos.1), px, py, mask);
    }

    pub fn inject_mouse_button(button: u8, is_down: bool) -> (u32, u32) {
        let bit = button_bit(button);
        if bit == 0 {
            return (0, 0);
        }
        let (pos, click_state, flags) = {
            let mut state = lock_state();
            if is_down {
                state.buttons_down |= bit;
            } else {
                state.buttons_down &= !bit;
            }
            let pos = state.cursor;
            let now = now_ms();
            let click_state = if is_down {
                state.clicks.on_down(button, pos, now)
            } else {
                state.clicks.on_up(button, pos, now)
            };
            (pos, click_state, state.modifiers.flags())
        };

        let Some((kind, cg_button)) = button_types(button, is_down) else {
            return (0, 0);
        };
        let Some(source) = event_source() else {
            return (0, 0);
        };
        match CGEvent::new_mouse_event(source, kind, CGPoint::new(pos.0, pos.1), cg_button) {
            Ok(event) => {
                event.set_integer_value_field(
                    EventField::MOUSE_EVENT_CLICK_STATE,
                    click_state as i64,
                );
                event.set_flags(CGEventFlags::from_bits_truncate(flags));
                stamp(&event);
                event.post(CGEventTapLocation::HID);
                (1, 0)
            }
            Err(_) => (0, 0),
        }
    }

    fn post_scroll(wheel1: i32, wheel2: i32) {
        // kCGScrollEventUnitLine == 1; y is wheel1, x is wheel2.
        let units = 1u32;
        unsafe {
            let event =
                CGEventCreateScrollWheelEvent2(std::ptr::null(), units, 2, wheel1, wheel2, 0);
            if event.is_null() {
                return;
            }
            CGEventSetIntegerValueField(event, EventField::EVENT_SOURCE_USER_DATA, INJECTED_TAG);
            CGEventPost(0 /* kCGHIDEventTap */, event);
            CFRelease(event);
        }
    }

    fn wheel_lines(delta: i32) -> i32 {
        // Windows sends ±120 per notch; macOS scroll lines are ~1/3 of that.
        let lines = (delta as f64 / 40.0).round() as i32;
        if lines == 0 && delta != 0 {
            delta.signum()
        } else {
            lines
        }
    }

    pub fn inject_mouse_wheel(delta: i32) {
        precheck_blocked("wheel");
        post_scroll(-wheel_lines(delta), 0);
    }

    pub fn inject_mouse_wheel_h(delta: i32) {
        precheck_blocked("wheel_h");
        post_scroll(0, -wheel_lines(delta));
    }

    pub fn inject_key(
        key_code: u16,
        scan_code: u16,
        is_down: bool,
        extended: bool,
        hid_usage: Option<u16>,
    ) -> (u32, u32) {
        precheck_blocked("key");
        let Some(hid) = hid_usage.or_else(|| win_scancode_to_hid(scan_code, extended, key_code))
        else {
            return (0, 0);
        };
        // macOS owns the cross-OS remap; same-OS links are a no-op.
        let hid = remap_modifiers(
            hid,
            capabilities::peer_platform(),
            macos_input_state::modifier_policy(),
        );
        let Some(cg_keycode) = hid_to_mac_cgkeycode(hid) else {
            return (0, 0);
        };

        let (is_modifier, flags, is_caps) = {
            let mut state = lock_state();
            let update = state.modifiers.on_key(hid, is_down);
            (update.is_modifier, update.flags, update.caps_locked)
        };

        let Some(source) = event_source() else {
            return (0, 0);
        };
        match CGEvent::new_keyboard_event(source, cg_keycode, is_down) {
            Ok(event) => {
                if is_modifier || is_caps {
                    event.set_type(CGEventType::FlagsChanged);
                }
                event.set_flags(CGEventFlags::from_bits_truncate(flags));
                stamp(&event);
                event.post(CGEventTapLocation::HID);
                (1, 0)
            }
            Err(_) => (0, 0),
        }
    }

    pub fn release_all() {
        let (held, flags) = {
            let mut state = lock_state();
            state.buttons_down = 0;
            state.clicks.reset();
            let held = state.modifiers.release_all();
            (held, state.modifiers.flags())
        };
        for hid in held {
            let Some(cg_keycode) = hid_to_mac_cgkeycode(hid) else {
                continue;
            };
            let Some(source) = event_source() else {
                continue;
            };
            if let Ok(event) = CGEvent::new_keyboard_event(source, cg_keycode, false) {
                if ModifierStateTracker::modifier_flag(hid).is_some() || hid == 0x39 {
                    event.set_type(CGEventType::FlagsChanged);
                }
                event.set_flags(CGEventFlags::from_bits_truncate(flags));
                stamp(&event);
                event.post(CGEventTapLocation::HID);
            }
        }
    }

    pub fn get_cursor_pos() -> Option<(i32, i32)> {
        let cursor = lock_state().cursor;
        Some((cursor.0 as i32, cursor.1 as i32))
    }

    /// Rate-limited (2 s) Accessibility / Secure Event Input precheck per SPEC-36 §5.3.
    fn precheck_blocked(kind: &str) {
        let now = now_ms();
        let last = LAST_PRECHECK_MS.load(Ordering::Relaxed);
        if now.saturating_sub(last) < PRECHECK_INTERVAL_MS {
            return;
        }
        LAST_PRECHECK_MS.store(now, Ordering::Relaxed);
        if !unsafe { AXIsProcessTrusted() } {
            note_input_blocked(kind, BlockReason::AccessibilityDenied);
            return;
        }
        if unsafe { IsSecureEventInputEnabled() } {
            note_input_blocked(kind, BlockReason::SecureInput);
        }
    }
}
