//! Platform and capability advertisement (SPEC-36 §4.1, ADR-0009 §2).
//!
//! Both sides of `anyleap-kvm/1` additively advertise their operating system and
//! what they can actually do. A peer that sends neither field is interpreted as
//! a legacy Windows v1.x peer with the pre-SPEC-36 capability set.

use super::keymap::Platform;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Mutex;

/// Supports canonical USB HID usage codes in `KeyEvent.hid_usage`.
pub const HID_KEYS: &str = "hid_keys";
/// Supports `"png"` in `StreamHeader::ClipboardImage` (Phase 2).
pub const PNG_CLIPBOARD: &str = "png_clipboard";
/// Supports `FileClipOffer` / `ClipFetchRequest` (Phase 2).
pub const FILE_CLIPBOARD: &str = "file_clipboard";
/// Supports cross-PC drag & drop (`DragOffer`).
pub const DRAG_DROP: &str = "drag_drop";
/// Supports `AudioStart` and `0x41` PCM datagrams (Phase 3).
pub const AUDIO_BRIDGE: &str = "audio_bridge";
/// Supports `SessionLock` / `SessionSleep` (Phase 2).
pub const SESSION_SYNC: &str = "session_sync";
/// Supports `OpenUrl` / `OpenFile` (Phase 2).
pub const OPEN_ON_LINKED: &str = "open_on_linked";
/// Supports `CursorSchemeOffer` (Windows-only).
pub const CURSOR_SCHEME: &str = "cursor_scheme";

/// OS this build runs on.
pub const fn local_platform() -> Platform {
    #[cfg(windows)]
    {
        Platform::Windows
    }
    #[cfg(target_os = "macos")]
    {
        Platform::MacOs
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        Platform::Linux
    }
}

pub fn local_platform_name() -> &'static str {
    local_platform().as_str()
}

/// Capability tokens this build advertises to peers.
///
/// Phase 1 ships core KVM only on macOS, so the macOS list is intentionally
/// minimal: every capability that is still Windows-only (clipboard, drag & drop,
/// audio, session sync, open-on-linked, cursor schemes) stays out until its own
/// phase lands, which is also what keeps the macOS UI from offering dead toggles.
pub fn local_capabilities() -> Vec<String> {
    let tokens: &[&str] = match local_platform() {
        Platform::Windows => &[
            HID_KEYS,
            FILE_CLIPBOARD,
            DRAG_DROP,
            AUDIO_BRIDGE,
            SESSION_SYNC,
            OPEN_ON_LINKED,
            CURSOR_SCHEME,
        ],
        Platform::MacOs => &[HID_KEYS],
        Platform::Linux => &[],
    };
    tokens.iter().map(|t| (*t).to_string()).collect()
}

/// A peer that advertises nothing is a pre-SPEC-36 Windows peer.
pub fn normalize_peer_platform(platform: &Option<String>) -> Platform {
    platform
        .as_deref()
        .and_then(Platform::from_name)
        .unwrap_or(Platform::Windows)
}

/// Capability set of a legacy Windows v1.x peer: everything the pre-SPEC-36
/// Windows build could do, minus the tokens introduced by SPEC-36.
pub fn legacy_v1_capabilities() -> Vec<String> {
    [
        FILE_CLIPBOARD,
        DRAG_DROP,
        AUDIO_BRIDGE,
        SESSION_SYNC,
        OPEN_ON_LINKED,
        CURSOR_SCHEME,
    ]
    .iter()
    .map(|t| (*t).to_string())
    .collect()
}

/// True when `capabilities` contains `token`.
pub fn supports(capabilities: &[String], token: &str) -> bool {
    capabilities.iter().any(|c| c == token)
}

const UNKNOWN_PEER: u8 = 0xFF;

static PEER_PLATFORM: AtomicU8 = AtomicU8::new(UNKNOWN_PEER);
static PEER_CAPABILITIES: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn platform_code(platform: Platform) -> u8 {
    match platform {
        Platform::Windows => 0,
        Platform::MacOs => 1,
        Platform::Linux => 2,
    }
}

fn platform_from_code(code: u8) -> Option<Platform> {
    match code {
        0 => Some(Platform::Windows),
        1 => Some(Platform::MacOs),
        2 => Some(Platform::Linux),
        _ => None,
    }
}

/// Records what the peer advertised during `Pair` / `PairAck`.
pub fn set_negotiated_peer(platform: Option<&str>, capabilities: &[String]) {
    // A peer that advertises no (or an unknown) platform is a legacy peer and must
    // not inherit a previous session's platform.
    let code = platform
        .and_then(Platform::from_name)
        .map(platform_code)
        .unwrap_or(UNKNOWN_PEER);
    PEER_PLATFORM.store(code, Ordering::Release);
    if let Ok(mut guard) = PEER_CAPABILITIES.lock() {
        *guard = capabilities.to_vec();
    }
}

/// Clears the negotiated peer when the session ends.
pub fn clear_negotiated_peer() {
    PEER_PLATFORM.store(UNKNOWN_PEER, Ordering::Release);
    if let Ok(mut guard) = PEER_CAPABILITIES.lock() {
        guard.clear();
    }
}

/// Negotiated peer platform, or `None` before a session advertises one.
pub fn negotiated_peer_platform() -> Option<Platform> {
    platform_from_code(PEER_PLATFORM.load(Ordering::Acquire))
}

/// Peer platform with the legacy fallback applied (unadvertised => Windows).
pub fn peer_platform() -> Platform {
    negotiated_peer_platform().unwrap_or(Platform::Windows)
}

pub fn negotiated_peer_platform_name() -> Option<&'static str> {
    negotiated_peer_platform().map(Platform::as_str)
}

pub fn peer_capabilities() -> Vec<String> {
    PEER_CAPABILITIES
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default()
}

pub fn peer_has(token: &str) -> bool {
    PEER_CAPABILITIES
        .lock()
        .map(|guard| supports(&guard, token))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_peer_normalizes_to_windows_without_hid_or_png() {
        assert_eq!(normalize_peer_platform(&None), Platform::Windows);
        assert_eq!(
            normalize_peer_platform(&Some("windows".into())),
            Platform::Windows
        );
        assert_eq!(
            normalize_peer_platform(&Some("macos".into())),
            Platform::MacOs
        );
        assert_eq!(
            normalize_peer_platform(&Some("linux".into())),
            Platform::Linux
        );
        // Unknown future platform strings stay compatible.
        assert_eq!(
            normalize_peer_platform(&Some("haiku".into())),
            Platform::Windows
        );

        let legacy = legacy_v1_capabilities();
        assert!(!supports(&legacy, HID_KEYS));
        assert!(!supports(&legacy, PNG_CLIPBOARD));
        assert!(supports(&legacy, FILE_CLIPBOARD));
        assert!(supports(&legacy, CURSOR_SCHEME));
    }

    #[test]
    fn local_capabilities_are_platform_scoped() {
        let caps = local_capabilities();
        assert!(supports(&caps, HID_KEYS));
        match local_platform() {
            Platform::Windows => {
                assert!(supports(&caps, CURSOR_SCHEME));
                assert!(!supports(&caps, PNG_CLIPBOARD));
            }
            Platform::MacOs => {
                assert_eq!(caps, vec![HID_KEYS.to_string()]);
            }
            Platform::Linux => assert!(caps.is_empty()),
        }
        assert_eq!(local_platform_name(), local_platform().as_str());
    }

    #[test]
    fn negotiated_state_round_trip_and_clear() {
        clear_negotiated_peer();
        assert_eq!(negotiated_peer_platform(), None);
        assert_eq!(peer_platform(), Platform::Windows);
        assert_eq!(negotiated_peer_platform_name(), None);

        set_negotiated_peer(Some("macos"), &[HID_KEYS.to_string()]);
        assert_eq!(peer_platform(), Platform::MacOs);
        assert_eq!(negotiated_peer_platform_name(), Some("macos"));
        assert!(peer_has(HID_KEYS));
        assert!(!peer_has(CURSOR_SCHEME));

        // A peer that advertises no platform keeps the legacy Windows default and
        // must not inherit the previous session's macOS value.
        set_negotiated_peer(None, &legacy_v1_capabilities());
        assert_eq!(negotiated_peer_platform(), None);
        assert_eq!(peer_platform(), Platform::Windows);
        assert!(peer_has(FILE_CLIPBOARD));

        clear_negotiated_peer();
        assert!(peer_capabilities().is_empty());
        assert_eq!(peer_platform(), Platform::Windows);
    }
}
