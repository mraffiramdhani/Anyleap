//! Canonical cross-OS keyboard keymap (SPEC-36 §4.2, ADR-0009 §1).
//!
//! A physical key is identified on the wire by a USB HID Keyboard/Keypad usage
//! (Usage Page `0x07`). This module is pure and compiled on every platform so
//! the tables are unit-tested on Windows, macOS, and Linux.
//!
//! Ownership rules (see ADR-0009):
//! - Windows never calls [`remap_modifiers`] and never reads a modifier policy;
//!   it keeps injecting the legacy `key_code`/`scan_code`/`extended` fields.
//! - Only the macOS adapters (sender and receiver) call [`remap_modifiers`], and
//!   only when the peer is Windows. Same-OS links never remap.

/// Operating system of one end of a Computer Link session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Windows,
    MacOs,
    Linux,
}

impl Platform {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::MacOs => "macos",
            Self::Linux => "linux",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "windows" | "win" => Some(Self::Windows),
            "macos" | "mac" | "darwin" | "osx" => Some(Self::MacOs),
            "linux" => Some(Self::Linux),
            _ => None,
        }
    }
}

/// macOS-owned cross-OS modifier mapping policy (`crossOsModifierMap`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ModifierPolicy {
    /// Windows `Ctrl` ↔ macOS `Command`, Windows `Win` ↔ macOS `Control`;
    /// `Alt` ↔ `Option` 1:1.
    #[default]
    OsNative,
    /// Strict 1:1 physical mapping; no remap is applied.
    Physical,
}

impl ModifierPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OsNative => "os_native",
            Self::Physical => "physical",
        }
    }

    pub fn from_name(name: &str) -> Self {
        match name.trim().to_ascii_lowercase().as_str() {
            "physical" => Self::Physical,
            _ => Self::OsNative,
        }
    }
}

/// USB HID usage for one key.
#[derive(Debug, Clone, Copy)]
struct HidKey {
    hid: u16,
    /// Windows `(scan_code, extended, vk)` triple, when the key exists there.
    win: Option<(u16, bool, u16)>,
    /// macOS `CGKeyCode` used for the primary (ANSI) mapping.
    cg: Option<u16>,
}

const fn key(hid: u16, scan: u16, extended: bool, vk: u16, cg: Option<u16>) -> HidKey {
    HidKey {
        hid,
        win: Some((scan, extended, vk)),
        cg,
    }
}

/// Canonical key table: USB HID usage page 0x07.
///
/// `win` carries the Windows Set-1 scan code, the `extended` flag, and the
/// virtual-key code. `cg` carries the macOS CoreGraphics key code.
#[rustfmt::skip]
static KEYS: &[HidKey] = &[
    // Letters (HID 0x04..=0x1D)
    key(0x04, 0x1E, false, 0x41, Some(0x00)), // A
    key(0x05, 0x30, false, 0x42, Some(0x0B)), // B
    key(0x06, 0x2E, false, 0x43, Some(0x08)), // C
    key(0x07, 0x20, false, 0x44, Some(0x02)), // D
    key(0x08, 0x12, false, 0x45, Some(0x0E)), // E
    key(0x09, 0x21, false, 0x46, Some(0x03)), // F
    key(0x0A, 0x22, false, 0x47, Some(0x05)), // G
    key(0x0B, 0x23, false, 0x48, Some(0x04)), // H
    key(0x0C, 0x17, false, 0x49, Some(0x22)), // I
    key(0x0D, 0x24, false, 0x4A, Some(0x26)), // J
    key(0x0E, 0x25, false, 0x4B, Some(0x28)), // K
    key(0x0F, 0x26, false, 0x4C, Some(0x25)), // L
    key(0x10, 0x32, false, 0x4D, Some(0x2E)), // M
    key(0x11, 0x31, false, 0x4E, Some(0x2D)), // N
    key(0x12, 0x18, false, 0x4F, Some(0x1F)), // O
    key(0x13, 0x19, false, 0x50, Some(0x23)), // P
    key(0x14, 0x10, false, 0x51, Some(0x0C)), // Q
    key(0x15, 0x13, false, 0x52, Some(0x0F)), // R
    key(0x16, 0x1F, false, 0x53, Some(0x01)), // S
    key(0x17, 0x14, false, 0x54, Some(0x11)), // T
    key(0x18, 0x16, false, 0x55, Some(0x20)), // U
    key(0x19, 0x2F, false, 0x56, Some(0x09)), // V
    key(0x1A, 0x11, false, 0x57, Some(0x0D)), // W
    key(0x1B, 0x2D, false, 0x58, Some(0x07)), // X
    key(0x1C, 0x15, false, 0x59, Some(0x10)), // Y
    key(0x1D, 0x2C, false, 0x5A, Some(0x06)), // Z
    // Digits (HID 0x1E..=0x27)
    key(0x1E, 0x02, false, 0x31, Some(0x12)), // 1
    key(0x1F, 0x03, false, 0x32, Some(0x13)), // 2
    key(0x20, 0x04, false, 0x33, Some(0x14)), // 3
    key(0x21, 0x05, false, 0x34, Some(0x15)), // 4
    key(0x22, 0x06, false, 0x35, Some(0x17)), // 5
    key(0x23, 0x07, false, 0x36, Some(0x16)), // 6
    key(0x24, 0x08, false, 0x37, Some(0x1A)), // 7
    key(0x25, 0x09, false, 0x38, Some(0x1C)), // 8
    key(0x26, 0x0A, false, 0x39, Some(0x19)), // 9
    key(0x27, 0x0B, false, 0x30, Some(0x1D)), // 0
    // Control & whitespace
    key(0x28, 0x1C, false, 0x0D, Some(0x24)), // Enter
    key(0x29, 0x01, false, 0x1B, Some(0x35)), // Esc
    key(0x2A, 0x0E, false, 0x08, Some(0x33)), // Backspace
    key(0x2B, 0x0F, false, 0x09, Some(0x30)), // Tab
    key(0x2C, 0x39, false, 0x20, Some(0x31)), // Space
    // ANSI symbols
    key(0x2D, 0x0C, false, 0xBD, Some(0x1B)), // -
    key(0x2E, 0x0D, false, 0xBB, Some(0x18)), // =
    key(0x2F, 0x1A, false, 0xDB, Some(0x21)), // [
    key(0x30, 0x1B, false, 0xDD, Some(0x1E)), // ]
    key(0x31, 0x2B, false, 0xDC, Some(0x2A)), // backslash
    key(0x33, 0x27, false, 0xBA, Some(0x29)), // ;
    key(0x34, 0x28, false, 0xDE, Some(0x27)), // '
    key(0x35, 0x29, false, 0xC0, Some(0x32)), // grave
    key(0x36, 0x33, false, 0xBC, Some(0x2B)), // ,
    key(0x37, 0x34, false, 0xBE, Some(0x2F)), // .
    key(0x38, 0x35, false, 0xBF, Some(0x2C)), // /
    key(0x64, 0x56, false, 0xE2, None),       // ISO 102nd key (non-US backslash)
    // Lock keys
    key(0x39, 0x3A, false, 0x14, Some(0x39)), // Caps Lock
    key(0x47, 0x46, false, 0x91, None),       // Scroll Lock
    key(0x53, 0x45, false, 0x90, None),       // Num Lock
    key(0x48, 0x45, true, 0x13, None),        // Pause / Break
    // Function keys (HID 0x3A..=0x45, then 0x68..=0x6F)
    key(0x3A, 0x3B, false, 0x70, Some(0x7A)), // F1
    key(0x3B, 0x3C, false, 0x71, Some(0x78)), // F2
    key(0x3C, 0x3D, false, 0x72, Some(0x63)), // F3
    key(0x3D, 0x3E, false, 0x73, Some(0x76)), // F4
    key(0x3E, 0x3F, false, 0x74, Some(0x60)), // F5
    key(0x3F, 0x40, false, 0x75, Some(0x61)), // F6
    key(0x40, 0x41, false, 0x76, Some(0x62)), // F7
    key(0x41, 0x42, false, 0x77, Some(0x64)), // F8
    key(0x42, 0x43, false, 0x78, Some(0x65)), // F9
    key(0x43, 0x44, false, 0x79, Some(0x6D)), // F10
    key(0x44, 0x57, false, 0x7A, Some(0x67)), // F11
    key(0x45, 0x58, false, 0x7B, Some(0x6F)), // F12
    key(0x68, 0x64, false, 0x7C, Some(0x69)), // F13
    key(0x69, 0x65, false, 0x7D, Some(0x6B)), // F14
    key(0x6A, 0x66, false, 0x7E, Some(0x71)), // F15
    key(0x6B, 0x67, false, 0x7F, Some(0x6A)), // F16
    key(0x6C, 0x68, false, 0x80, Some(0x40)), // F17
    key(0x6D, 0x69, false, 0x81, Some(0x4F)), // F18
    key(0x6E, 0x6A, false, 0x82, Some(0x50)), // F19
    key(0x6F, 0x6B, false, 0x83, Some(0x5A)), // F20
    // Navigation cluster (extended)
    key(0x46, 0x37, true, 0x2C, None),        // Print Screen
    key(0x49, 0x52, true, 0x2D, Some(0x72)),  // Insert
    key(0x4A, 0x47, true, 0x24, Some(0x73)),  // Home
    key(0x4B, 0x49, true, 0x21, Some(0x74)),  // Page Up
    key(0x4C, 0x53, true, 0x2E, Some(0x75)),  // Delete
    key(0x4D, 0x4F, true, 0x23, Some(0x77)),  // End
    key(0x4E, 0x51, true, 0x22, Some(0x79)),  // Page Down
    key(0x4F, 0x4D, true, 0x27, Some(0x7C)),  // Right
    key(0x50, 0x4B, true, 0x25, Some(0x7B)),  // Left
    key(0x51, 0x50, true, 0x28, Some(0x7D)),  // Down
    key(0x52, 0x48, true, 0x26, Some(0x7E)),  // Up
    // Keypad
    key(0x54, 0x35, true, 0x6F, Some(0x4B)),  // KP /
    key(0x55, 0x37, false, 0x6A, Some(0x43)), // KP *
    key(0x56, 0x4A, false, 0x6D, Some(0x4E)), // KP -
    key(0x57, 0x4E, false, 0x6B, Some(0x45)), // KP +
    key(0x58, 0x1C, true, 0x0D, Some(0x4C)),  // KP Enter
    key(0x59, 0x4F, false, 0x61, Some(0x53)), // KP 1
    key(0x5A, 0x50, false, 0x62, Some(0x54)), // KP 2
    key(0x5B, 0x51, false, 0x63, Some(0x55)), // KP 3
    key(0x5C, 0x4B, false, 0x64, Some(0x56)), // KP 4
    key(0x5D, 0x4C, false, 0x65, Some(0x57)), // KP 5
    key(0x5E, 0x4D, false, 0x66, Some(0x58)), // KP 6
    key(0x5F, 0x47, false, 0x67, Some(0x59)), // KP 7
    key(0x60, 0x48, false, 0x68, Some(0x5B)), // KP 8
    key(0x61, 0x49, false, 0x69, Some(0x5C)), // KP 9
    key(0x62, 0x52, false, 0x60, Some(0x52)), // KP 0
    key(0x63, 0x53, false, 0x6E, Some(0x41)), // KP .
    key(0x67, 0x59, false, 0x6C, Some(0x51)), // KP =
    // Modifiers (HID 0xE0..=0xE7)
    key(0xE0, 0x1D, false, 0xA2, Some(0x3B)), // Left Ctrl
    key(0xE1, 0x2A, false, 0xA0, Some(0x38)), // Left Shift
    key(0xE2, 0x38, false, 0xA4, Some(0x3A)), // Left Alt / Option
    key(0xE3, 0x5B, true, 0x5B, Some(0x37)),  // Left GUI (Win / Command)
    key(0xE4, 0x1D, true, 0xA3, Some(0x3E)),  // Right Ctrl
    key(0xE5, 0x36, false, 0xA1, Some(0x3C)), // Right Shift
    key(0xE6, 0x38, true, 0xA5, Some(0x3D)),  // Right Alt / Option
    key(0xE7, 0x5C, true, 0x5C, Some(0x36)),  // Right GUI (Win / Command)
    // Menu / Application and system keys
    key(0x65, 0x5D, true, 0x5D, None),        // Menu / Application
    key(0x66, 0x5F, true, 0x5F, None),        // Sleep
];

/// ISO/JIS keys whose CoreGraphics code is an alias for a canonical HID usage.
///
/// On ISO keyboards macOS reports a dedicated key code for a key that occupies
/// the same physical position as an ANSI key (for example `§` on the grave
/// position). These aliases resolve to the same HID usage, so the mapping matrix
/// stays a strict one-to-one table plus an explicit alias list.
#[rustfmt::skip]
static CG_ALIASES: &[(u16, u16)] = &[
    (0x0A, 0x35), // ISO section key (grave position)
    (0x5F, 0x85), // JIS keypad comma
    (0x5E, 0x87), // JIS underscore (Ro)
    (0x68, 0x88), // JIS Kana
    (0x5D, 0x89), // JIS Yen
];

/// Windows scan code + `extended` flag (and, as a second chance, the virtual key)
/// to a canonical HID usage. Returns `None` for unmapped keys.
///
/// `vk` is only consulted when the scan code is unknown, which keeps the mapping
/// stable for legacy peers that send a zero scan code for media keys.
pub fn win_scancode_to_hid(scan_code: u16, extended: bool, vk: u16) -> Option<u16> {
    if scan_code != 0 {
        for k in KEYS {
            if let Some((scan, ext, _)) = k.win {
                if scan == scan_code && ext == extended {
                    return Some(k.hid);
                }
            }
        }
    }
    for k in KEYS {
        if let Some((_, _, kvk)) = k.win {
            if kvk == vk {
                return Some(k.hid);
            }
        }
    }
    None
}

/// Canonical HID usage to the Windows `(vk, scan_code, extended)` triple that
/// Windows must inject verbatim (never remapped on the Windows side).
pub fn hid_to_win(hid: u16) -> Option<(u16, u16, bool)> {
    KEYS.iter()
        .find(|k| k.hid == hid)
        .and_then(|k| k.win.map(|(scan, extended, vk)| (vk, scan, extended)))
}

/// macOS `CGKeyCode` to a canonical HID usage (primary table, then ISO aliases).
pub fn mac_cgkeycode_to_hid(cg_keycode: u16) -> Option<u16> {
    if let Some(k) = KEYS.iter().find(|k| k.cg == Some(cg_keycode)) {
        return Some(k.hid);
    }
    CG_ALIASES
        .iter()
        .find(|(cg, _)| *cg == cg_keycode)
        .map(|(_, hid)| *hid)
}

/// Canonical HID usage to the macOS `CGKeyCode` used for injection.
pub fn hid_to_mac_cgkeycode(hid: u16) -> Option<u16> {
    KEYS.iter()
        .find(|k| k.hid == hid)
        .and_then(|k| k.cg)
        .or_else(|| {
            CG_ALIASES
                .iter()
                .find(|(_, alias_hid)| *alias_hid == hid)
                .map(|(cg, _)| *cg)
        })
}

/// macOS-only cross-OS modifier remap.
///
/// - Only fires when the peer is Windows, i.e. same-OS links are never remapped.
/// - `physical` is the identity mapping.
/// - `os_native` swaps Control ↔ GUI (Windows `Ctrl` ↔ macOS `Command`,
///   Windows `Win` ↔ macOS `Control`); `Alt`/`Option` and `Shift` are 1:1.
///
/// Windows code must never call this function (ADR-0009 §1).
pub fn remap_modifiers(hid: u16, peer_platform: Platform, policy: ModifierPolicy) -> u16 {
    if peer_platform != Platform::Windows || policy != ModifierPolicy::OsNative {
        return hid;
    }
    match hid {
        0xE0 => 0xE3, // Windows Ctrl -> macOS Command
        0xE3 => 0xE0, // Windows Win -> macOS Control
        0xE4 => 0xE7, // Right Ctrl -> right Command
        0xE7 => 0xE4, // Right Win -> right Control
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn win_keys() -> impl Iterator<Item = &'static HidKey> {
        KEYS.iter().filter(|k| k.win.is_some())
    }

    #[test]
    fn win_round_trip_is_lossless() {
        for k in win_keys() {
            let (scan, extended, vk) = k.win.expect("win");
            let hid = win_scancode_to_hid(scan, extended, vk)
                .unwrap_or_else(|| panic!("no HID for scan {scan:#X} ext {extended}"));
            assert_eq!(hid, k.hid, "scan {scan:#X} ext {extended}");
            assert_eq!(
                hid_to_win(hid),
                Some((vk, scan, extended)),
                "HID {:#X} must map back to its own triple",
                k.hid
            );
        }
    }

    #[test]
    fn mac_round_trip_is_lossless() {
        for k in KEYS.iter() {
            if let Some(cg) = k.cg {
                assert_eq!(
                    mac_cgkeycode_to_hid(cg),
                    Some(k.hid),
                    "CG {cg:#X} must map to HID {:#X}",
                    k.hid
                );
                assert_eq!(
                    hid_to_mac_cgkeycode(k.hid),
                    Some(cg),
                    "HID {:#X} must map to CG {cg:#X}",
                    k.hid
                );
            }
        }
        for (cg, hid) in CG_ALIASES {
            assert_eq!(mac_cgkeycode_to_hid(*cg), Some(*hid));
            let expected = hid_primary_cg(*hid).unwrap_or(*cg);
            assert_eq!(hid_to_mac_cgkeycode(*hid), Some(expected));
        }
    }

    fn hid_primary_cg(hid: u16) -> Option<u16> {
        KEYS.iter().find(|k| k.hid == hid).and_then(|k| k.cg)
    }

    #[test]
    fn tables_are_unique() {
        let mut hids = HashSet::new();
        let mut scans = HashSet::new();
        let mut vks = HashSet::new();
        let mut cgs = HashSet::new();
        for k in KEYS {
            assert!(hids.insert(k.hid), "duplicate HID {:#X}", k.hid);
            if let Some((scan, extended, vk)) = k.win {
                assert!(
                    scans.insert((scan, extended)),
                    "duplicate scan {scan:#X} ext {extended}"
                );
                assert!(vks.insert((vk, extended)), "duplicate vk {vk:#X}");
            }
            if let Some(cg) = k.cg {
                assert!(cgs.insert(cg), "duplicate CG {cg:#X}");
            }
        }
        let mut alias_cgs = HashSet::new();
        let mut alias_hids = HashSet::new();
        for (cg, hid) in CG_ALIASES {
            assert!(alias_cgs.insert(*cg), "duplicate alias CG {cg:#X}");
            assert!(
                alias_hids.insert(*hid),
                "conflicting alias HID {hid:#X} for two CG codes"
            );
        }
        for (cg, _) in CG_ALIASES {
            assert!(
                !cgs.contains(cg),
                "alias CG {cg:#X} must not duplicate a primary entry"
            );
        }
    }

    #[test]
    fn modifier_matrix_os_native_vs_physical() {
        let ctrl = 0xE0;
        let gui = 0xE3;
        let rctrl = 0xE4;
        let rgui = 0xE7;
        for (from, to) in [
            (ctrl, gui),
            (gui, ctrl),
            (rctrl, rgui),
            (rgui, rctrl),
            (0xE1, 0xE1),
            (0xE2, 0xE2),
            (0xE5, 0xE5),
            (0xE6, 0xE6),
            (0x04, 0x04),
        ] {
            assert_eq!(
                remap_modifiers(from, Platform::Windows, ModifierPolicy::OsNative),
                to,
                "os_native {from:#X}"
            );
        }
        for hid in [ctrl, gui, rctrl, rgui, 0xE1, 0xE2, 0x04] {
            assert_eq!(
                remap_modifiers(hid, Platform::Windows, ModifierPolicy::Physical),
                hid,
                "physical must be the identity"
            );
        }
    }

    #[test]
    fn same_platform_never_remaps() {
        for peer in [Platform::MacOs, Platform::Linux] {
            for hid in [0xE0, 0xE3, 0xE4, 0xE7, 0x04] {
                assert_eq!(
                    remap_modifiers(hid, peer, ModifierPolicy::OsNative),
                    hid,
                    "cross-OS remap must not fire for {peer:?}"
                );
            }
        }
    }

    #[test]
    fn legacy_fallback_without_hid_usage() {
        // A Windows v1.x peer sends only scan_code/key_code; the macOS receiver
        // must still resolve a HID usage from the legacy fields.
        let hid = win_scancode_to_hid(0x2E, false, 0x43).expect("C key");
        assert_eq!(hid, 0x06);
        assert_eq!(hid_to_mac_cgkeycode(hid), Some(0x08));
        // Unknown scan code falls back to the virtual key.
        assert_eq!(win_scancode_to_hid(0, false, 0x70), Some(0x3A));
        assert_eq!(win_scancode_to_hid(0, false, 0xFFFF), None);
    }

    #[test]
    fn platform_and_policy_parsing() {
        assert_eq!(Platform::from_name("Windows"), Some(Platform::Windows));
        assert_eq!(Platform::from_name(" macos "), Some(Platform::MacOs));
        assert_eq!(Platform::from_name("darwin"), Some(Platform::MacOs));
        assert_eq!(Platform::from_name("linux"), Some(Platform::Linux));
        assert_eq!(Platform::from_name("beos"), None);
        assert_eq!(Platform::MacOs.as_str(), "macos");
        assert_eq!(
            ModifierPolicy::from_name("physical"),
            ModifierPolicy::Physical
        );
        assert_eq!(ModifierPolicy::from_name(""), ModifierPolicy::OsNative);
        assert_eq!(ModifierPolicy::default().as_str(), "os_native");
    }

    #[test]
    fn covers_required_key_groups() {
        // A-Z, 0-9, symbols, modifiers, F1-F20, navigation, numpad, ISO/JIS.
        for (hid, cg) in [
            (0x04, 0x00), // A
            (0x1D, 0x06), // Z
            (0x1E, 0x12), // 1
            (0x27, 0x1D), // 0
            (0x28, 0x24), // Enter
            (0x2B, 0x30), // Tab
            (0x39, 0x39), // Caps Lock
            (0x3A, 0x7A), // F1
            (0x6F, 0x5A), // F20
            (0x4B, 0x74), // Page Up
            (0x52, 0x7E), // Up
            (0x54, 0x4B), // KP /
            (0x63, 0x41), // KP .
            (0xE0, 0x3B), // Left Ctrl
            (0xE7, 0x36), // Right Command
        ] {
            assert!(hid_to_mac_cgkeycode(hid).is_some(), "HID {hid:#X}");
            assert!(hid_to_win(hid).is_some(), "HID {hid:#X}");
            if let Some(found) = KEYS.iter().find(|k| k.hid == hid) {
                assert_eq!(found.cg, Some(cg), "HID {hid:#X} CG");
            }
        }
        // ISO/JIS basics are reachable from macOS key codes.
        for cg in [0x0A, 0x5D, 0x5E, 0x5F, 0x68] {
            assert!(mac_cgkeycode_to_hid(cg).is_some(), "CG {cg:#X}");
        }
    }
}
