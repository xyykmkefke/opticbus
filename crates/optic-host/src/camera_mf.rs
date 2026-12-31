//! Media Foundation capture: device enumeration, format negotiation, exposure cap, frame reads.

use core::ffi::c_void;
use core::ptr;
use optic_protocol::Modality;
use windows::core::{GUID, Interface};
use windows::Win32::Media::DirectShow::{
    CameraControl_Exposure, CameraControl_Flags_Auto, CameraControl_Flags_Manual, IAMCameraControl,
};
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFAttributes, IMFSample, IMFSourceReader, MFCreateAttributes,
    MFCreateMediaType, MFCreateSourceReaderFromMediaSource, MFEnumDeviceSources, MFShutdown,
    MFStartup, MFVideoFormat_MJPG, MFVideoFormat_NV12, MFVideoFormat_YUY2, MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
    MF_LOW_LATENCY, MF_MT_FRAME_RATE, MF_MT_FRAME_RATE_RANGE_MAX, MF_MT_FRAME_RATE_RANGE_MIN,
    MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MFMediaType_Video,
    MFSTARTUP_LITE, MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR, MF_SOURCE_READERF_STREAMTICK,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READER_MEDIASOURCE, MF_VERSION,
    MF_READWRITE_DISABLE_CONVERTERS,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

#[derive(Debug)]
pub enum CameraError {
    Mf(windows::core::Error),
    NoDevice,
    NegotiationFailed,
    NotInitialized,
}

impl core::fmt::Display for CameraError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            CameraError::Mf(e) => write!(f, "Media Foundation error: {e}"),
            CameraError::NoDevice => write!(f, "no video capture device found"),
            CameraError::NegotiationFailed => write!(f, "camera rejected every requested format"),
            CameraError::NotInitialized => write!(f, "Media Foundation is not initialised"),
        }
    }
}

impl std::error::Error for CameraError {}

impl From<windows::core::Error> for CameraError {
    fn from(e: windows::core::Error) -> Self {
        CameraError::Mf(e)
    }
}

/// Owns `MFStartup` / `CoInitializeEx` for the lifetime of the host.
pub struct MfGuard {
    _com: bool,
}

impl MfGuard {
    pub fn start() -> Result<Self, CameraError> {
        let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE)? };
        Ok(Self { _com: com })
    }
}

impl Drop for MfGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            if self._com {
                CoUninitialize();
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceInfo {
    pub index: usize,
    pub name: String,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FrameFormat {
    Nv12,
    Yuy2,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct CameraFormat {
    pub width: usize,
    pub height: usize,
    pub fps: u32,
    pub format: FrameFormat,
    /// Subtype the device was asked for; MJPG goes through MF's decoder into NV12.
    pub device_subtype: &'static str,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ExposureCap {
    /// Device auto exposure (default): the camera balances exposure time and gain for the scene.
    Auto,
    /// Manual exposure locked at `value_log2` (2^value seconds), capped at `max_log2`.
    Manual { value_log2: i32, max_log2: i32 },
    /// Device did not accept `IAMCameraControl`; caller falls back to 60 fps negotiation.
    Unsupported,
}

/// Trailing padding kept past the last frame byte so the AVX2 crop kernels can use 16-byte
/// window loads without reading outside the slice: NV12 needs 15 bytes of luma slack and 14 of
/// chroma slack, packed YUY2 needs 24 (its two luma windows reach 2 * (x + 4) + 16 bytes).
pub const FRAME_SLACK: usize = 32;

pub struct CapturedFrame<'a> {
    /// Frame bytes in `format` layout followed by `FRAME_SLACK` bytes of padding.
    pub data: &'a [u8],
    pub width: usize,
    pub height: usize,
    pub format: FrameFormat,
    pub timestamp_100ns: i64,
}

pub struct CameraSession {
    reader: IMFSourceReader,
    format: CameraFormat,
    exposure: ExposureCap,
    buf: Vec<u8>,
}

fn enumerate_activates() -> Result<Vec<IMFActivate>, CameraError> {
    unsafe {
        let mut attrs: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attrs, 1)?;
        let attrs = attrs.ok_or(CameraError::NoDevice)?;
        attrs.SetGUID(
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
        )?;
        let mut count = 0u32;
        let mut list: *mut Option<IMFActivate> = ptr::null_mut();
        MFEnumDeviceSources(&attrs, &mut list, &mut count)?;
        if list.is_null() || count == 0 {
            return Ok(Vec::new());
        }
        let slice = core::slice::from_raw_parts(list, count as usize);
        let mut out = Vec::with_capacity(count as usize);
        for item in slice {
            if let Some(a) = item.clone() {
                out.push(a);
            }
        }
        Ok(out)
    }
}

pub fn enumerate_devices() -> Result<Vec<DeviceInfo>, CameraError> {
    let activates = enumerate_activates()?;
    let mut devices = Vec::with_capacity(activates.len());
    for (index, activate) in activates.iter().enumerate() {
        let mut name_buf = [0u16; 256];
        let name = match unsafe {
            activate.GetString(
                &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME,
                &mut name_buf,
                None,
            )
        } {
            Ok(()) => {
                let end = name_buf.iter().position(|&c| c == 0).unwrap_or(name_buf.len());
                String::from_utf16_lossy(&name_buf[..end])
            }
            Err(_) => format!("camera {index}"),
        };
        devices.push(DeviceInfo { index, name });
    }
    Ok(devices)
}

/// One native media type reported by the camera (before any Media Foundation conversion).
#[derive(Clone, Debug, PartialEq)]
pub struct NativeFormat {
    pub subtype: String,
    pub width: usize,
    pub height: usize,
    pub fps: u32,
    pub fps_min: u32,
    pub fps_max: u32,
}

impl NativeFormat {
    pub fn describe(&self) -> String {
        let range = if self.fps_min > 0 && self.fps_max > 0 && self.fps_min != self.fps_max {
            format!(" (range {}..{} fps)", self.fps_min, self.fps_max)
        } else {
            String::new()
        };
        format!(
            "{:<4} {}x{} @{} fps{}",
            self.subtype, self.width, self.height, self.fps, range
        )
    }
}

fn ratio_fps(v: u64) -> u32 {
    let num = (v >> 32) as u32;
    let den = (v & 0xFFFF_FFFF) as u32;
    if num == 0 || den == 0 {
        0
    } else {
        ((num as f64 / den as f64).round() as u32).max(1)
    }
}

fn subtype_name(guid: &GUID) -> String {
    if *guid == MFVideoFormat_NV12 {
        "NV12".to_string()
    } else if *guid == MFVideoFormat_YUY2 {
        "YUY2".to_string()
    } else if *guid == MFVideoFormat_MJPG {
        "MJPG".to_string()
    } else {
        format!(
            "{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
            guid.data1, guid.data2, guid.data3, guid.data4[0], guid.data4[1],
            guid.data4[2], guid.data4[3], guid.data4[4], guid.data4[5], guid.data4[6], guid.data4[7]
        )
    }
}

/// Enumerate the camera's native media types (subtype, size, frame rate and range) without
/// starting the stream. Used by `optic-host --camera-formats` to see whether the device offers
/// a true 60 fps native mode instead of relying on Media Foundation frame-rate conversion.
pub fn enumerate_formats(device_index: usize) -> Result<Vec<NativeFormat>, CameraError> {
    let activates = enumerate_activates()?;
    let activate = activates.get(device_index).ok_or(CameraError::NoDevice)?;
    let source: windows::Win32::Media::MediaFoundation::IMFMediaSource =
        unsafe { activate.ActivateObject()? };
    let mut attrs: Option<IMFAttributes> = None;
    unsafe { MFCreateAttributes(&mut attrs, 1)? };
    let attrs = attrs.ok_or(CameraError::NoDevice)?;
    let reader = unsafe { MFCreateSourceReaderFromMediaSource(&source, &attrs)? };
    let mut out = Vec::new();
    for index in 0..256u32 {
        let mt = match unsafe {
            reader.GetNativeMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, index)
        } {
            Ok(mt) => mt,
            Err(_) => break,
        };
        let subtype = unsafe { mt.GetGUID(&MF_MT_SUBTYPE) }
            .map(|g| subtype_name(&g))
            .unwrap_or_else(|_| "unknown".to_string());
        let (mut width, mut height) = (0usize, 0usize);
        if let Ok(size) = unsafe { mt.GetUINT64(&MF_MT_FRAME_SIZE) } {
            width = (size >> 32) as usize;
            height = (size & 0xFFFF_FFFF) as usize;
        }
        let fps = unsafe { mt.GetUINT64(&MF_MT_FRAME_RATE) }
            .map(ratio_fps)
            .unwrap_or(0);
        let fps_min = unsafe { mt.GetUINT64(&MF_MT_FRAME_RATE_RANGE_MIN) }
            .map(ratio_fps)
            .unwrap_or(fps);
        let fps_max = unsafe { mt.GetUINT64(&MF_MT_FRAME_RATE_RANGE_MAX) }
            .map(ratio_fps)
            .unwrap_or(fps);
        let format = NativeFormat {
            subtype,
            width,
            height,
            fps,
            fps_min,
            fps_max,
        };
        if !out.contains(&format) {
            out.push(format);
        }
    }
    out.sort_by(|a, b| {
        b.fps
            .cmp(&a.fps)
            .then_with(|| b.width.cmp(&a.width))
            .then_with(|| b.height.cmp(&a.height))
            .then_with(|| a.subtype.cmp(&b.subtype))
    });
    Ok(out)
}

impl CameraSession {
    /// Open a capture device and negotiate an NV12 1280x720 stream.
    ///
    /// Advanced video processing is off by default. Measured on the reference UVC camera:
    /// with AVP on, Media Foundation's video processor reports 60 fps timestamps but every
    /// second frame is a byte-identical duplicate of the previous one (the sensor delivers 30
    /// unique frames per second), and the video-processor path loads D3D10Warp / d3d11 / dxgi /
    /// msvproc for ~8 MB of extra working set. With AVP off the sensor's real 30 fps stream
    /// arrives without duplicates, working set drops to ~42 MB, and e2e latency improves.
    /// If opening with it off fails, the host retries with it on.
    pub fn open(device_index: usize) -> Result<Self, CameraError> {
        match mf_avp_mode(std::env::var("OPTIC_MF_AVP").ok().as_deref()) {
            Some(avp) => Self::open_with_avp(device_index, avp),
            None => Self::open_with_avp(device_index, false)
                .or_else(|_| Self::open_with_avp(device_index, true)),
        }
    }

    fn open_with_avp(device_index: usize, avp: bool) -> Result<Self, CameraError> {
        let activates = enumerate_activates()?;
        let activate = activates.get(device_index).ok_or(CameraError::NoDevice)?;
        let source: windows::Win32::Media::MediaFoundation::IMFMediaSource =
            unsafe { activate.ActivateObject()? };

        let mut attrs: Option<IMFAttributes> = None;
        unsafe { MFCreateAttributes(&mut attrs, 2)? };
        let attrs = attrs.ok_or(CameraError::NoDevice)?;
        unsafe {
            if avp {
                attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
            }
            if mf_disable_converters(std::env::var("OPTIC_MF_DISABLE_CONVERTERS").ok().as_deref()) {
                attrs.SetUINT32(&MF_READWRITE_DISABLE_CONVERTERS, 1)?;
            }
            attrs.SetUINT32(&MF_LOW_LATENCY, 1)?;
        }
        let reader = unsafe { MFCreateSourceReaderFromMediaSource(&source, &attrs)? };

        let mut session = Self {
            reader,
            format: CameraFormat {
                width: 0,
                height: 0,
                fps: 0,
                format: FrameFormat::Nv12,
                device_subtype: "unknown",
            },
            exposure: ExposureCap::Unsupported,
            buf: Vec::new(),
        };
        session.format = session.negotiate(1280, 720, 60)?;
        session.buf.resize(session.format.width * session.format.height * 3 / 2, 0);
        // Default: device auto exposure. At the 60 fps frame time a manual -6 (1/64 s) cap leaves
        // this sensor at mean luma Y=20 in a lit room while auto exposure reaches Y=80 at the
        // same 60 fps; `OPTIC_EXPOSURE_LOG2=<n>` forces a manual cap for reproducible runs.
        session.exposure = match std::env::var("OPTIC_EXPOSURE_LOG2").ok().as_deref() {
            Some("auto") | None => session
                .set_exposure_auto()
                .map(|_| ExposureCap::Auto)
                .unwrap_or(ExposureCap::Unsupported),
            Some(value) => value
                .parse::<i32>()
                .ok()
                .and_then(|log2| session.cap_exposure(log2).ok())
                .unwrap_or(ExposureCap::Unsupported),
        };
        Ok(session)
    }

    pub fn format(&self) -> CameraFormat {
        self.format
    }

    pub fn exposure(&self) -> ExposureCap {
        self.exposure
    }

    /// Try NV12, then YUY2, then MJPG (decoded by MF to NV12) at the requested size and fps.
    fn negotiate(
        &mut self,
        width: usize,
        height: usize,
        fps: u32,
    ) -> Result<CameraFormat, CameraError> {
        let filter = std::env::var("OPTIC_MF_SUBTYPE").ok();
        let attempts: [(&str, GUID, FrameFormat); 3] = [
            ("NV12", MFVideoFormat_NV12, FrameFormat::Nv12),
            ("YUY2", MFVideoFormat_YUY2, FrameFormat::Yuy2),
            ("MJPG", MFVideoFormat_MJPG, FrameFormat::Nv12),
        ];
        for (name, subtype, output_format) in attempts {
            if !subtype_selected(filter.as_deref(), name) {
                continue;
            }
            for candidate_fps in [fps, 30] {
                let Ok(media_type) = (unsafe { MFCreateMediaType() }) else {
                    continue;
                };
                let frame_size = ((width as u64) << 32) | height as u64;
                let frame_rate = ((candidate_fps as u64) << 32) | 1u64;
                unsafe {
                    if media_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).is_err() {
                        continue;
                    }
                    if media_type.SetGUID(&MF_MT_SUBTYPE, &subtype).is_err() {
                        continue;
                    }
                    let _ = media_type.SetUINT64(&MF_MT_FRAME_SIZE, frame_size);
                    let _ = media_type.SetUINT64(
                        &windows::Win32::Media::MediaFoundation::MF_MT_FRAME_RATE,
                        frame_rate,
                    );
                }
                if unsafe {
                    self.reader.SetCurrentMediaType(
                        MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                        None,
                        &media_type,
                    )
                }
                .is_ok()
                {
                    let (actual_w, actual_h, actual_fps) =
                        self.current_format(width, height, candidate_fps);
                    return Ok(CameraFormat {
                        width: actual_w,
                        height: actual_h,
                        fps: actual_fps,
                        format: output_format,
                        device_subtype: name,
                    });
                }
            }
        }
        Err(CameraError::NegotiationFailed)
    }

    /// Read back the negotiated size and frame rate; a device that silently downgrades to 30 fps
    /// must show up as 30 here instead of echoing the requested candidate.
    fn current_format(
        &self,
        fallback_w: usize,
        fallback_h: usize,
        fallback_fps: u32,
    ) -> (usize, usize, u32) {
        let Ok(mt) = (unsafe {
            self.reader
                .GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)
        }) else {
            return (fallback_w, fallback_h, fallback_fps);
        };
        let (mut w, mut h) = (fallback_w, fallback_h);
        if let Ok(size) = unsafe { mt.GetUINT64(&MF_MT_FRAME_SIZE) } {
            let sw = (size >> 32) as usize;
            let sh = (size & 0xFFFF_FFFF) as usize;
            if sw > 0 && sh > 0 {
                w = sw;
                h = sh;
            }
        }
        let mut fps = fallback_fps;
        if let Ok(rate) = unsafe {
            mt.GetUINT64(&windows::Win32::Media::MediaFoundation::MF_MT_FRAME_RATE)
        } {
            let num = (rate >> 32) as u32;
            let den = (rate & 0xFFFF_FFFF) as u32;
            if num > 0 && den > 0 {
                fps = ((num as f64 / den as f64).round() as u32).max(1);
            }
        }
        (w, h, fps)
    }

    /// Put the device's exposure control back into automatic mode.
    pub fn set_exposure_auto(&self) -> Result<(), CameraError> {
        unsafe {
            let mut control: *mut c_void = ptr::null_mut();
            let iid = IAMCameraControl::IID;
            self.reader.GetServiceForStream(
                MF_SOURCE_READER_MEDIASOURCE.0 as u32,
                &GUID::zeroed(),
                &iid,
                &mut control,
            )?;
            if control.is_null() {
                return Ok(());
            }
            let control = IAMCameraControl::from_raw(control);
            control.Set(
                CameraControl_Exposure.0,
                0,
                CameraControl_Flags_Auto.0,
            )?;
            Ok(())
        }
    }

    /// Lock manual exposure at the largest supported value `<= max_log2` (2^value seconds).
    /// `-6` = 1/64 s = 15.625 ms.
    pub fn cap_exposure(&self, max_log2: i32) -> Result<ExposureCap, CameraError> {
        unsafe {
            let mut control: *mut c_void = ptr::null_mut();
            let iid = IAMCameraControl::IID;
            self.reader.GetServiceForStream(
                MF_SOURCE_READER_MEDIASOURCE.0 as u32,
                &GUID::zeroed(),
                &iid,
                &mut control,
            )?;
            if control.is_null() {
                return Ok(ExposureCap::Unsupported);
            }
            let control = IAMCameraControl::from_raw(control);
            let (mut min, mut max, mut step, mut default, mut caps) = (0i32, 0i32, 0i32, 0i32, 0i32);
            control.GetRange(
                CameraControl_Exposure.0,
                &mut min,
                &mut max,
                &mut step,
                &mut default,
                &mut caps,
            )?;

            let mut chosen = max.min(max_log2);
            if step > 0 {
                // Round down to the device's stepping grid.
                chosen = min + ((chosen - min) / step) * step;
            }
            if chosen < min || chosen > max {
                return Ok(ExposureCap::Unsupported);
            }
            control.Set(
                CameraControl_Exposure.0,
                chosen,
                CameraControl_Flags_Manual.0,
            )?;
            Ok(ExposureCap::Manual {
                value_log2: chosen,
                max_log2,
            })
        }
    }

    /// Read the next frame; `Ok(None)` on stream ticks / end of stream.
    pub fn read_frame(&mut self) -> Result<Option<CapturedFrame<'_>>, CameraError> {
        let mut stream_index = 0u32;
        let mut flags = 0u32;
        let mut timestamp = 0i64;
        let mut sample: Option<IMFSample> = None;
        unsafe {
            self.reader.ReadSample(
                MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                0,
                Some(&mut stream_index),
                Some(&mut flags),
                Some(&mut timestamp),
                Some(&mut sample),
            )?;
        }
        if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
            return Err(CameraError::Mf(windows::core::Error::from_win32()));
        }
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            return Ok(None);
        }
        if flags & MF_SOURCE_READERF_STREAMTICK.0 as u32 != 0 || sample.is_none() {
            return Ok(None);
        }
        let sample: IMFSample = sample.unwrap();
        let buffer = unsafe { sample.ConvertToContiguousBuffer()? };
        let mut ptr: *mut u8 = ptr::null_mut();
        let mut len = 0u32;
        unsafe { buffer.Lock(&mut ptr, None, Some(&mut len))? };
        if ptr.is_null() || len == 0 {
            let _ = unsafe { buffer.Unlock() };
            return Ok(None);
        }
        let needed = len as usize;
        let with_slack = needed + FRAME_SLACK;
        if self.buf.len() < with_slack {
            self.buf.resize(with_slack, 0);
        }
        unsafe {
            ptr::copy_nonoverlapping(ptr, self.buf.as_mut_ptr(), needed);
            let _ = buffer.Unlock();
        }
        Ok(Some(CapturedFrame {
            data: &self.buf[..with_slack],
            width: self.format.width,
            height: self.format.height,
            format: self.format.format,
            timestamp_100ns: timestamp,
        }))
    }
}

/// `OPTIC_MF_AVP`: unset = auto (off first, retry with it on if the camera refuses),
/// `1|on|true` = force advanced video processing, `0|off|false` = force it off.
fn mf_avp_mode(value: Option<&str>) -> Option<bool> {
    let v = value?.trim().to_ascii_lowercase();
    if matches!(v.as_str(), "0" | "off" | "false" | "disable" | "disabled") {
        Some(false)
    } else {
        Some(true)
    }
}

/// OPTIC_MF_DISABLE_CONVERTERS=1|on|true asks Media Foundation to skip converter insertion
/// (only valid when the output type already equals the camera's native type).
fn mf_disable_converters(value: Option<&str>) -> bool {
    matches!(
        value.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("1" | "on" | "true" | "enable" | "enabled")
    )
}

/// OPTIC_MF_SUBTYPE: empty or unset = try NV12, YUY2, then MJPG; otherwise only the named
/// device subtype is attempted (diagnostics / forcing a native 60 fps format).
fn subtype_selected(filter: Option<&str>, name: &str) -> bool {
    match filter.map(|v| v.trim()) {
        None | Some("") => true,
        Some(want) => want.eq_ignore_ascii_case(name),
    }
}

/// Small helper used by the host scheduler to decide whether capture should be running.
pub fn modality_needs_camera(modality: Modality) -> bool {
    modality != Modality::Idle
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mf_avp_env_parsing() {
        assert_eq!(mf_avp_mode(None), None);
        assert_eq!(mf_avp_mode(Some("0")), Some(false));
        assert_eq!(mf_avp_mode(Some(" off ")), Some(false));
        assert_eq!(mf_avp_mode(Some("false")), Some(false));
        assert_eq!(mf_avp_mode(Some("1")), Some(true));
        assert_eq!(mf_avp_mode(Some("on")), Some(true));
        assert_eq!(mf_avp_mode(Some("")), Some(true));
    }

    #[test]
    fn mf_subtype_env_filtering() {
        assert!(subtype_selected(None, "NV12"));
        assert!(subtype_selected(Some(""), "NV12"));
        assert!(subtype_selected(Some(" mjpg "), "MJPG"));
        assert!(!subtype_selected(Some("MJPG"), "NV12"));
        assert!(!subtype_selected(Some("yuy2"), "NV12"));
    }

    #[test]
    fn mf_disable_converters_env_parsing() {
        assert!(!mf_disable_converters(None));
        assert!(!mf_disable_converters(Some("0")));
        assert!(mf_disable_converters(Some("1")));
        assert!(mf_disable_converters(Some(" on ")));
        assert!(mf_disable_converters(Some("true")));
    }

    #[test]
    fn modality_camera_requirement() {
        assert!(!modality_needs_camera(Modality::Idle));
        assert!(modality_needs_camera(Modality::Guard));
        assert!(modality_needs_camera(Modality::HeadEye));
        assert!(modality_needs_camera(Modality::Hand));
    }

    #[test]
    fn enumeration_does_not_panic() {
        let guard = match MfGuard::start() {
            Ok(g) => g,
            Err(_) => return,
        };
        match enumerate_devices() {
            Ok(devices) => {
                for d in &devices {
                    assert!(d.index < 64);
                }
            }
            Err(CameraError::NoDevice) => {}
            Err(other) => panic!("enumeration failed: {other}"),
        }
        drop(guard);
    }
}
