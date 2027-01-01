//! On-disk calibration store: `%LOCALAPPDATA%\OpticBus\calibration.bin`.
//!
//! Container layout (little-endian):
//! magic "OGST" | version u16 | count u32 | { key u64, meta (16 B), OGCL record (184 B slot) } * count | crc32 u32
//!
//! Version 5 stores OGCL v8 records (vertical-eyelid interactions) in a 184-byte slot. A legacy
//! v7 record (160 B) or v6 record (136 B) loaded into a v5 store keeps its own header/fingerprint
//! and is zero-padded to the slot. Version 4 stores OGCL v7 records in a 160-byte slot (legacy v6
//! zero-padded); version 3 adds the 16-byte reference block (mean head pose during calibration +
//! mean eye distance) used to warn when the live posture drifts away from the calibrated one; v3
//! and v2 files contain 136-byte OGCL v6 records. Version 2 files (key + OGCL only) still load and
//! simply carry no reference metadata.

use optic_core::geometry::{CalibError, GazeCalibration, CALIB_BYTES, CALIB_BYTES_V6, CALIB_BYTES_V7};
use std::fs;
use std::path::{Path, PathBuf};

pub const STORE_MAGIC: [u8; 4] = *b"OGST";
pub const STORE_VERSION: u16 = 5;
pub const STORE_VERSION_V4: u16 = 4;
pub const STORE_VERSION_V3: u16 = 3;
pub const STORE_VERSION_LEGACY: u16 = 2;
const HEADER_LEN: usize = 4 + 2 + 4;
const META_LEN: usize = 16;
const ENTRY_LEN: usize = 8 + META_LEN + CALIB_BYTES;
const ENTRY_LEN_V4: usize = 8 + META_LEN + CALIB_BYTES_V7;
const ENTRY_LEN_V3: usize = 8 + META_LEN + CALIB_BYTES_V6;
const ENTRY_LEN_LEGACY: usize = 8 + CALIB_BYTES_V6;

/// Reference posture captured while calibrating; live telemetry is compared against it.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct CalibrationMeta {
    /// Mean PnP head pose `[yaw, pitch, roll]` in degrees over the accepted calibration samples.
    pub head_euler_deg: [f32; 3],
    /// Mean eye distance in millimetres (`eye_center_raw_mm[2]`); `0` when unavailable.
    pub eye_distance_mm: f32,
}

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

#[derive(Clone, Debug)]
struct StoreEntry {
    key: u64,
    calib: GazeCalibration,
    meta: Option<CalibrationMeta>,
}

#[derive(Clone, Debug, Default)]
pub struct CalibrationStore {
    entries: Vec<StoreEntry>,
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
        self.entries.iter().find(|e| e.key == key).map(|e| &e.calib)
    }

    pub fn get_meta(&self, key: u64) -> Option<&CalibrationMeta> {
        self.entries
            .iter()
            .find(|e| e.key == key)
            .and_then(|e| e.meta.as_ref())
    }

    pub fn insert(&mut self, key: u64, calib: GazeCalibration) {
        match self.entries.iter_mut().find(|e| e.key == key) {
            Some(slot) => slot.calib = calib,
            None => self.entries.push(StoreEntry {
                key,
                calib,
                meta: None,
            }),
        }
    }

    pub fn set_meta(&mut self, key: u64, meta: CalibrationMeta) {
        if let Some(slot) = self.entries.iter_mut().find(|e| e.key == key) {
            slot.meta = Some(meta);
        }
    }

    pub fn remove(&mut self, key: u64) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.key != key);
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
        for entry in &self.entries {
            out.extend_from_slice(&entry.key.to_le_bytes());
            let meta = entry.meta.unwrap_or_default();
            for v in meta.head_euler_deg.iter().chain([&meta.eye_distance_mm]) {
                out.extend_from_slice(&v.to_le_bytes());
            }
            let record = entry.calib.to_bytes();
            out.extend_from_slice(&record);
            out.resize(out.len() + (CALIB_BYTES - record.len()), 0);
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
        let (entry_len, has_meta, record_len) = match version {
            STORE_VERSION => (ENTRY_LEN, true, CALIB_BYTES),
            STORE_VERSION_V4 => (ENTRY_LEN_V4, true, CALIB_BYTES_V7),
            STORE_VERSION_V3 => (ENTRY_LEN_V3, true, CALIB_BYTES_V6),
            STORE_VERSION_LEGACY => (ENTRY_LEN_LEGACY, false, CALIB_BYTES_V6),
            _ => return Err(StoreError::Corrupt("version")),
        };
        let count = u32::from_le_bytes([bytes[6], bytes[7], bytes[8], bytes[9]]) as usize;
        let expected = count
            .checked_mul(entry_len)
            .and_then(|n| n.checked_add(HEADER_LEN + 4))
            .ok_or(StoreError::Corrupt("length"))?;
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
        // Duplicate keys collapse to the last entry, matching `insert` semantics.
        let mut store = Self::new();
        let mut off = HEADER_LEN;
        for _ in 0..count {
            let key = u64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
            off += 8;
            let mut meta = None;
            if has_meta {
                let mut vals = [0.0f32; 4];
                for v in vals.iter_mut() {
                    *v = f32::from_le_bytes(bytes[off..off + 4].try_into().unwrap());
                    off += 4;
                    if !v.is_finite() {
                        return Err(StoreError::Corrupt("non-finite meta"));
                    }
                }
                if vals[3] < 0.0 {
                    return Err(StoreError::Corrupt("negative distance"));
                }
                meta = Some(CalibrationMeta {
                    head_euler_deg: [vals[0], vals[1], vals[2]],
                    eye_distance_mm: vals[3],
                });
            }
            let calib = GazeCalibration::from_bytes(&bytes[off..off + record_len])?;
            off += record_len;
            store.insert(key, calib);
            if let Some(m) = meta {
                store.set_meta(key, m);
            }
        }
        Ok(store)
    }
}

pub(crate) fn crc32(data: &[u8]) -> u32 {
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
    use optic_core::geometry::{CalibrationSample, CALIB_BYTES_V6, CALIB_BYTES_V7};

    fn legacy_v6_record() -> Vec<u8> {
        // v6 feature order: [1, wx, wy, look_x, look_y, blink, squint, brow].
        let weights = [
            [0.5f32, 0.5],
            [1.0, 0.0],
            [0.0, -1.0],
            [0.1, 0.0],
            [0.0, 0.2],
            [0.0, 0.0],
            [0.0, 0.0],
            [0.0, 0.0],
        ];
        let ranges = [
            -0.5f32, -0.5, -1.0, -1.0, 0.0, 0.0, 0.0,
            0.5, 0.5, 1.0, 1.0, 1.0, 1.0, 1.0,
        ];
        let mut out = vec![0u8; CALIB_BYTES_V6];
        out[0..4].copy_from_slice(b"OGCL");
        out[4..6].copy_from_slice(&6u16.to_le_bytes());
        out[6..8].copy_from_slice(&8u16.to_le_bytes());
        let mut off = 8;
        for row in weights {
            for v in row {
                out[off..off + 4].copy_from_slice(&v.to_le_bytes());
                off += 4;
            }
        }
        out[off..off + 4].copy_from_slice(&0.05f32.to_le_bytes());
        off += 4;
        for v in ranges {
            out[off..off + 4].copy_from_slice(&v.to_le_bytes());
            off += 4;
        }
        let crc = crc32(&out[..off]);
        out[off..off + 4].copy_from_slice(&crc.to_le_bytes());
        out
    }

    fn legacy_v7_record() -> Vec<u8> {
        // v7 feature order: [1, wx, wy, wx^2, wy^2, wx*wy, look_x, look_y, blink, squint, brow].
        let weights = [
            [0.5f32, 0.5],
            [1.0, 0.0],
            [0.0, -1.0],
            [0.3, 0.0],
            [0.0, -0.2],
            [0.1, -0.05],
            [0.1, 0.0],
            [0.0, 0.2],
            [0.0, 0.0],
            [0.0, 0.0],
            [0.0, 0.0],
        ];
        let ranges = [
            -0.5f32, -0.5, -1.0, -1.0, 0.0, 0.0, 0.0,
            0.5, 0.5, 1.0, 1.0, 1.0, 1.0, 1.0,
        ];
        let mut out = vec![0u8; CALIB_BYTES_V7];
        out[0..4].copy_from_slice(b"OGCL");
        out[4..6].copy_from_slice(&7u16.to_le_bytes());
        out[6..8].copy_from_slice(&11u16.to_le_bytes());
        let mut off = 8;
        for row in weights {
            for v in row {
                out[off..off + 4].copy_from_slice(&v.to_le_bytes());
                off += 4;
            }
        }
        out[off..off + 4].copy_from_slice(&0.06f32.to_le_bytes());
        off += 4;
        for v in ranges {
            out[off..off + 4].copy_from_slice(&v.to_le_bytes());
            off += 4;
        }
        let crc = crc32(&out[..off]);
        out[off..off + 4].copy_from_slice(&crc.to_le_bytes());
        out
    }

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
        assert_eq!(got.format_version(), 8);
        assert_eq!(got.n_features(), 14);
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

    fn two_entry_store() -> (CalibrationStore, u64, u64) {
        let mut store = CalibrationStore::new();
        let k1 = device_key("cam-a", 1);
        let k2 = device_key("cam-b", 2);
        store.insert(k1, sample_calib(0.0));
        store.insert(k2, sample_calib(0.1));
        (store, k1, k2)
    }

    fn with_crc(mut bytes: Vec<u8>) -> Vec<u8> {
        let body = bytes.len() - 4;
        let crc = crc32(&bytes[..body]);
        bytes[body..].copy_from_slice(&crc.to_le_bytes());
        bytes
    }

    #[test]
    fn every_truncation_and_extension_is_rejected_without_panicking() {
        let (store, _, _) = two_entry_store();
        let bytes = store.to_bytes();
        for len in 0..bytes.len() {
            assert!(
                matches!(
                    CalibrationStore::from_bytes(&bytes[..len]),
                    Err(StoreError::Corrupt(_))
                ),
                "prefix of {len} bytes must be rejected"
            );
        }
        for extra in [1usize, 4, 16, 4096] {
            let mut extended = bytes.clone();
            extended.extend(vec![0xA5u8; extra]);
            assert!(matches!(
                CalibrationStore::from_bytes(&extended),
                Err(StoreError::Corrupt(_))
            ));
        }
        assert!(CalibrationStore::from_bytes(&[]).is_err());
    }

    #[test]
    fn bad_magic_version_checksum_and_count_are_rejected() {
        let (store, _, _) = two_entry_store();
        let bytes = store.to_bytes();

        let mut bad_magic = bytes.clone();
        bad_magic[0] = b'X';
        assert!(matches!(
            CalibrationStore::from_bytes(&with_crc(bad_magic)),
            Err(StoreError::Corrupt("magic"))
        ));

        for version in [0u16, 1, STORE_VERSION + 1, u16::MAX] {
            let mut bad_version = bytes.clone();
            bad_version[4..6].copy_from_slice(&version.to_le_bytes());
            assert!(
                matches!(
                    CalibrationStore::from_bytes(&with_crc(bad_version)),
                    Err(StoreError::Corrupt("version"))
                ),
                "version {version} must be rejected"
            );
        }

        // Flip a bit anywhere in the body (not the count field): the CRC must catch it.
        for pos in [10usize, 12, HEADER_LEN, HEADER_LEN + 9, bytes.len() - 6] {
            let mut flipped = bytes.clone();
            flipped[pos] ^= 0x01;
            assert!(
                matches!(
                    CalibrationStore::from_bytes(&flipped),
                    Err(StoreError::Corrupt("checksum")) | Err(StoreError::Calib(_))
                ),
                "bit flip at {pos} must be rejected"
            );
        }

        // Huge counts never allocate: the length check fails first.
        for count in [3u32, 0xFFFF, u32::MAX] {
            let mut bad_count = bytes.clone();
            bad_count[6..10].copy_from_slice(&count.to_le_bytes());
            assert!(matches!(
                CalibrationStore::from_bytes(&with_crc(bad_count)),
                Err(StoreError::Corrupt("length"))
            ));
        }
    }

    #[test]
    fn corrupt_inner_record_reports_calib_error() {
        let (store, _, _) = two_entry_store();
        let record = HEADER_LEN + 8 + META_LEN;
        let mut bytes = store.to_bytes();
        // Entry 0 starts at HEADER_LEN: key (8 B), meta (16 B), then the OGCL record.
        bytes[record] = b'Z'; // inner magic
        assert!(matches!(
            CalibrationStore::from_bytes(&with_crc(bytes.clone())),
            Err(StoreError::Calib(CalibError::BadFormat("magic")))
        ));
        // Inner format version mismatch (bytes 4..6 of the record).
        let mut version = store.to_bytes();
        version[record + 4] = 0xEE;
        assert!(matches!(
            CalibrationStore::from_bytes(&with_crc(version)),
            Err(StoreError::Calib(CalibError::BadFormat("version")))
        ));
        // Feature-count field mismatch (bytes 6..8 of the record).
        let mut features = store.to_bytes();
        features[record + 6] = 3;
        assert!(matches!(
            CalibrationStore::from_bytes(&with_crc(features)),
            Err(StoreError::Calib(CalibError::BadFormat(_)))
        ));
    }

    #[test]
    fn meta_round_trips_and_legacy_v2_files_still_load() {
        let mut store = CalibrationStore::new();
        let k = device_key("cam-meta", 9);
        store.insert(k, sample_calib(0.0));
        assert!(store.get_meta(k).is_none());
        let meta = CalibrationMeta {
            head_euler_deg: [1.5, 3.2, -2.4],
            eye_distance_mm: 512.0,
        };
        store.set_meta(k, meta);
        let loaded = CalibrationStore::from_bytes(&store.to_bytes()).unwrap();
        assert_eq!(loaded.get_meta(k), Some(&meta));
        assert!(loaded.get(k).is_some());

        // Hand-build a version-2 file: key + legacy 136-byte OGCL v6 record, no meta block.
        let v6 = legacy_v6_record();
        let legacy_calib = GazeCalibration::from_bytes(&v6).unwrap();
        let mut v2 = Vec::new();
        v2.extend_from_slice(&STORE_MAGIC);
        v2.extend_from_slice(&STORE_VERSION_LEGACY.to_le_bytes());
        v2.extend_from_slice(&1u32.to_le_bytes());
        v2.extend_from_slice(&k.to_le_bytes());
        v2.extend_from_slice(&v6);
        v2.extend_from_slice(&[0u8; 4]);
        let v2 = with_crc(v2);
        let legacy = CalibrationStore::from_bytes(&v2).unwrap();
        assert_eq!(legacy.len(), 1);
        assert_eq!(legacy.get(k).unwrap().format_version(), 6);
        assert_eq!(legacy.get(k).unwrap().weights(), legacy_calib.weights());
        assert!(legacy.get_meta(k).is_none());

        // Hand-build a version-3 file (meta + 136-byte OGCL v6 record) and upgrade it to v5.
        let mut v3 = Vec::new();
        v3.extend_from_slice(&STORE_MAGIC);
        v3.extend_from_slice(&STORE_VERSION_V3.to_le_bytes());
        v3.extend_from_slice(&1u32.to_le_bytes());
        v3.extend_from_slice(&k.to_le_bytes());
        for v in meta.head_euler_deg.iter().chain([&meta.eye_distance_mm]) {
            v3.extend_from_slice(&v.to_le_bytes());
        }
        v3.extend_from_slice(&v6);
        v3.extend_from_slice(&[0u8; 4]);
        let v3 = with_crc(v3);
        let old_v3 = CalibrationStore::from_bytes(&v3).unwrap();
        assert_eq!(old_v3.len(), 1);
        assert_eq!(old_v3.get_meta(k), Some(&meta));
        assert_eq!(old_v3.get(k).unwrap().format_version(), 6);
        let mut upgraded = old_v3.clone();
        upgraded.set_meta(k, meta);
        let upgraded_bytes = upgraded.to_bytes();
        assert_eq!(u16::from_le_bytes([upgraded_bytes[4], upgraded_bytes[5]]), STORE_VERSION);
        let reloaded = CalibrationStore::from_bytes(&upgraded_bytes).unwrap();
        assert_eq!(reloaded.get(k).unwrap().format_version(), 6);
        assert_eq!(reloaded.get(k).unwrap().weights(), legacy_calib.weights());
        assert_eq!(reloaded.get_meta(k), Some(&meta));

        // Non-finite or negative metadata is rejected.
        let mut bad = store.to_bytes();
        bad[HEADER_LEN + 8..HEADER_LEN + 12].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(matches!(
            CalibrationStore::from_bytes(&with_crc(bad)),
            Err(StoreError::Corrupt("non-finite meta"))
        ));
        let mut neg = store.to_bytes();
        let dist = HEADER_LEN + 8 + 12;
        neg[dist..dist + 4].copy_from_slice(&(-1.0f32).to_le_bytes());
        assert!(matches!(
            CalibrationStore::from_bytes(&with_crc(neg)),
            Err(StoreError::Corrupt("negative distance"))
        ));
    }

    #[test]
    fn legacy_v4_store_with_v7_records_loads_and_upgrades_to_v5() {
        let k = device_key("cam-v7", 11);
        let meta = CalibrationMeta {
            head_euler_deg: [0.5, -1.0, 0.25],
            eye_distance_mm: 480.0,
        };
        let v7 = legacy_v7_record();
        let legacy_calib = GazeCalibration::from_bytes(&v7).unwrap();
        assert_eq!(legacy_calib.format_version(), 7);
        assert_eq!(legacy_calib.n_features(), 11);

        // Hand-build a version-4 file: key + meta + 160-byte OGCL v7 record.
        let mut v4 = Vec::new();
        v4.extend_from_slice(&STORE_MAGIC);
        v4.extend_from_slice(&STORE_VERSION_V4.to_le_bytes());
        v4.extend_from_slice(&1u32.to_le_bytes());
        v4.extend_from_slice(&k.to_le_bytes());
        for v in meta.head_euler_deg.iter().chain([&meta.eye_distance_mm]) {
            v4.extend_from_slice(&v.to_le_bytes());
        }
        v4.extend_from_slice(&v7);
        v4.extend_from_slice(&[0u8; 4]);
        let v4 = with_crc(v4);
        assert_eq!(v4.len(), HEADER_LEN + ENTRY_LEN_V4 + 4);

        let old_v4 = CalibrationStore::from_bytes(&v4).unwrap();
        assert_eq!(old_v4.len(), 1);
        assert_eq!(old_v4.get_meta(k), Some(&meta));
        let got = old_v4.get(k).unwrap();
        assert_eq!(got.format_version(), 7);
        assert_eq!(got.n_features(), 11);
        assert_eq!(got.weights(), legacy_calib.weights());

        // Saving the upgraded store emits v5 (184-byte slot) while the inner v7 record keeps its
        // exact v7 header and payload (zero-padded to the wider slot).
        let upgraded_bytes = old_v4.to_bytes();
        assert_eq!(u16::from_le_bytes([upgraded_bytes[4], upgraded_bytes[5]]), STORE_VERSION);
        let reloaded = CalibrationStore::from_bytes(&upgraded_bytes).unwrap();
        assert_eq!(reloaded.len(), 1);
        assert_eq!(reloaded.get_meta(k), Some(&meta));
        let reloaded_calib = reloaded.get(k).unwrap();
        assert_eq!(reloaded_calib.format_version(), 7);
        assert_eq!(reloaded_calib.weights(), legacy_calib.weights());
        assert_eq!(reloaded_calib.to_bytes(), v7);
    }

    #[test]
    fn duplicate_keys_collapse_to_the_last_entry() {
        let mut first = CalibrationStore::new();
        first.insert(7, sample_calib(0.0));
        first.insert(8, sample_calib(0.1));
        let mut bytes = first.to_bytes();
        // Rewrite entry 1's key to 7 and fix the CRC: a hand-edited file with duplicate keys.
        let entry1 = HEADER_LEN + ENTRY_LEN;
        bytes[entry1..entry1 + 8].copy_from_slice(&7u64.to_le_bytes());
        let bytes = with_crc(bytes);
        let loaded = CalibrationStore::from_bytes(&bytes).expect("duplicate keys load");
        assert_eq!(loaded.len(), 1);
        let got = loaded.get(7).expect("key 7 present");
        let last = sample_calib(0.1);
        assert_eq!(got.weights(), last.weights());
    }

    #[test]
    fn save_is_atomic_and_leaves_no_temp_file() {
        let dir = std::env::temp_dir().join(format!("opticbus_calib_atomic_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("nested").join("calibration.bin");
        let (store, k1, _) = two_entry_store();

        // Parent directories are created and no `.bin.tmp` survives a save.
        store.save(&path).unwrap();
        assert!(path.is_file());
        assert!(!path.with_extension("bin.tmp").exists());
        let loaded = CalibrationStore::load(&path).unwrap();
        assert_eq!(loaded.len(), 2);
        assert!(loaded.get(k1).is_some());

        // Overwriting keeps the store parseable and replaces the old contents.
        let mut updated = CalibrationStore::new();
        updated.insert(k1, sample_calib(0.2));
        updated.save(&path).unwrap();
        assert!(!path.with_extension("bin.tmp").exists());
        let reloaded = CalibrationStore::load(&path).unwrap();
        assert_eq!(reloaded.len(), 1);
        assert_eq!(
            reloaded.get(k1).unwrap().weights(),
            updated.get(k1).unwrap().weights()
        );

        // A leftover temp file from a crashed save does not affect loading.
        fs::write(path.with_extension("bin.tmp"), b"partial").unwrap();
        assert_eq!(CalibrationStore::load(&path).unwrap().len(), 1);

        // Loading a directory or a zero-length file fails cleanly.
        assert!(matches!(
            CalibrationStore::load(&dir),
            Err(StoreError::Io(_)) | Err(StoreError::Corrupt(_))
        ));
        let empty = dir.join("empty.bin");
        fs::write(&empty, b"").unwrap();
        assert!(matches!(
            CalibrationStore::load(&empty),
            Err(StoreError::Corrupt("short header"))
        ));

        let _ = fs::remove_dir_all(&dir);
    }
}
