//! C ABI for the OpticBus client SDK: telemetry reading, leases and online anchors.
//!
//! The opaque handles and summary struct are declared in `include/opticbus.h`. All functions
//! return 0 on failure and non-zero on success unless stated otherwise.

use optic_client::{OpticClient, TelemetryReader};
use optic_protocol::{Modality, VisionTelemetry};
use std::ffi::c_void;

pub const OPTIC_ABI_VERSION: u32 = 1;

/// Flat summary for C callers (see `include/opticbus.h`; keep the layout in sync).
#[repr(C)]
#[derive(Copy, Clone, Debug, Default)]
pub struct OpticTelemetrySummary {
    pub abi_version: u32,
    pub timestamp_us: u64,
    pub e2e_latency_us: u32,
    pub face_count: u8,
    pub hand_count: u8,
    pub intruder_alert: u8,
    pub face_valid: u8,
    pub face_confidence: f32,
    pub eye_center_raw_mm: [f32; 3],
    pub head_euler_deg: [f32; 3],
    pub gaze_raw_rad: [f32; 2],
    pub gaze_screen_uv: [f32; 2],
    pub gaze_confidence: f32,
    pub status_flags: u8,
}

pub struct OpticReader {
    reader: TelemetryReader,
}

#[no_mangle]
pub extern "C" fn optic_abi_version() -> u32 {
    OPTIC_ABI_VERSION
}

/// Open the shared telemetry mailbox. Returns null when no host has published yet.
#[no_mangle]
pub extern "C" fn optic_reader_open() -> *mut OpticReader {
    match TelemetryReader::open() {
        Ok(reader) => Box::into_raw(Box::new(OpticReader { reader })),
        Err(_) => std::ptr::null_mut(),
    }
}

/// Copy the latest raw `VisionTelemetry` (7360 bytes) into `out`. Returns 1 on success.
/// # Safety
/// Pointers must be valid handles/out-buffers as documented in `include/opticbus.h`.
#[no_mangle]
pub unsafe extern "C" fn optic_reader_latest_raw(
    reader: *const OpticReader,
    out: *mut c_void,
    out_len: usize,
) -> i32 {
    if reader.is_null() || out.is_null() || out_len < core::mem::size_of::<VisionTelemetry>() {
        return 0;
    }
    let Some(frame) = (*reader).reader.latest() else {
        return 0;
    };
    std::ptr::copy_nonoverlapping(
        &frame as *const VisionTelemetry as *const u8,
        out as *mut u8,
        core::mem::size_of::<VisionTelemetry>(),
    );
    1
}

/// Copy a flat summary of the latest frame (and mailbox status flags) into `out`.
/// # Safety
/// Pointers must be valid handles/out-buffers as documented in `include/opticbus.h`.
#[no_mangle]
pub unsafe extern "C" fn optic_reader_latest_summary(
    reader: *const OpticReader,
    out: *mut OpticTelemetrySummary,
) -> i32 {
    if reader.is_null() || out.is_null() {
        return 0;
    }
    let Some(frame) = (*reader).reader.latest() else {
        return 0;
    };
    let (_, _, flags) = (*reader).reader.status();
    let face = frame.faces[0];
    *out = OpticTelemetrySummary {
        abi_version: OPTIC_ABI_VERSION,
        timestamp_us: frame.timestamp_us,
        e2e_latency_us: frame.e2e_latency_us,
        face_count: frame.face_count,
        hand_count: frame.hand_count,
        intruder_alert: frame.intruder_alert,
        face_valid: face.valid,
        face_confidence: face.confidence,
        eye_center_raw_mm: face.eye_center_raw_mm,
        head_euler_deg: face.head_euler_deg,
        gaze_raw_rad: face.gaze_raw_rad,
        gaze_screen_uv: face.gaze_screen_uv,
        gaze_confidence: face.gaze_confidence,
        status_flags: flags,
    };
    1
}

/// # Safety
/// Pointers must be valid handles/out-buffers as documented in `include/opticbus.h`.
#[no_mangle]
pub unsafe extern "C" fn optic_reader_close(reader: *mut OpticReader) {
    if !reader.is_null() {
        drop(Box::from_raw(reader));
    }
}

/// Connect to the running host control pipe. Returns null when no host is running.
#[no_mangle]
pub extern "C" fn optic_client_open() -> *mut OpticClient {
    match OpticClient::connect() {
        Ok(client) => Box::into_raw(Box::new(client)),
        Err(_) => std::ptr::null_mut(),
    }
}

/// # Safety
/// Pointers must be valid handles/out-buffers as documented in `include/opticbus.h`.
#[no_mangle]
pub unsafe extern "C" fn optic_client_close(client: *mut OpticClient) {
    if !client.is_null() {
        drop(Box::from_raw(client));
    }
}

/// Acquire a lease. `modality`: 1 = Guard, 2 = HeadEye, 3 = Hand. Returns the lease id, or 0.
/// The caller must heartbeat and release the lease explicitly.
/// # Safety
/// Pointers must be valid handles/out-buffers as documented in `include/opticbus.h`.
#[no_mangle]
pub unsafe extern "C" fn optic_client_acquire(client: *mut OpticClient, modality: u8) -> u64 {
    if client.is_null() {
        return 0;
    }
    let Some(modality) = Modality::from_u8(modality) else {
        return 0;
    };
    if modality == Modality::Idle {
        return 0;
    }
    (*client).acquire_lease_id(modality).unwrap_or(0)
}

/// # Safety
/// Pointers must be valid handles/out-buffers as documented in `include/opticbus.h`.
#[no_mangle]
pub unsafe extern "C" fn optic_client_heartbeat(
    client: *mut OpticClient,
    modality: u8,
    lease_id: u64,
) -> i32 {
    if client.is_null() || lease_id == 0 {
        return 0;
    }
    let Some(modality) = Modality::from_u8(modality) else {
        return 0;
    };
    match (*client).heartbeat_lease(lease_id, modality) {
        Ok(true) => 1,
        _ => 0,
    }
}

/// # Safety
/// Pointers must be valid handles/out-buffers as documented in `include/opticbus.h`.
#[no_mangle]
pub unsafe extern "C" fn optic_client_release(
    client: *mut OpticClient,
    modality: u8,
    lease_id: u64,
) -> i32 {
    if client.is_null() || lease_id == 0 {
        return 0;
    }
    let Some(modality) = Modality::from_u8(modality) else {
        return 0;
    };
    if (*client).release_lease(lease_id, modality).is_ok() {
        1
    } else {
        0
    }
}

/// Submit an online click/dwell anchor. Returns the paired frame timestamp, or 0 on failure.
/// # Safety
/// Pointers must be valid handles/out-buffers as documented in `include/opticbus.h`.
#[no_mangle]
pub unsafe extern "C" fn optic_client_submit_anchor(
    client: *mut OpticClient,
    lease_id: u64,
    target_u: f32,
    target_v: f32,
    frame_timestamp_us: u64,
) -> u64 {
    if client.is_null() || lease_id == 0 {
        return 0;
    }
    (*client)
        .submit_gaze_anchor(lease_id, [target_u, target_v], frame_timestamp_us)
        .unwrap_or(0)
}

/// Read anchor count and last robust-fit RMS residual. `residual_uv < 0` means not fitted yet.
/// # Safety
/// Pointers must be valid handles/out-buffers as documented in `include/opticbus.h`.
#[no_mangle]
pub unsafe extern "C" fn optic_client_query_gaze_stats(
    client: *mut OpticClient,
    out_anchors: *mut u64,
    out_residual_uv: *mut f32,
) -> i32 {
    if client.is_null() {
        return 0;
    }
    let Ok(stats) = (*client).query_gaze_stats() else {
        return 0;
    };
    if !out_anchors.is_null() {
        *out_anchors = stats.anchors as u64;
    }
    if !out_residual_uv.is_null() {
        *out_residual_uv = stats.residual_uv.unwrap_or(-1.0);
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_struct_is_plain_data_and_versioned() {
        let s = OpticTelemetrySummary::default();
        assert_eq!(s.abi_version, 0);
        assert_eq!(optic_abi_version(), OPTIC_ABI_VERSION);
        assert!(core::mem::size_of::<OpticTelemetrySummary>() > 0);
    }

    #[test]
    fn null_handles_are_rejected() {
        unsafe {
            assert_eq!(optic_reader_latest_raw(std::ptr::null(), std::ptr::null_mut(), 0), 0);
            assert_eq!(optic_reader_latest_summary(std::ptr::null(), std::ptr::null_mut()), 0);
            assert_eq!(optic_client_acquire(std::ptr::null_mut(), 2), 0);
            assert_eq!(optic_client_heartbeat(std::ptr::null_mut(), 2, 1), 0);
            assert_eq!(optic_client_release(std::ptr::null_mut(), 2, 1), 0);
            assert_eq!(optic_client_submit_anchor(std::ptr::null_mut(), 1, 0.5, 0.5, 0), 0);
            assert_eq!(optic_client_query_gaze_stats(std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()), 0);
            optic_reader_close(std::ptr::null_mut());
            optic_client_close(std::ptr::null_mut());
        }
    }
}
