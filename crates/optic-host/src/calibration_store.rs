//! On-disk calibration store: `%LOCALAPPDATA%\OpticBus\calibration.bin`.
//!
//! Container layout (little-endian):
//! magic "OGST" | version u16 | count u32 | { key u64, OGCL record (136 B) } * count | crc32 u32

use optic_core::geometry::{CalibError, GazeCalibration, CALIB_BYTES};
use std::fs;
use std::path::{Path, PathBuf};

pub const STORE_MAGIC: [u8; 4] = *b"OGST";
pub const STORE_VERSION: u16 = 2;
const HEADER_LEN: usize = 4 + 2 + 4;
const ENTRY_LEN: usize = 8 + CALIB_BYTES;

#[derive(Debug)]
pub enum StoreError {
    Io(std::io::Error),
    Corrupt(&'static str),
    Calib(CalibError),
}

impl core::fmt::Display for StoreError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            StoreError::Io(e) => write!(f, "io error: {e}"),
            StoreError::Corrupt(why) => write!(f, "corrupt calibration store: {why}"),
            StoreError::Calib(e) => write!(f, "invalid calibration record: {e}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> Self {
        StoreError::Io(e)
    }
}

impl From<CalibError> for StoreError {
    fn from(e: CalibError) -> Self {
        StoreError::Calib(e)
    }
}

/// Stable key for `(camera instance id, monitor EDID hash)`.
pub fn device_key(camera_id: &str, edid_hash: u64) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &b in camera_id.as_bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash ^ edid_hash
}

#[derive(Clone, Debug, Default)]
pub struct CalibrationStore {
    entries: Vec<(u64, GazeCalibration)>,
}

impl CalibrationStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, key: u64) -> Option<&GazeCalibration> {
        self.entries.iter().find(|(k, _)| *k == key).map(|(_, c)| c)
    }

    pub fn insert(&mut self, key: u64, calib: GazeCalibration) {
        match self.entries.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = calib,
            None => self.entries.push((key, calib)),
        }
    }

    pub fn remove(&mut self, key: u64) -> bool {
        let before = self.entries.len();
        self.entries.retain(|(k, _)| *k != key);
        self.entries.len() != before
    }

    /// `%LOCALAPPDATA%\OpticBus\calibration.bin`.
    pub fn default_path() -> Option<PathBuf> {
        let base = std::env::var_os("LOCALAPPDATA")?;
        Some(PathBuf::from(base).join("OpticBus").join("calibration.bin"))
    }

    pub fn load(path: &Path) -> Result<Self, StoreError> {
        let bytes = match fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::new()),
            Err(e) => return Err(StoreError::Io(e)),
        };
        Self::from_bytes(&bytes)
    }

    pub fn save(&self, path: &Path) -> Result<(), StoreError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let bytes = self.to_bytes();
        let tmp = path.with_extension("bin.tmp");
        fs::write(&tmp, &bytes)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER_LEN + self.entries.len() * ENTRY_LEN + 4);
        out.extend_from_slice(&STORE_MAGIC);
        out.extend_from_slice(&STORE_VERSION.to_le_bytes());
        out.extend_from_slice(&(self.entries.len() as u32).to_le_bytes());
        for (key, calib) in &self.entries {
            out.extend_from_slice(&key.to_le_bytes());
            out.extend_from_slice(&calib.to_bytes());
        }
        let crc = crc32(&out);
        out.extend_from_slice(&crc.to_le_bytes());
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, StoreError> {
        if bytes.len() < HEADER_LEN + 4 {
            return Err(StoreError::Corrupt("short header"));
        }
        if bytes[0..4] != STORE_MAGIC {
            return Err(StoreError::Corrupt("magic"));
        }
        let version = u16::from_le_bytes([bytes[4], bytes[5]]);
        if version != STORE_VERSION {
            return Err(StoreError::Corrupt("version"));
        }
        let count = u32::from_le_bytes([bytes[6], bytes[7], bytes[8], bytes[9]]) as usize;
        let expected = HEADER_LEN + count * ENTRY_LEN + 4;
        if bytes.len() != expected {
            return Err(StoreError::Corrupt("length"));
        }
        let stored_crc = u32::from_le_bytes([
            bytes[expected - 4],
            bytes[expected - 3],
            bytes[expected - 2],
            bytes[expected - 1],
        ]);
        if crc32(&bytes[..expected - 4]) != stored_crc {
            return Err(StoreError::Corrupt("checksum"));
        }
        let mut entries = Vec::with_capacity(count);
        let mut off = HEADER_LEN;
        for _ in 0..count {
            let key = u64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
            off += 8;
            let calib = GazeCalibration::from_bytes(&bytes[off..off + CALIB_BYTES])?;
            off += CALIB_BYTES;
            entries.push((key, calib));
        }
        Ok(Self { entries })
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;
    use optic_core::geometry::CalibrationSample;

    fn sample_calib(offset: f32) -> GazeCalibration {
        let samples: Vec<CalibrationSample> = (0..7)
            .map(|i| {
                let gaze = [i as f32 * 0.05 - 0.15, 0.05];
                CalibrationSample {
                    gaze_raw_rad: gaze,
                    head_euler_deg: [0.0, 0.0, 0.0],
                    blend_gaze: [gaze[0], gaze[1], 0.2, 0.3, 0.4],
                    target_uv: [0.5 + gaze[0] + offset, 0.5 + gaze[1]],
                    confidence: 1.0,
                }
            })
            .collect();
        GazeCalibration::fit(&samples).unwrap()
    }

    #[test]
    fn device_key_is_stable_and_depends_on_both_inputs() {
        let a = device_key("USB2.0 HD UVC WebCam", 0xABCD);
        let b = device_key("USB2.0 HD UVC WebCam", 0xABCD);
        let c = device_key("USB2.0 HD UVC WebCam", 0xABCE);
        let d = device_key("Other Camera", 0xABCD);
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_ne!(a, d);
    }

    #[test]
    fn save_load_round_trip_and_missing_file_is_empty() {
        let dir = std::env::temp_dir().join(format!("opticbus_calib_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("calibration.bin");

        let empty = CalibrationStore::load(&path).unwrap();
        assert!(empty.is_empty());

        let mut store = CalibrationStore::new();
        let k1 = device_key("cam-a", 1);
        let k2 = device_key("cam-b", 2);
        store.insert(k1, sample_calib(0.0));
        store.insert(k2, sample_calib(0.1));
        store.save(&path).unwrap();

        let loaded = CalibrationStore::load(&path).unwrap();
        assert_eq!(loaded.len(), 2);
        let got = loaded.get(k1).expect("k1 present");
        assert_eq!(got.weights(), store.get(k1).unwrap().weights());

        let mut updated = loaded.clone();
        updated.remove(k1);
        updated.save(&path).unwrap();
        let reloaded = CalibrationStore::load(&path).unwrap();
        assert_eq!(reloaded.len(), 1);
        assert!(reloaded.get(k1).is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_payload_is_rejected() {
        let mut store = CalibrationStore::new();
        store.insert(42, sample_calib(0.0));
        let mut bytes = store.to_bytes();
        let mid = bytes.len() / 2;
        bytes[mid] ^= 0xFF;
        assert!(matches!(
            CalibrationStore::from_bytes(&bytes),
            Err(StoreError::Corrupt(_)) | Err(StoreError::Calib(_))
        ));
        assert!(matches!(
            CalibrationStore::from_bytes(&bytes[..6]),
            Err(StoreError::Corrupt(_))
        ));
    }
}
