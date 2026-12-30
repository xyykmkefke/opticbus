//! Monitor identity for the calibration key.
//!
//! The calibration record is keyed by `device_key(camera_name, monitor_hash)`. The monitor hash is
//! FNV-1a over the primary display device's interface path (`\\?\DISPLAY#...`), which changes
//! when the monitor moves to a different port or a different panel is attached.

use windows::core::PCWSTR;
use windows::Win32::Graphics::Gdi::{EnumDisplayDevicesW, DISPLAY_DEVICEW};

/// FNV-1a 64-bit hash.
pub fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Interface path of the primary display device (`\\?\DISPLAY#...`), when one is present.
pub fn primary_monitor_id() -> Option<String> {
    let mut dd = DISPLAY_DEVICEW {
        cb: core::mem::size_of::<DISPLAY_DEVICEW>() as u32,
        ..Default::default()
    };
    // EDD_GET_DEVICE_INTERFACE_NAME = 0x1: DeviceID becomes the interface path.
    let ok = unsafe { EnumDisplayDevicesW(PCWSTR::null(), 0, &mut dd, 0x1) };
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
