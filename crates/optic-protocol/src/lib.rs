//! Frozen binary contract between `optic-host` and `optic-client`.
//!
//! Layout is frozen: every `repr(C)` struct has a `const` size assertion below and is
//! covered by `tests/layout.rs`. Bump `PROTOCOL_VERSION` (and the shm/pipe names) on any change.

#![no_std]

use core::sync::atomic::{AtomicU32, AtomicU64};

pub const OPTIC_MAGIC: u32 = 0x4F50_5443; // "OPTC"
pub const PROTOCOL_VERSION: u16 = 1;
pub const SHM_NAME: &str = "Local\\OpticBus_Telemetry_v1\0";
pub const PIPE_NAME: &str = "\\\\.\\pipe\\OpticBus_Control_v1\0";
pub const HOST_MUTEX_NAME: &str = "Local\\OpticBus_Host_SingleInstance_v1\0";
/// DACL: owner + SYSTEM only.
pub const IPC_SDDL: &str = "D:(A;;GA;;;OW)(A;;GA;;;SY)\0";
/// Mandatory label: Medium integrity, no-write-up + no-read-up for lower-IL processes.
/// The DACL alone does not stop same-user low-integrity sandboxes from reading the telemetry.
pub const IPC_LABEL_SDDL: &str = "S:(ML;;NWNR;;;ME)\0";
/// Combined descriptor used at object creation (DACL + mandatory label).
pub const IPC_SDDL_FULL: &str = "D:(A;;GA;;;OW)(A;;GA;;;SY)S:(ML;;NWNR;;;ME)\0";

#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Modality {
    Idle = 0,
    Guard = 1,
    HeadEye = 2,
    Hand = 3,
}

impl Modality {
    /// Higher value wins arbitration. `Hand` preempts `HeadEye`, which preempts `Guard`.
    pub const fn priority(self) -> u8 {
        self as u8
    }

    pub const fn from_u8(v: u8) -> Option<Modality> {
        match v {
            0 => Some(Modality::Idle),
            1 => Some(Modality::Guard),
            2 => Some(Modality::HeadEye),
            3 => Some(Modality::Hand),
            _ => None,
        }
    }
}

pub mod status_flags {
    pub const MODALITY_YIELDED: u8 = 1 << 0;
    pub const LID_CLOSED: u8 = 1 << 1;
    pub const CAMERA_RECOVERING: u8 = 1 << 2;
    pub const GAZE_CALIBRATED: u8 = 1 << 3;
    /// A session drift correction (stretch + translate) is applied on top of the calibration.
    pub const GAZE_DRIFT_ACTIVE: u8 = 1 << 4;
    /// The live head pose / eye distance drifted away from the calibrated reference posture.
    pub const GAZE_POSE_OFFSET: u8 = 1 << 5;
}

pub mod control_status {
    pub const OK: u8 = 0;
    pub const YIELDED_TO_HIGHER_PRIORITY: u8 = 1;
    pub const INVALID_REQUEST: u8 = 2;
    pub const BUSY: u8 = 3;
}

/// Shared-memory header followed by four seqlock slots.
///
/// Publication order: zero the whole mapping, fill the slots, store `write_index = 0`,
/// then `magic.store(OPTIC_MAGIC, Release)`. Readers must see `magic == OPTIC_MAGIC`
/// (Acquire) before trusting any other field.
#[repr(C, align(64))]
pub struct TelemetryMailbox {
    pub magic: AtomicU32,
    /// Packed status word: bits `0..16` = protocol version, `16..24` = active modality,
    /// `24..32` = `status_flags`.
    pub status: AtomicU32,
    pub write_index: AtomicU32,
    pub _pad: [u8; 52],
    pub slots: [SeqlockSlot; 4],
}

impl TelemetryMailbox {
    pub const fn pack_status(version: u16, modality: Modality, flags: u8) -> u32 {
        (version as u32) | ((modality as u32) << 16) | ((flags as u32) << 24)
    }

    pub const fn unpack_status(word: u32) -> (u16, u8, u8) {
        (
            (word & 0xFFFF) as u16,
            ((word >> 16) & 0xFF) as u8,
            ((word >> 24) & 0xFF) as u8,
        )
    }
}

#[repr(C, align(64))]
pub struct SeqlockSlot {
    /// Odd = writer in progress (readers retry); even = committed. `0` means never written.
    pub seq: AtomicU64,
    pub payload: VisionTelemetry,
}

#[repr(C, align(64))]
#[derive(Copy, Clone)]
pub struct VisionTelemetry {
    /// `QueryPerformanceCounter` converted to microseconds via `QueryPerformanceFrequency`.
    pub timestamp_us: u64,
    pub e2e_latency_us: u32,
    /// Number of valid faces published (primary operator in `faces[0]`, extra faces after it).
    pub face_count: u8,
    pub hand_count: u8,
    /// Guard only: 1 when at least one face is detected while Guard is armed (0 otherwise).
    pub intruder_alert: u8,
    pub _pad0: u8,
    /// `faces[0]` is always the primary operator.
    pub faces: [FaceTelemetry; 4],
    pub hands: [HandTelemetry; 2],
    /// Primary operator raw 3D mesh (MediaPipe Face Landmarker order, 468 mesh + 10 iris).
    pub raw_face_landmarks: [[f32; 3]; 478],
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct FaceTelemetry {
    /// 0 = invalid, 1 = valid.
    pub valid: u8,
    pub confidence: f32,
    /// Physical millimetres, origin at the bound display centre (+X user right, +Y up, +Z toward user).
    pub eye_center_raw_mm: [f32; 3],
    pub eye_center_filtered_mm: [f32; 3],
    /// `[Yaw, Pitch, Roll]` in degrees from the 6-DoF PnP solve on the 478 landmarks
    /// (+yaw = subject turns right, +pitch = looks up, +roll = tilt to right shoulder).
    pub head_euler_deg: [f32; 3],
    /// Raw eye-in-head gaze angles in radians (+X = user right, +Y = up) from the iris offset.
    pub gaze_raw_rad: [f32; 2],
    /// Screen landing point after calibration, `[0.0, 1.0]`, One-Euro filtered. Without an
    /// active calibration this is the placeholder `0.5 ± gaze_raw_rad / 2`.
    pub gaze_screen_uv: [f32; 2],
    pub gaze_confidence: f32,
    pub blendshapes: [f32; 52],
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct HandTelemetry {
    /// 0 = invalid, 1 = valid.
    pub valid: u8,
    /// 0 = left, 1 = right (subject's own hand, already corrected for non-mirrored frames).
    pub is_right_hand: u8,
    pub confidence: f32,
    /// 21 joints in metres, wrist-relative world landmarks.
    pub joints_3d: [[f32; 3]; 21],
}

// ================= Named-pipe control protocol (fixed-size, no serde) =================

#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ControlOp {
    AcquireLease = 1,
    ReleaseLease = 2,
    Heartbeat = 3,
    StartGazeCalibration = 4,
    SubmitGazeSample = 5,
    CommitGazeCalibration = 6,
    ClearGazeCalibration = 7,
    QueryStatus = 8,
    /// Fit a session drift correction (stretch + translate) from the samples submitted since
    /// `StartGazeCalibration` against the active calibration; the calibration itself is kept.
    CommitGazeDrift = 9,
    /// Drop the session drift correction (the calibration stays active).
    ClearGazeDrift = 10,
    /// Online click/dwell anchor: pair `target_uv` with the telemetry frame at
    /// `frame_timestamp_us` (0 = newest) and robustly refresh the session drift correction.
    SubmitGazeAnchor = 11,
    /// Read-only gaze calibration stats. Response: `lease_id` = accumulated anchor count,
    /// `frame_timestamp_us` = last robust-fit RMS residual in micro-UV (0 when not fitted yet).
    QueryGazeStats = 12,
}

impl ControlOp {
    /// Decode a wire op byte; `None` for any value outside the frozen set (malformed input
    /// must never form an invalid enum discriminant).
    pub const fn from_u8(v: u8) -> Option<ControlOp> {
        match v {
            1 => Some(ControlOp::AcquireLease),
            2 => Some(ControlOp::ReleaseLease),
            3 => Some(ControlOp::Heartbeat),
            4 => Some(ControlOp::StartGazeCalibration),
            5 => Some(ControlOp::SubmitGazeSample),
            6 => Some(ControlOp::CommitGazeCalibration),
            7 => Some(ControlOp::ClearGazeCalibration),
            8 => Some(ControlOp::QueryStatus),
            9 => Some(ControlOp::CommitGazeDrift),
            10 => Some(ControlOp::ClearGazeDrift),
            11 => Some(ControlOp::SubmitGazeAnchor),
            12 => Some(ControlOp::QueryGazeStats),
            _ => None,
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct ControlRequest {
    pub magic: u32,
    pub op: ControlOp,
    pub modality: Modality,
    pub sample_index: u8,
    pub _pad: u8,
    /// Informational only. The host identifies the caller with `GetNamedPipeClientProcessId`.
    pub client_pid: u32,
    pub lease_id: u64,
    /// Only meaningful for `SubmitGazeSample`.
    pub target_uv: [f32; 2],
    /// Only meaningful for `SubmitGazeSample`: the telemetry frame the client was looking at.
    /// `0` lets the host pair the sample with the newest frame.
    pub frame_timestamp_us: u64,
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct ControlResponse {
    pub magic: u32,
    pub status: u8,
    pub active_modality: Modality,
    pub _pad: [u8; 2],
    pub lease_id: u64,
    /// For `SubmitGazeSample`/`SubmitGazeAnchor`: timestamp of the frame actually paired.
    /// For `QueryGazeStats`: last robust anchor fit RMS residual in micro-UV (0 = none).
    pub frame_timestamp_us: u64,
}

const _: () = assert!(core::mem::size_of::<FaceTelemetry>() == 272);
const _: () = assert!(core::mem::size_of::<HandTelemetry>() == 260);
const _: () = assert!(core::mem::size_of::<VisionTelemetry>() == 7360);
const _: () = assert!(core::mem::size_of::<SeqlockSlot>() == 7424);
const _: () = assert!(core::mem::size_of::<TelemetryMailbox>() == 29760);
const _: () = assert!(core::mem::size_of::<ControlRequest>() == 40);
const _: () = assert!(core::mem::size_of::<ControlResponse>() == 24);
