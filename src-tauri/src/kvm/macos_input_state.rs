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
// Pure input primitives
