//! OpticBus host: Win32 camera capture, modality arbitration and IPC services.

pub mod ipc_shm;
pub mod calibration_store;
pub mod camera_mf;
pub mod display;
pub mod gaze_calib;
pub mod ipc_pipe;
pub mod lease;
pub mod pipeline;
pub mod power;
pub mod power_notify;
pub mod sched;
pub mod sla;
pub mod tray;
