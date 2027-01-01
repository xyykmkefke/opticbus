//! Monitor identity for the calibration key.
//!
//! The calibration record is keyed by `device_key(camera_name, monitor_hash)`. The monitor hash is
//! FNV-1a over the primary display device's interface path (`\\?\DISPLAY#...`), which changes
//! when the monitor moves to a different port or a different panel is attached.

use windows::core::PCWSTR;
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{
    EnumDisplayDevicesW, GetMonitorInfoW, MonitorFromPoint, DISPLAY_DEVICEW, MONITORINFO,
    MONITORINFOEXW, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN,
};

/// FNV-1a 64-bit hash.
pub fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn interface_path(device_name: PCWSTR, index: u32) -> Option<String> {
    let mut dd = DISPLAY_DEVICEW {
        cb: core::mem::size_of::<DISPLAY_DEVICEW>() as u32,
        ..Default::default()
    };
    // EDD_GET_DEVICE_INTERFACE_NAME = 0x1: DeviceID becomes the interface path.
    let ok = unsafe { EnumDisplayDevicesW(device_name, index, &mut dd, 0x1) };
    if !ok.as_bool() {
        return None;
    }
    let end = dd
        .DeviceID
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(dd.DeviceID.len());
    if end == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&dd.DeviceID[..end]))
}

/// Primary monitor rectangle in virtual-screen coordinates `[left, top, right, bottom]`.
pub fn primary_monitor_rect() -> Option<[i32; 4]> {
    let hmon = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    if hmon.0.is_null() {
        return None;
    }
    let mut mi = MONITORINFOEXW {
        monitorInfo: MONITORINFO {
            cbSize: core::mem::size_of::<MONITORINFOEXW>() as u32,
            ..Default::default()
        },
        ..Default::default()
    };
    let ok = unsafe { GetMonitorInfoW(hmon, &mut mi.monitorInfo as *mut MONITORINFO) };
    if !ok.as_bool() {
        return None;
    }
    let r = mi.monitorInfo.rcMonitor;
    Some([r.left, r.top, r.right, r.bottom])
}

/// True when `point` lies inside `rect` (`[left, top, right, bottom]`, right/bottom exclusive).
/// Monitor rectangles tile the virtual desktop, so an edge point belongs to the next monitor.
pub fn point_in_monitor(point: [i32; 2], rect: [i32; 4]) -> bool {
    let [left, top, right, bottom] = rect;
    right > left
        && bottom > top
        && point[0] >= left
        && point[0] < right
        && point[1] >= top
        && point[1] < bottom
}

/// Map a virtual-screen pixel to primary-monitor UV, rejecting points on other monitors.
/// Returns `None` for an invalid primary rect or a point outside it (e.g. a secondary display).
pub fn primary_uv_from_point(point: [i32; 2], primary_rect: [i32; 4]) -> Option<[f32; 2]> {
    let [left, top, right, bottom] = primary_rect;
    if right <= left || bottom <= top || !point_in_monitor(point, primary_rect) {
        return None;
    }
    Some([
        (point[0] - left) as f32 / (right - left) as f32,
        (point[1] - top) as f32 / (bottom - top) as f32,
    ])
}

/// Bounding virtual-desktop rectangle `[left, top, width, height]` for a set of monitor rects.
/// Invalid rects (non-positive width/height) are ignored; `None` when no monitor is valid.
pub fn virtual_screen_rect_from_monitors(rects: &[[i32; 4]]) -> Option<[i32; 4]> {
    let mut valid = rects
        .iter()
        .filter(|r| r[2] > r[0] && r[3] > r[1]);
    let first = *valid.next()?;
    let (mut left, mut top, mut right, mut bottom) = (first[0], first[1], first[2], first[3]);
    for r in valid {
        left = left.min(r[0]);
        top = top.min(r[1]);
        right = right.max(r[2]);
        bottom = bottom.max(r[3]);
    }
    Some([left, top, right - left, bottom - top])
}

/// Index of the monitor rectangle containing `point`, if any.
pub fn monitor_index_at(point: [i32; 2], rects: &[[i32; 4]]) -> Option<usize> {
    rects.iter().position(|&r| point_in_monitor(point, r))
}

/// Virtual desktop rectangle `[left, top, width, height]` across all monitors.
pub fn virtual_screen_rect() -> [i32; 4] {
    unsafe {
        [
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        ]
    }
}

/// Interface path of the primary display device (`\\?\DISPLAY#...`), when one is present.
pub fn primary_monitor_id() -> Option<String> {
    let hmon = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    if !hmon.0.is_null() {
        let mut mi = MONITORINFOEXW {
            monitorInfo: MONITORINFO {
                cbSize: core::mem::size_of::<MONITORINFOEXW>() as u32,
                ..Default::default()
            },
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(hmon, &mut mi.monitorInfo as *mut MONITORINFO) }.as_bool() {
            if let Some(id) = interface_path(PCWSTR(mi.szDevice.as_ptr()), 0) {
                return Some(id);
            }
        }
    }
    // Fallback: first display adapter (the old behavior).
    interface_path(PCWSTR::null(), 0)
}

/// Stable hash of the primary monitor identity; `0` when the display cannot be enumerated.
pub fn primary_monitor_hash() -> u64 {
    match primary_monitor_id() {
        Some(id) => fnv1a(id.as_bytes()),
        None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv1a_is_stable_and_distinguishes_inputs() {
        assert_eq!(fnv1a(b"abc"), fnv1a(b"abc"));
        assert_ne!(fnv1a(b"abc"), fnv1a(b"abd"));
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
    }

    #[test]
    fn virtual_screen_rect_is_non_negative_and_consistent() {
        let r = virtual_screen_rect();
        assert!(r[2] > 0 && r[3] > 0, "virtual screen {r:?}");
        if let Some(p) = primary_monitor_rect() {
            assert!(p[2] > p[0] && p[3] > p[1], "primary rect {p:?}");
        }
    }

    #[test]
    fn primary_uv_maps_only_the_primary_monitor_with_negative_origins() {
        let primary = [0, 0, 1920, 1080];
        assert_eq!(primary_uv_from_point([0, 0], primary), Some([0.0, 0.0]));
        let center = primary_uv_from_point([960, 540], primary).unwrap();
        assert!((center[0] - 0.5).abs() < 1e-6 && (center[1] - 0.5).abs() < 1e-6);
        let corner = primary_uv_from_point([1919, 1079], primary).unwrap();
        assert!(corner[0] > 0.999 && corner[0] < 1.0 && corner[1] > 0.999 && corner[1] < 1.0);
        // Right/bottom edges are exclusive; the secondary monitor to the right is rejected.
        assert_eq!(primary_uv_from_point([1920, 540], primary), None);
        assert_eq!(primary_uv_from_point([960, 1080], primary), None);
        assert_eq!(primary_uv_from_point([1921, 100], primary), None);
        assert_eq!(primary_uv_from_point([-1, 100], primary), None);

        // Primary on the right of a secondary monitor (negative left origin).
        let primary_right = [-1920, 0, 0, 1080];
        let uv = primary_uv_from_point([-960, 540], primary_right).unwrap();
        assert!((uv[0] - 0.5).abs() < 1e-6 && (uv[1] - 0.5).abs() < 1e-6);
        assert_eq!(primary_uv_from_point([-1920, 0], primary_right), Some([0.0, 0.0]));
        assert_eq!(primary_uv_from_point([0, 540], primary_right), None);
        assert_eq!(primary_uv_from_point([-1921, 540], primary_right), None);

        // Primary above a secondary monitor (negative top origin).
        let primary_top = [0, -1080, 1920, 0];
        let uv = primary_uv_from_point([960, -540], primary_top).unwrap();
        assert!((uv[0] - 0.5).abs() < 1e-6 && (uv[1] - 0.5).abs() < 1e-6);
        assert_eq!(primary_uv_from_point([960, 0], primary_top), None);

        // Degenerate rectangles are rejected instead of dividing by zero.
        assert_eq!(primary_uv_from_point([0, 0], [0, 0, 0, 1080]), None);
        assert_eq!(primary_uv_from_point([0, 0], [0, 0, 1920, 0]), None);
        assert_eq!(primary_uv_from_point([0, 0], [100, 100, 0, 0]), None);
    }

    #[test]
    fn virtual_screen_and_monitor_lookup_handle_multi_monitor_layouts() {
        let side_by_side = [[0, 0, 1920, 1080], [1920, 0, 3840, 1080]];
        assert_eq!(
            virtual_screen_rect_from_monitors(&side_by_side),
            Some([0, 0, 3840, 1080])
        );
        assert_eq!(monitor_index_at([10, 10], &side_by_side), Some(0));
        assert_eq!(monitor_index_at([1920, 10], &side_by_side), Some(1));
        assert_eq!(monitor_index_at([3840, 10], &side_by_side), None);

        // Mixed negative origins and different resolutions, plus an invalid rect to ignore.
        let mixed = [
            [-1920, -200, 0, 880],
            [0, 0, 2560, 1440],
            [2560, -400, 4480, 680],
            [5, 5, 5, 50],
        ];
        assert_eq!(
            virtual_screen_rect_from_monitors(&mixed),
            Some([-1920, -400, 6400, 1840])
        );
        assert_eq!(monitor_index_at([-100, -100], &mixed), Some(0));
        assert_eq!(monitor_index_at([1000, 1000], &mixed), Some(1));
        assert_eq!(monitor_index_at([3000, -300], &mixed), Some(2));
        assert_eq!(monitor_index_at([-5000, 0], &mixed), None);
        assert_eq!(virtual_screen_rect_from_monitors(&[]), None);
        assert_eq!(virtual_screen_rect_from_monitors(&[[0, 0, 0, 0]]), None);
        assert_eq!(
            virtual_screen_rect_from_monitors(&[[10, 20, 110, 220]]),
            Some([10, 20, 100, 200])
        );
    }

    #[test]
    fn primary_monitor_probe_is_deterministic() {
        let a = primary_monitor_hash();
        let b = primary_monitor_hash();
        assert_eq!(a, b);
        println!("monitor id = {:?} hash = {:#x}", primary_monitor_id(), a);
        if let Some(id) = primary_monitor_id() {
            assert!(id.starts_with("\\\\?\\"), "unexpected interface path: {id}");
            assert_eq!(a, fnv1a(id.as_bytes()));
            assert_ne!(a, 0);
        }
    }
}
