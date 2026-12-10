//! macOS-owned cross-OS input settings (SPEC-36 §4.2, §4.6).
//!
//! The runtime values are stored here for the macOS adapters (capture and
//! injection). Windows never reads them: `kvm_set_macos_input_settings` is a
//! no-op there, which keeps Windows pointers and keys byte-identical.

use super::keymap::ModifierPolicy;
use std::sync::atomic::{AtomicU32, Ordering};

pub const DEFAULT_POINTER_SENSITIVITY: f32 = 1.0;
pub const MIN_POINTER_SENSITIVITY: f32 = 0.5;
pub const MAX_POINTER_SENSITIVITY: f32 = 2.0;

/// `crossOsModifierMap` policy: `0` = `os_native`, `1` = `physical`.
static MODIFIER_POLICY: AtomicU32 = AtomicU32::new(0);
/// `macPointerSensitivity` stored as `f32` bits.
static POINTER_SENSITIVITY_BITS: AtomicU32 = AtomicU32::new(DEFAULT_POINTER_SENSITIVITY.to_bits());

fn policy_code(policy: ModifierPolicy) -> u32 {
    match policy {
        ModifierPolicy::OsNative => 0,
        ModifierPolicy::Physical => 1,
    }
}

/// Clamps to the documented `0.5 … 2.0` range; non-finite input resets to `1.0`.
pub fn clamp_pointer_sensitivity(raw: f32) -> f32 {
    if !raw.is_finite() {
        return DEFAULT_POINTER_SENSITIVITY;
    }
    raw.clamp(MIN_POINTER_SENSITIVITY, MAX_POINTER_SENSITIVITY)
}

pub fn set_modifier_policy(policy: ModifierPolicy) {
    MODIFIER_POLICY.store(policy_code(policy), Ordering::Release);
}

pub fn modifier_policy() -> ModifierPolicy {
    match MODIFIER_POLICY.load(Ordering::Acquire) {
        1 => ModifierPolicy::Physical,
        _ => ModifierPolicy::OsNative,
    }
}

pub fn set_pointer_sensitivity(raw: f32) {
    POINTER_SENSITIVITY_BITS.store(clamp_pointer_sensitivity(raw).to_bits(), Ordering::Release);
}

pub fn pointer_sensitivity() -> f32 {
    f32::from_bits(POINTER_SENSITIVITY_BITS.load(Ordering::Acquire))
}

/// Applies both settings from the frontend (`kvm_set_macos_input_settings`).
pub fn apply_settings(cross_os_modifier_map: &str, pointer_sensitivity: f32) {
    set_modifier_policy(ModifierPolicy::from_name(cross_os_modifier_map));
    set_pointer_sensitivity(pointer_sensitivity);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitivity_is_clamped_and_recovers_from_non_finite() {
        assert_eq!(clamp_pointer_sensitivity(1.0), 1.0);
        assert_eq!(clamp_pointer_sensitivity(0.1), 0.5);
        assert_eq!(clamp_pointer_sensitivity(9.0), 2.0);
        assert_eq!(clamp_pointer_sensitivity(f32::NAN), 1.0);
        assert_eq!(clamp_pointer_sensitivity(f32::INFINITY), 1.0);
    }

    #[test]
    fn settings_round_trip() {
        apply_settings("physical", 1.75);
        assert_eq!(modifier_policy(), ModifierPolicy::Physical);
        assert_eq!(pointer_sensitivity(), 1.75);

        apply_settings("os_native", 0.25);
        assert_eq!(modifier_policy(), ModifierPolicy::OsNative);
        assert_eq!(pointer_sensitivity(), 0.5);

        apply_settings("unknown", 1.0);
        assert_eq!(modifier_policy(), ModifierPolicy::OsNative);
        assert_eq!(pointer_sensitivity(), 1.0);
    }
}

// ---------------------------------------------------------------------------
// Pure input primitives (compiled and unit-tested on every platform)
// ---------------------------------------------------------------------------

/// Fractional-remainder pointer scaler (SPEC-36 §4.6).
///
/// Wire deltas stay raw physical pixels; macOS logical points are derived with
/// `points = (wire_px / scale_factor) * sensitivity` and the sub-point remainder
/// is carried into the next packet so slow motion is never truncated to zero.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DeltaScaler {
    rem_x: f32,
    rem_y: f32,
}

impl DeltaScaler {
    pub const fn new() -> Self {
        Self {
            rem_x: 0.0,
            rem_y: 0.0,
        }
    }

    pub fn reset(&mut self) {
        self.rem_x = 0.0;
        self.rem_y = 0.0;
    }

    fn accumulate(sum: f32, remainder: &mut f32) -> i32 {
        let total = sum + *remainder;
        if !total.is_finite() {
            *remainder = 0.0;
            return 0;
        }
        let truncated = total.trunc();
        *remainder = total - truncated;
        truncated.clamp(i32::MIN as f32, i32::MAX as f32) as i32
    }

    /// Linked PC (macOS receiver): wire physical pixels -> logical points.
    pub fn wire_to_points(
        &mut self,
        dx: i32,
        dy: i32,
        scale_factor: f32,
        sensitivity: f32,
    ) -> (i32, i32) {
        let factor = scale_factor.clamp(0.5, 8.0);
        let sens = clamp_pointer_sensitivity(sensitivity);
        let px = Self::accumulate(dx as f32 / factor * sens, &mut self.rem_x);
        let py = Self::accumulate(dy as f32 / factor * sens, &mut self.rem_y);
        (px, py)
    }

    /// Main PC (macOS sender): logical points -> wire physical pixels.
    pub fn points_to_wire(
        &mut self,
        dx: f32,
        dy: f32,
        scale_factor: f32,
        sensitivity: f32,
    ) -> (i32, i32) {
        let factor = scale_factor.clamp(0.5, 8.0);
        let sens = clamp_pointer_sensitivity(sensitivity);
        let px = Self::accumulate(dx * factor * sens, &mut self.rem_x);
        let py = Self::accumulate(dy * factor * sens, &mut self.rem_y);
        (px, py)
    }
}

/// macOS native double/triple-click synthesis (`kCGMouseEventClickState`).
pub const CLICK_INTERVAL_MS: u64 = 500;
pub const CLICK_RADIUS_PT: f64 = 5.0;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ClickStateTracker {
    last_down_ms: Option<u64>,
    last_down_pos: (f64, f64),
    last_button: u8,
    count: u8,
}

impl ClickStateTracker {
    pub const fn new() -> Self {
        Self {
            last_down_ms: None,
            last_down_pos: (0.0, 0.0),
            last_button: 0,
            count: 0,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    fn within_click_window(&self, button: u8, pos: (f64, f64), now_ms: u64) -> bool {
        let Some(previous_ms) = self.last_down_ms else {
            return false;
        };
        if self.last_button != button {
            return false;
        }
        if now_ms.saturating_sub(previous_ms) > CLICK_INTERVAL_MS {
            return false;
        }
        let dx = pos.0 - self.last_down_pos.0;
        let dy = pos.1 - self.last_down_pos.1;
        (dx * dx + dy * dy).sqrt() <= CLICK_RADIUS_PT
    }

    /// Records a button-down and returns the click state (1, 2, or 3).
    pub fn on_down(&mut self, button: u8, pos: (f64, f64), now_ms: u64) -> u8 {
        self.count = if self.within_click_window(button, pos, now_ms) {
            self.count.saturating_add(1).min(3)
        } else {
            1
        };
        self.last_down_ms = Some(now_ms);
        self.last_down_pos = pos;
        self.last_button = button;
        self.count
    }

    /// Records a button-up and returns the click state to stamp on it. The
    /// click chain stays open so the next down can extend it to 2 or 3.
    pub fn on_up(&mut self, button: u8, pos: (f64, f64), now_ms: u64) -> u8 {
        if self.within_click_window(button, pos, now_ms) {
            self.count.max(1)
        } else {
            1
        }
    }
}

// CGEventFlags bit values (mirrored so the tracker stays platform-independent).
pub const FLAG_ALPHA_SHIFT: u64 = 0x0001_0000; // Caps Lock
pub const FLAG_SHIFT: u64 = 0x0002_0000;
pub const FLAG_CONTROL: u64 = 0x0004_0000;
pub const FLAG_ALTERNATE: u64 = 0x0008_0000; // Option
pub const FLAG_COMMAND: u64 = 0x0010_0000;

/// Result of feeding one key to [`ModifierStateTracker`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModifierUpdate {
    pub is_modifier: bool,
    pub flags: u64,
    pub caps_locked: bool,
}

/// Tracks held modifier keys and the aggregate `CGEventFlags` mask.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModifierStateTracker {
    flags: u64,
    caps_locked: bool,
    held: Vec<u16>,
}

impl ModifierStateTracker {
    pub const fn new() -> Self {
        Self {
            flags: 0,
            caps_locked: false,
            held: Vec::new(),
        }
    }

    /// `CGEventFlags` bit for a HID modifier usage (page 0x07 `0xE0..=0xE7`).
    pub fn modifier_flag(hid: u16) -> Option<u64> {
        match hid {
            0xE1 | 0xE5 => Some(FLAG_SHIFT),
            0xE0 | 0xE4 => Some(FLAG_CONTROL),
            0xE2 | 0xE6 => Some(FLAG_ALTERNATE),
            0xE3 | 0xE7 => Some(FLAG_COMMAND),
            _ => None,
        }
    }

    pub fn flags(&self) -> u64 {
        self.flags
    }

    pub fn caps_locked(&self) -> bool {
        self.caps_locked
    }

    pub fn held(&self) -> &[u16] {
        &self.held
    }

    /// Applies a modifier press/release. Caps Lock toggles `AlphaShift`.
    pub fn on_key(&mut self, hid: u16, is_down: bool) -> ModifierUpdate {
        if hid == 0x39 {
            if is_down {
                self.caps_locked = !self.caps_locked;
                if self.caps_locked {
                    self.flags |= FLAG_ALPHA_SHIFT;
                } else {
                    self.flags &= !FLAG_ALPHA_SHIFT;
                }
                self.held.push(hid);
            } else {
                self.held.retain(|h| *h != hid);
            }
            return ModifierUpdate {
                is_modifier: true,
                flags: self.flags,
                caps_locked: self.caps_locked,
            };
        }

        let Some(flag) = Self::modifier_flag(hid) else {
            return ModifierUpdate {
                is_modifier: false,
                flags: self.flags,
                caps_locked: self.caps_locked,
            };
        };
        if is_down {
            self.flags |= flag;
            if !self.held.contains(&hid) {
                self.held.push(hid);
            }
        } else {
            self.flags &= !flag;
            self.held.retain(|h| *h != hid);
        }
        ModifierUpdate {
            is_modifier: true,
            flags: self.flags,
            caps_locked: self.caps_locked,
        }
    }

    /// Clears modifiers and returns every held modifier (for key-up replay).
    pub fn release_all(&mut self) -> Vec<u16> {
        let held = std::mem::take(&mut self.held);
        self.flags &= !(FLAG_SHIFT | FLAG_CONTROL | FLAG_ALTERNATE | FLAG_COMMAND);
        if !self.caps_locked {
            self.flags &= !FLAG_ALPHA_SHIFT;
        }
        held
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }
}

#[cfg(test)]
mod input_state_tests {
    use super::*;

    #[test]
    fn wire_to_points_normalizes_retina_and_applies_sensitivity() {
        let mut scaler = DeltaScaler::new();
        assert_eq!(scaler.wire_to_points(10, 10, 2.0, 1.0), (5, 5));
        assert_eq!(scaler.wire_to_points(-10, -10, 2.0, 1.0), (-5, -5));
        let mut fast = DeltaScaler::new();
        assert_eq!(fast.wire_to_points(10, 0, 2.0, 2.0), (10, 0));
        let mut slow = DeltaScaler::new();
        assert_eq!(slow.wire_to_points(10, 0, 1.0, 0.5), (5, 0));
        let mut legacy = DeltaScaler::new();
        assert_eq!(legacy.wire_to_points(4, 3, 1.0, 1.0), (4, 3));
    }

    #[test]
    fn sub_point_deltas_accumulate_instead_of_vanishing() {
        let mut scaler = DeltaScaler::new();
        let mut total = 0;
        for _ in 0..4 {
            total += scaler.wire_to_points(1, 0, 2.0, 1.0).0;
        }
        assert_eq!(total, 2);
        scaler.reset();
        let mut negative = 0;
        for _ in 0..4 {
            negative += scaler.wire_to_points(-1, 0, 2.0, 1.0).0;
        }
        assert_eq!(negative, -2);
        scaler.reset();
        assert_eq!(scaler.wire_to_points(0, 0, 2.0, 1.0), (0, 0));
    }

    #[test]
    fn points_to_wire_scales_by_retina_factor_and_sensitivity() {
        let mut scaler = DeltaScaler::new();
        assert_eq!(scaler.points_to_wire(5.0, 5.0, 2.0, 1.0), (10, 10));
        scaler.reset();
        assert_eq!(scaler.points_to_wire(5.0, 0.0, 1.0, 0.5), (2, 0));
        scaler.reset();
        assert_eq!(scaler.points_to_wire(5.0, 0.0, 1.0, 2.0), (10, 0));
        scaler.reset();
        assert_eq!(scaler.points_to_wire(10.0, 0.0, 0.0, 1.0), (5, 0));
    }

    #[test]
    fn scaler_rejects_non_finite_input() {
        let mut scaler = DeltaScaler::new();
        assert_eq!(
            scaler.points_to_wire(f32::NAN, f32::INFINITY, 2.0, 1.0),
            (0, 0)
        );
        assert_eq!(scaler.wire_to_points(5, 5, 2.0, 1.0), (2, 2));
    }

    #[test]
    fn receiver_batch_scaling_converts_wire_pixels_once() {
        // One aggregated batch from a Retina Main PC: 2 wire px = 1 logical pt,
        // and the result must not be divided again downstream.
        let mut scaler = DeltaScaler::new();
        assert_eq!(scaler.wire_to_points(1200, -800, 2.0, 1.0), (600, -400));
        // A non-Retina batch passes through untouched.
        scaler.reset();
        assert_eq!(scaler.wire_to_points(1200, -800, 1.0, 1.0), (1200, -800));
        // An unreported scale (None -> 1.0) never amplifies movement.
        scaler.reset();
        assert_eq!(scaler.wire_to_points(9, 9, 1.0, 1.0), (9, 9));
    }

    #[test]
    fn click_state_counts_double_and_triple_clicks() {
        let mut clicks = ClickStateTracker::new();
        assert_eq!(clicks.on_down(1, (10.0, 10.0), 1_000), 1);
        assert_eq!(clicks.on_up(1, (10.0, 10.0), 1_050), 1);
        assert_eq!(clicks.on_down(1, (10.5, 10.0), 1_400), 2);
        assert_eq!(clicks.on_up(1, (10.5, 10.0), 1_450), 2);
        assert_eq!(clicks.on_down(1, (11.0, 10.0), 1_800), 3);
        assert_eq!(clicks.on_up(1, (11.0, 10.0), 1_850), 3);
        assert_eq!(clicks.on_down(1, (11.0, 10.0), 2_200), 3);
        clicks.reset();
    }

    #[test]
    fn click_state_resets_on_time_button_or_position_change() {
        let mut clicks = ClickStateTracker::new();
        assert_eq!(clicks.on_down(1, (10.0, 10.0), 1_000), 1);
        assert_eq!(clicks.on_down(1, (10.0, 10.0), 2_000), 1);
        assert_eq!(clicks.on_down(1, (40.0, 40.0), 2_100), 1);
        assert_eq!(clicks.on_down(2, (40.0, 40.0), 2_200), 1);
        assert_eq!(clicks.on_up(2, (80.0, 80.0), 2_250), 1);
    }

    #[test]
    fn modifier_tracker_tracks_flags_and_release_all() {
        let mut mods = ModifierStateTracker::new();
        assert!(!mods.on_key(0x04, true).is_modifier);
        assert_eq!(mods.flags(), 0);

        let update = mods.on_key(0xE3, true);
        assert!(update.is_modifier);
        assert_eq!(update.flags, FLAG_COMMAND);
        let update = mods.on_key(0xE1, true);
        assert_eq!(update.flags, FLAG_COMMAND | FLAG_SHIFT);
        assert_eq!(mods.held(), [0xE3, 0xE1]);

        let update = mods.on_key(0xE3, false);
        assert_eq!(update.flags, FLAG_SHIFT);

        let released = mods.release_all();
        assert_eq!(released, vec![0xE1]);
        assert_eq!(mods.flags(), 0);
        assert!(mods.held().is_empty());
    }

    #[test]
    fn caps_lock_toggles_alpha_shift_and_survives_release_all() {
        let mut mods = ModifierStateTracker::new();
        assert!(mods.on_key(0x39, true).caps_locked);
        assert_eq!(mods.flags(), FLAG_ALPHA_SHIFT);
        mods.on_key(0x39, false);
        assert!(mods.caps_locked());
        assert!(mods.release_all().is_empty());
        assert_eq!(mods.flags(), FLAG_ALPHA_SHIFT);
        mods.on_key(0x39, true);
        assert!(!mods.caps_locked());
        assert_eq!(mods.flags(), 0);
        mods.on_key(0x39, false);
        assert!(mods.release_all().is_empty());
    }

    #[test]
    fn modifier_flag_matrix_covers_both_sides() {
        for (hid, flag) in [
            (0xE0, FLAG_CONTROL),
            (0xE4, FLAG_CONTROL),
            (0xE1, FLAG_SHIFT),
            (0xE5, FLAG_SHIFT),
            (0xE2, FLAG_ALTERNATE),
            (0xE6, FLAG_ALTERNATE),
            (0xE3, FLAG_COMMAND),
            (0xE7, FLAG_COMMAND),
        ] {
            assert_eq!(ModifierStateTracker::modifier_flag(hid), Some(flag));
        }
        assert_eq!(ModifierStateTracker::modifier_flag(0x04), None);
    }
}
