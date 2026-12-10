//! Monitor enumeration per platform (SPEC-36 §5.2).
//!
//! Windows reports virtual-desktop pixels. macOS reports CoreGraphics logical
//! points plus the backing `scale_factor`, because `CGEvent` cursor coordinates
//! and `CGWarpMouseCursorPosition` are all in logical points.

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct MonitorDisplay {
    pub id: String,
    #[serde(default)]
    pub device_name: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub is_primary: bool,
    // --- SPEC-36 ---
    /// Backing pixels per logical point (Retina `2.0`). `None` on Windows and for
    /// legacy peers, which are treated as `1.0` by the pointer normalizer.
    #[serde(default)]
    pub scale_factor: Option<f32>,
    // --- /SPEC-36 ---
}

impl MonitorDisplay {
    /// Stable monitor identifier across reconnects (`device_name`, falling back to `id`).
    pub fn effective_id(&self) -> &str {
        if !self.device_name.is_empty() {
            &self.device_name
        } else {
            &self.id
        }
    }

    /// Scale factor used for pointer normalization; legacy peers default to 1.0.
    pub fn effective_scale_factor(&self) -> f32 {
        self.scale_factor.unwrap_or(1.0)
    }
}

// --- SPEC-36 ---
/// Converts CoreGraphics logical-point bounds into the integer `MonitorDisplay`
/// rect. Fractional points (Retina setups with scaled resolutions) are rounded,
/// and degenerate sizes are clamped to at least 1 so downstream seam math never
/// divides by zero.
pub fn cg_bounds_to_rect(x: f64, y: f64, width: f64, height: f64) -> (i32, i32, i32, i32) {
    fn clamp_axis(v: f64) -> i32 {
        if !v.is_finite() {
            return 0;
        }
        v.round().clamp(i32::MIN as f64, i32::MAX as f64) as i32
    }
    (
        clamp_axis(x),
        clamp_axis(y),
        clamp_axis(width).max(1),
        clamp_axis(height).max(1),
    )
}

/// `pixel_width / point_width`, or `None` when either dimension is degenerate.
pub fn scale_factor_from_pixels(point_width: i32, pixel_width: u64) -> Option<f32> {
    if point_width <= 0 || pixel_width == 0 {
        return None;
    }
    let factor = pixel_width as f32 / point_width as f32;
    if !factor.is_finite() || !(0.5..=8.0).contains(&factor) {
        return None;
    }
    Some(factor)
}

/// Stable display id: `macos-display-<uuid>` when a UUID is available, else
/// `macos-display-<numeric id>`.
pub fn mac_display_id(uuid: Option<&str>, id: u32) -> String {
    match uuid.map(str::trim).filter(|u| !u.is_empty()) {
        Some(uuid) => format!("macos-display-{uuid}"),
        None => format!("macos-display-{id}"),
    }
}

/// Scale factor of the monitor containing `(x, y)`, falling back to the primary
/// monitor and then to `1.0`. Pure so it is unit-tested on every platform.
pub fn effective_scale_at(monitors: &[MonitorDisplay], x: i32, y: i32) -> f32 {
    monitors
        .iter()
        .find(|m| x >= m.x && x < m.x + m.width && y >= m.y && y < m.y + m.height)
        .or_else(|| monitors.iter().find(|m| m.is_primary))
        .or_else(|| monitors.first())
        .map(|m| m.effective_scale_factor())
        .unwrap_or(1.0)
}

#[cfg(target_os = "macos")]
fn macos_monitors() -> Vec<MonitorDisplay> {
    use core_graphics::display::CGDisplay;

    let primary_id = CGDisplay::main().id;
    let ids = CGDisplay::active_displays().unwrap_or_default();
    let mut monitors: Vec<MonitorDisplay> = ids
        .into_iter()
        .map(|id| {
            let display = CGDisplay::new(id);
            let bounds = display.bounds();
            let (x, y, width, height) = cg_bounds_to_rect(
                bounds.origin.x,
                bounds.origin.y,
                bounds.size.width,
                bounds.size.height,
            );
            let pixel_width = display
                .display_mode()
                .map(|mode| mode.pixel_width())
                .unwrap_or_else(|| display.pixels_wide());
            let scale_factor = scale_factor_from_pixels(width, pixel_width);
            let uuid = macos_display_uuid(id);
            let stable_id = mac_display_id(uuid.as_deref(), id);
            MonitorDisplay {
                id: stable_id.clone(),
                device_name: stable_id,
                x,
                y,
                width,
                height,
                is_primary: id == primary_id,
                scale_factor,
            }
        })
        .collect();

    if monitors.is_empty() {
        // Never leave the seam math without a surface on a headless/CI runner.
        monitors.push(MonitorDisplay {
            id: "macos-display-0".to_string(),
            device_name: "macos-display-0".to_string(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            is_primary: true,
            scale_factor: Some(1.0),
        });
    }
    monitors
}

#[cfg(target_os = "macos")]
fn macos_display_uuid(display_id: u32) -> Option<String> {
    use std::ffi::c_void;
    use std::os::raw::c_char;

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGDisplayCreateUUIDFromDisplayID(display: u32) -> *mut c_void;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFUUIDCreateString(allocator: *const c_void, uuid: *const c_void) -> *const c_void;
        fn CFStringGetCString(
            string: *const c_void,
            buffer: *mut c_char,
            buffer_size: isize,
            encoding: u32,
        ) -> bool;
        fn CFRelease(cf: *const c_void);
    }
    // kCFStringEncodingUTF8
    const UTF8: u32 = 0x0800_0100;

    unsafe {
        let uuid = CGDisplayCreateUUIDFromDisplayID(display_id);
        if uuid.is_null() {
            return None;
        }
        let cf_string = CFUUIDCreateString(std::ptr::null(), uuid);
        CFRelease(uuid);
        if cf_string.is_null() {
            return None;
        }
        let mut buf = [0 as c_char; 64];
        let ok = CFStringGetCString(cf_string, buf.as_mut_ptr(), buf.len() as isize, UTF8);
        CFRelease(cf_string);
        if !ok {
            return None;
        }
        let text = std::ffi::CStr::from_ptr(buf.as_ptr()).to_string_lossy();
        let trimmed = text.trim().to_string();
        (!trimmed.is_empty()).then_some(trimmed)
    }
}

/// Registers a display reconfiguration callback so monitor plug/unplug and
/// resolution changes refresh topology like the Windows hot-plug path (SPEC-24).
#[cfg(target_os = "macos")]
pub fn start_display_watcher<F: Fn() + Send + 'static>(on_change: F) {
    use std::ffi::c_void;
    use std::sync::Mutex;
    use std::sync::OnceLock;

    static WATCHER: OnceLock<Mutex<Option<Box<dyn Fn() + Send>>>> = OnceLock::new();

    extern "C" fn reconfiguration_callback(_display: u32, _flags: u32, _user_info: *mut c_void) {
        if let Some(slot) = WATCHER.get() {
            if let Ok(guard) = slot.lock() {
                if let Some(callback) = guard.as_ref() {
                    callback();
                }
            }
        }
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGDisplayRegisterReconfigurationCallback(
            callback: extern "C" fn(u32, u32, *mut c_void),
            user_info: *mut c_void,
        ) -> i32;
    }

    let slot = WATCHER.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = slot.lock() {
        if guard.is_some() {
            return;
        }
        *guard = Some(Box::new(on_change));
    }
    unsafe {
        let _ = CGDisplayRegisterReconfigurationCallback(
            reconfiguration_callback,
            std::ptr::null_mut(),
        );
    }
}

#[cfg(not(target_os = "macos"))]
pub fn start_display_watcher<F: Fn() + Send + 'static>(_on_change: F) {}
// --- /SPEC-36 ---

pub fn get_local_monitors() -> Vec<MonitorDisplay> {
    #[cfg(target_os = "macos")]
    {
        macos_monitors()
    }

    #[cfg(windows)]
    unsafe {
        use windows::core::BOOL;
        use windows::Win32::Foundation::{LPARAM, RECT};
        use windows::Win32::Graphics::Gdi::*;

        let mut list: Vec<MonitorDisplay> = Vec::new();
        let list_ptr = &mut list as *mut Vec<MonitorDisplay> as isize;

        unsafe extern "system" fn monitor_proc(
            hmonitor: HMONITOR,
            _hdc: HDC,
            _rect: *mut RECT,
            lparam: LPARAM,
        ) -> BOOL {
            let list = &mut *(lparam.0 as *mut Vec<MonitorDisplay>);
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;

            if GetMonitorInfoW(hmonitor, &mut info.monitorInfo).as_bool() {
                let rc = info.monitorInfo.rcMonitor;
                let w = rc.right - rc.left;
                let h = rc.bottom - rc.top;
                let is_primary = (info.monitorInfo.dwFlags & 1) != 0; // MONITORINFOF_PRIMARY = 1
                let nul = info
                    .szDevice
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(info.szDevice.len());
                let raw_device = String::from_utf16_lossy(&info.szDevice[..nul]);
                let device_name = if raw_device.is_empty() {
                    format!("mon-{}", list.len() + 1)
                } else {
                    raw_device
                };
                list.push(MonitorDisplay {
                    id: device_name.clone(),
                    device_name,
                    x: rc.left,
                    y: rc.top,
                    width: w,
                    height: h,
                    is_primary,
                    scale_factor: None,
                });
            }
            BOOL(1)
        }

        let _ = EnumDisplayMonitors(None, None, Some(monitor_proc), LPARAM(list_ptr));

        if list.is_empty() {
            list = fallback_monitors();
        }
        list
    }

    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        fallback_monitors()
    }
}

/// Hardcoded placeholder used by Linux and by Windows when enumeration fails.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn fallback_monitors() -> Vec<MonitorDisplay> {
    vec![MonitorDisplay {
        id: r"\\.\DISPLAY1".to_string(),
        device_name: r"\\.\DISPLAY1".to_string(),
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
        is_primary: true,
        scale_factor: None,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_display_deserializes_legacy_and_uses_device_name_as_id() {
        let legacy = r#"{"id":"mon-1","x":0,"y":0,"width":1920,"height":1080,"is_primary":true}"#;
        let m: MonitorDisplay = serde_json::from_str(legacy).expect("deserialize legacy");
        assert_eq!(m.device_name, "");
        assert_eq!(m.effective_id(), "mon-1");
        assert_eq!(m.scale_factor, None);
        assert_eq!(m.effective_scale_factor(), 1.0);

        let modern = MonitorDisplay {
            id: r"\\.\DISPLAY1".into(),
            device_name: r"\\.\DISPLAY1".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            is_primary: true,
            scale_factor: None,
        };
        assert_eq!(modern.effective_id(), r"\\.\DISPLAY1");

        let local = get_local_monitors();
        assert!(!local.is_empty());
        for mon in &local {
            assert!(!mon.device_name.is_empty());
            assert_eq!(mon.id, mon.device_name);
        }
    }

    // --- SPEC-36 ---
    #[test]
    fn retina_scale_factor_and_legacy_default() {
        // MacBook Pro 14" logical points vs backing pixels.
        assert_eq!(scale_factor_from_pixels(1512, 3024), Some(2.0));
        assert_eq!(scale_factor_from_pixels(1920, 1920), Some(1.0));
        assert_eq!(scale_factor_from_pixels(0, 3024), None);
        assert_eq!(scale_factor_from_pixels(1512, 0), None);
        assert_eq!(scale_factor_from_pixels(-10, 3024), None);
        // Absurd values are rejected rather than poisoning pointer math.
        assert_eq!(scale_factor_from_pixels(1, 100), None);

        let retina = MonitorDisplay {
            id: "macos-display-1".into(),
            device_name: "macos-display-1".into(),
            x: 0,
            y: 0,
            width: 1512,
            height: 982,
            is_primary: true,
            scale_factor: Some(2.0),
        };
        assert_eq!(retina.effective_scale_factor(), 2.0);
        let serialized = serde_json::to_string(&retina).expect("serialize");
        assert_eq!(
            serde_json::from_str::<MonitorDisplay>(&serialized).unwrap(),
            retina
        );
    }

    #[test]
    fn cg_bounds_rounding_and_degenerate_clamps() {
        assert_eq!(
            cg_bounds_to_rect(0.0, 0.0, 1512.0, 982.0),
            (0, 0, 1512, 982)
        );
        assert_eq!(
            cg_bounds_to_rect(-1728.6, 100.4, 1728.0, 1117.0),
            (-1729, 100, 1728, 1117)
        );
        assert_eq!(cg_bounds_to_rect(0.0, 0.0, 0.0, 0.0), (0, 0, 1, 1));
        assert_eq!(
            cg_bounds_to_rect(f64::NAN, f64::INFINITY, f64::NAN, 10.0),
            (0, 0, 1, 10)
        );
    }

    #[test]
    fn mac_display_ids_are_stable_and_fallback_cleanly() {
        assert_eq!(
            mac_display_id(Some("3B1A7C2E-1111-2222-3333-444455556666"), 7),
            "macos-display-3B1A7C2E-1111-2222-3333-444455556666"
        );
        assert_eq!(mac_display_id(Some("   "), 7), "macos-display-7");
        assert_eq!(mac_display_id(None, 7), "macos-display-7");
    }

    #[test]
    fn scale_at_picks_the_monitor_under_the_point() {
        let retina = MonitorDisplay {
            id: "macos-display-1".into(),
            device_name: "macos-display-1".into(),
            x: 0,
            y: 0,
            width: 1512,
            height: 982,
            is_primary: true,
            scale_factor: Some(2.0),
        };
        let external = MonitorDisplay {
            id: "macos-display-2".into(),
            device_name: "macos-display-2".into(),
            x: 1512,
            y: 0,
            width: 2560,
            height: 1440,
            is_primary: false,
            scale_factor: Some(1.0),
        };
        let monitors = vec![retina, external];
        assert_eq!(effective_scale_at(&monitors, 100, 100), 2.0);
        assert_eq!(effective_scale_at(&monitors, 2000, 100), 1.0);
        // Outside every monitor -> primary.
        assert_eq!(effective_scale_at(&monitors, 9000, 9000), 2.0);
        // No monitors at all -> 1.0 (never zero, pointer math must stay finite).
        assert_eq!(effective_scale_at(&[], 0, 0), 1.0);
        // Legacy peers without a scale factor behave as 1x.
        let legacy = vec![MonitorDisplay {
            id: "mon-1".into(),
            device_name: "mon-1".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            is_primary: true,
            scale_factor: None,
        }];
        assert_eq!(effective_scale_at(&legacy, 10, 10), 1.0);
    }
    // --- /SPEC-36 ---
}
