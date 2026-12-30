//! Named shared-memory telemetry mailbox: 4-slot seqlock with an atomic header.

use core::mem::size_of;
use core::ptr;
use core::sync::atomic::{fence, Ordering};
use optic_protocol::{
    Modality, TelemetryMailbox, VisionTelemetry, IPC_SDDL_FULL, OPTIC_MAGIC, PROTOCOL_VERSION,
};
use windows::core::{Error as WinError, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, BOOL, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_ALL_ACCESS,
    MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE,
};

pub const MAILBOX_SIZE: usize = size_of::<TelemetryMailbox>();

#[derive(Debug)]
pub enum ShmError {
    Create(WinError),
    Open(WinError),
    Map(WinError),
    Security(WinError),
}

impl core::fmt::Display for ShmError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            ShmError::Create(e) => write!(f, "CreateFileMappingW failed: {e}"),
            ShmError::Open(e) => write!(f, "OpenFileMappingW failed: {e}"),
            ShmError::Map(e) => write!(f, "MapViewOfFile failed: {e}"),
            ShmError::Security(e) => write!(f, "security descriptor setup failed: {e}"),
        }
    }
}

impl std::error::Error for ShmError {}

pub(crate) fn wide(s: &str) -> Vec<u16> {
    let mut v: Vec<u16> = s.encode_utf16().collect();
    if v.last() != Some(&0) {
        v.push(0);
    }
    v
}

pub(crate) fn build_sd(sddl: &str) -> Result<PSECURITY_DESCRIPTOR, ShmError> {
    let w = wide(sddl);
    let mut sd = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(w.as_ptr()), 1, &mut sd, None)
            .map_err(ShmError::Security)?;
    }
    Ok(sd)
}

pub struct SharedMailbox {
    mapping: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
}

// The mapping is process-wide; the host is the single writer, clients are readers.
unsafe impl Send for SharedMailbox {}
unsafe impl Sync for SharedMailbox {}

impl SharedMailbox {
    /// Host side: create the mapping with DACL + mandatory label, zero it, then publish the magic.
    pub fn create(name: &str) -> Result<Self, ShmError> {
        let w = wide(name);
        let sd = build_sd(IPC_SDDL_FULL)?;
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: BOOL(0),
        };
        let mapping = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                Some(&sa),
                PAGE_READWRITE,
                0,
                MAILBOX_SIZE as u32,
                PCWSTR(w.as_ptr()),
            )
        };
        unsafe {
            windows::Win32::Foundation::LocalFree(windows::Win32::Foundation::HLOCAL(sd.0));
        }
        let mapping = mapping.map_err(ShmError::Create)?;

        let view = unsafe { MapViewOfFile(mapping, FILE_MAP_ALL_ACCESS, 0, 0, MAILBOX_SIZE) };
        if view.Value.is_null() {
            let err = WinError::from_win32();
            unsafe {
                let _ = CloseHandle(mapping);
            }
            return Err(ShmError::Map(err));
        }

        unsafe {
            ptr::write_bytes(view.Value as *mut u8, 0, MAILBOX_SIZE);
            let m = &*(view.Value as *const TelemetryMailbox);
            m.status.store(
                TelemetryMailbox::pack_status(PROTOCOL_VERSION, Modality::Idle, 0),
                Ordering::Relaxed,
            );
            m.write_index.store(0, Ordering::Relaxed);
            m.magic.store(OPTIC_MAGIC, Ordering::Release);
        }

        Ok(Self { mapping, view })
    }

    /// Client side: open an existing mapping created by the host.
    pub fn open(name: &str) -> Result<Self, ShmError> {
        let w = wide(name);
        let mapping =
            unsafe { OpenFileMappingW(FILE_MAP_ALL_ACCESS.0, BOOL(0), PCWSTR(w.as_ptr())) }
                .map_err(ShmError::Open)?;
        let view = unsafe { MapViewOfFile(mapping, FILE_MAP_ALL_ACCESS, 0, 0, MAILBOX_SIZE) };
        if view.Value.is_null() {
            let err = WinError::from_win32();
            unsafe {
                let _ = CloseHandle(mapping);
            }
            return Err(ShmError::Map(err));
        }
        Ok(Self { mapping, view })
    }

    fn mailbox(&self) -> &TelemetryMailbox {
        // SAFETY: view is mapped for MAILBOX_SIZE bytes for the lifetime of `self`.
        unsafe { &*(self.view.Value as *const TelemetryMailbox) }
    }

    pub fn is_initialized(&self) -> bool {
        self.mailbox().magic.load(Ordering::Acquire) == OPTIC_MAGIC
    }

    pub fn protocol_version(&self) -> u16 {
        let (v, _, _) =
            TelemetryMailbox::unpack_status(self.mailbox().status.load(Ordering::Acquire));
        v
    }

    pub fn status(&self) -> (u16, u8, u8) {
        TelemetryMailbox::unpack_status(self.mailbox().status.load(Ordering::Acquire))
    }

    pub fn set_status(&self, modality: Modality, flags: u8) {
        let m = self.mailbox();
        m.status.store(
            TelemetryMailbox::pack_status(PROTOCOL_VERSION, modality, flags),
            Ordering::Release,
        );
    }

    /// Publish one telemetry frame into the next slot (single writer).
    pub fn publish(&self, telemetry: &VisionTelemetry, modality: Modality, flags: u8) {
        let m = self.mailbox();
        let current = m.write_index.load(Ordering::Relaxed);
        let next = current.wrapping_add(1) & 3;
        let slot = &m.slots[next as usize];
        slot.seq.fetch_add(1, Ordering::SeqCst);
        // SAFETY: the odd sequence number tells readers to retry; payload is plain data.
        unsafe {
            ptr::write_volatile(
                ptr::addr_of!(slot.payload) as *mut VisionTelemetry,
                *telemetry,
            );
        }
        slot.seq.fetch_add(1, Ordering::SeqCst);
        m.write_index.store(next, Ordering::Release);
        m.status.store(
            TelemetryMailbox::pack_status(PROTOCOL_VERSION, modality, flags),
            Ordering::Release,
        );
    }

    /// Lock-free read of the newest consistent frame.
    pub fn read_latest(&self) -> Option<VisionTelemetry> {
        let m = self.mailbox();
        if m.magic.load(Ordering::Acquire) != OPTIC_MAGIC {
            return None;
        }
        for _ in 0..16 {
            let idx = (m.write_index.load(Ordering::Acquire) & 3) as usize;
            if let Some(payload) = self.read_slot(idx) {
                return Some(payload);
            }
        }
        None
    }

    /// Lock-free read of the slot carrying `timestamp_us == ts` (newest match wins).
    /// Used to pair a gaze calibration sample with the frame the client was looking at.
    pub fn read_by_timestamp(&self, ts: u64) -> Option<VisionTelemetry> {
        let m = self.mailbox();
        if m.magic.load(Ordering::Acquire) != OPTIC_MAGIC {
            return None;
        }
        let newest = m.write_index.load(Ordering::Acquire) & 3;
        for step in 1..=4u32 {
            let idx = ((newest + 4 - step) & 3) as usize;
            if let Some(payload) = self.read_slot(idx) {
                if payload.timestamp_us == ts {
                    return Some(payload);
                }
            }
        }
        None
    }

    fn read_slot(&self, idx: usize) -> Option<VisionTelemetry> {
        let m = self.mailbox();
        for _ in 0..16 {
            let slot = &m.slots[idx];
            let s1 = slot.seq.load(Ordering::Acquire);
            if s1 == 0 || s1 & 1 != 0 {
                continue;
            }
            // SAFETY: seqlock read; validated by re-reading `seq` below.
            let payload = unsafe { ptr::read_volatile(ptr::addr_of!(slot.payload)) };
            fence(Ordering::Acquire);
            let s2 = slot.seq.load(Ordering::Acquire);
            if s1 == s2 {
                return Some(payload);
            }
        }
        None
    }
}

impl Drop for SharedMailbox {
    fn drop(&mut self) {
        unsafe {
            let _ = UnmapViewOfFile(self.view);
            let _ = CloseHandle(self.mapping);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use std::thread;

    fn unique_name(tag: &str) -> String {
        static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        format!("Local\\OpticBus_Test_{}_{}_{}", std::process::id(), tag, n)
    }

    fn sample(ts: u64) -> VisionTelemetry {
        let mut t = VisionTelemetry {
            timestamp_us: ts,
            e2e_latency_us: ts as u32,
            face_count: (ts & 0xFF) as u8,
            hand_count: 0,
            intruder_alert: 0,
            _pad0: 0,
            faces: [optic_protocol::FaceTelemetry {
                valid: 0,
                confidence: 0.0,
                eye_center_raw_mm: [0.0; 3],
                eye_center_filtered_mm: [0.0; 3],
                head_euler_deg: [0.0; 3],
                gaze_raw_rad: [0.0; 2],
                gaze_screen_uv: [0.0; 2],
                gaze_confidence: 0.0,
                blendshapes: [0.0; 52],
            }; 4],
            hands: [optic_protocol::HandTelemetry {
                valid: 0,
                is_right_hand: 0,
                confidence: 0.0,
                joints_3d: [[0.0; 3]; 21],
            }; 2],
            raw_face_landmarks: [[0.0; 3]; 478],
        };
        t.faces[0].valid = 1;
        t.faces[0].eye_center_raw_mm = [1.0, 2.0, 3.0];
        t
    }

    #[test]
    fn create_publish_and_read_round_trip() {
        let name = unique_name("roundtrip");
        let host = SharedMailbox::create(&name).expect("create mapping");
        assert!(host.is_initialized());
        assert_eq!(host.protocol_version(), PROTOCOL_VERSION);
        assert!(host.read_latest().is_none(), "no frame published yet");

        let client = SharedMailbox::open(&name).expect("open mapping");
        assert!(client.is_initialized());

        let frame = sample(1234);
        host.publish(&frame, Modality::HeadEye, 0b1000);
        let got = client.read_latest().expect("frame available");
        assert_eq!(got.timestamp_us, 1234);
        assert_eq!(got.e2e_latency_us, 1234);
        assert_eq!(got.faces[0].eye_center_raw_mm, [1.0, 2.0, 3.0]);
        let (version, modality, flags) = client.status();
        assert_eq!(version, PROTOCOL_VERSION);
        assert_eq!(modality, Modality::HeadEye as u8);
        assert_eq!(flags, 0b1000);
    }

    #[test]
    fn four_slots_rotate_and_reader_always_gets_newest() {
        let name = unique_name("rotate");
        let host = SharedMailbox::create(&name).unwrap();
        let client = SharedMailbox::open(&name).unwrap();
        for i in 1..=9u64 {
            host.publish(&sample(i * 100), Modality::Hand, 0);
            let got = client.read_latest().unwrap();
            assert_eq!(got.timestamp_us, i * 100);
        }
    }

    #[test]
    fn concurrent_writer_never_exposes_torn_payload() {
        let name = unique_name("torn");
        let host = Arc::new(SharedMailbox::create(&name).unwrap());
        let client = Arc::new(SharedMailbox::open(&name).unwrap());
        let stop = Arc::new(AtomicBool::new(false));

        let w = {
            let host = Arc::clone(&host);
            thread::spawn(move || {
                for i in 1..=20_000u64 {
                    let mut frame = sample(i);
                    frame.faces[0].confidence = i as f32;
                    frame.faces[0].gaze_screen_uv = [(i % 100) as f32 / 100.0, 0.5];
                    host.publish(&frame, Modality::HeadEye, 0);
                }
            })
        };
        let r = {
            let client = Arc::clone(&client);
            let stop = Arc::clone(&stop);
            thread::spawn(move || {
                let mut reads = 0u64;
                while !stop.load(Ordering::Relaxed) {
                    if let Some(t) = client.read_latest() {
                        let ts = t.timestamp_us;
                        assert_eq!(t.e2e_latency_us, ts as u32, "torn field");
                        assert_eq!(t.face_count, (ts & 0xFF) as u8, "torn field");
                        assert_eq!(t.faces[0].confidence, ts as f32, "torn face");
                        reads += 1;
                    }
                }
                reads
            })
        };
        w.join().unwrap();
        stop.store(true, Ordering::Relaxed);
        let reads = r.join().unwrap();
        assert!(reads > 0, "reader never observed a frame");
    }

    #[test]
    fn read_by_timestamp_finds_rotating_slots() {
        let mb = SharedMailbox::create(&unique_name("ts")).unwrap();
        for i in 0..4u64 {
            mb.publish(&sample(100 + i), Modality::Idle, 0);
        }
        assert_eq!(mb.read_by_timestamp(103).unwrap().timestamp_us, 103);
        assert_eq!(mb.read_by_timestamp(100).unwrap().timestamp_us, 100);
        assert!(mb.read_by_timestamp(999).is_none());
        // A fifth publish rotates slot 0 away.
        mb.publish(&sample(200), Modality::Idle, 0);
        assert!(mb.read_by_timestamp(100).is_none());
        assert_eq!(mb.read_by_timestamp(200).unwrap().timestamp_us, 200);
    }

    #[test]
    fn open_missing_mapping_fails() {
        let name = unique_name("missing");
        assert!(matches!(SharedMailbox::open(&name), Err(ShmError::Open(_))));
    }
}
