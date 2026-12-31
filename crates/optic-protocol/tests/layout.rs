use core::mem::{offset_of, size_of};
use optic_protocol::*;

#[test]
fn kernel_object_names_are_single_backslash_utf16_ready() {
    assert_eq!(SHM_NAME.as_bytes(), b"Local\\OpticBus_Telemetry_v1\0");
    assert_eq!(PIPE_NAME.as_bytes(), b"\\\\.\\pipe\\OpticBus_Control_v1\0");
    assert_eq!(
        HOST_MUTEX_NAME.as_bytes(),
        b"Local\\OpticBus_Host_SingleInstance_v1\0"
    );
    assert_eq!(IPC_SDDL.as_bytes(), b"D:(A;;GA;;;OW)(A;;GA;;;SY)\0");
    assert_eq!(IPC_LABEL_SDDL.as_bytes(), b"S:(ML;;NWNR;;;ME)\0");
}

#[test]
fn frozen_layout_offsets() {
    assert_eq!(size_of::<TelemetryMailbox>(), 29_760);
    assert_eq!(offset_of!(TelemetryMailbox, write_index), 8);
    assert_eq!(offset_of!(TelemetryMailbox, slots), 64);
    assert_eq!(offset_of!(SeqlockSlot, payload), 64);
    assert_eq!(offset_of!(VisionTelemetry, faces), 16);
    assert_eq!(offset_of!(VisionTelemetry, hands), 1104);
    assert_eq!(offset_of!(VisionTelemetry, raw_face_landmarks), 1624);
    assert_eq!(size_of::<ControlRequest>(), 40);
    assert_eq!(offset_of!(ControlRequest, lease_id), 16);
    assert_eq!(offset_of!(ControlRequest, frame_timestamp_us), 32);
    assert_eq!(size_of::<ControlResponse>(), 24);
    assert_eq!(offset_of!(ControlResponse, frame_timestamp_us), 16);
}

#[test]
fn status_word_packs_version_modality_and_flags() {
    let flags = status_flags::LID_CLOSED | status_flags::CAMERA_RECOVERING;
    let word = TelemetryMailbox::pack_status(PROTOCOL_VERSION, Modality::HeadEye, flags);
    assert_eq!(
        TelemetryMailbox::unpack_status(word),
        (PROTOCOL_VERSION, Modality::HeadEye as u8, flags)
    );
    assert_eq!(Modality::from_u8(3), Some(Modality::Hand));
    assert_eq!(Modality::from_u8(9), None);
    assert!(Modality::Hand.priority() > Modality::HeadEye.priority());
    assert!(Modality::HeadEye.priority() > Modality::Guard.priority());
    assert!(Modality::Guard.priority() > Modality::Idle.priority());
}

#[test]
fn drift_control_ops_decode_and_gaze_flags_are_distinct() {
    for op in [
        ControlOp::AcquireLease,
        ControlOp::ReleaseLease,
        ControlOp::Heartbeat,
        ControlOp::StartGazeCalibration,
        ControlOp::SubmitGazeSample,
        ControlOp::CommitGazeCalibration,
        ControlOp::ClearGazeCalibration,
        ControlOp::QueryStatus,
        ControlOp::CommitGazeDrift,
        ControlOp::ClearGazeDrift,
        ControlOp::SubmitGazeAnchor,
        ControlOp::QueryGazeStats,
    ] {
        assert_eq!(ControlOp::from_u8(op as u8), Some(op));
    }
    assert_eq!(ControlOp::CommitGazeDrift as u8, 9);
    assert_eq!(ControlOp::ClearGazeDrift as u8, 10);
    assert_eq!(ControlOp::SubmitGazeAnchor as u8, 11);
    assert_eq!(ControlOp::QueryGazeStats as u8, 12);
    assert_eq!(ControlOp::from_u8(0), None);
    assert_eq!(ControlOp::from_u8(13), None);
    assert_eq!(ControlOp::from_u8(255), None);
    let gaze = status_flags::GAZE_CALIBRATED
        | status_flags::GAZE_DRIFT_ACTIVE
        | status_flags::GAZE_POSE_OFFSET;
    assert_eq!(status_flags::GAZE_DRIFT_ACTIVE, 1 << 4);
    assert_eq!(status_flags::GAZE_POSE_OFFSET, 1 << 5);
    let word = TelemetryMailbox::pack_status(PROTOCOL_VERSION, Modality::HeadEye, gaze);
    assert_eq!(
        TelemetryMailbox::unpack_status(word),
        (PROTOCOL_VERSION, Modality::HeadEye as u8, gaze)
    );
}
