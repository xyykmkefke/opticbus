//! OpticGazeCalibrate: fullscreen gaze calibration helper for OpticBus.
//!
//! Drives the host's gaze-calibration session through the client SDK: for each
//! screen-normalised target it shows a dot, waits for the eyes to settle, submits several
//! confident HeadEye telemetry frames as samples, then commits the fit and draws the live
//! calibrated gaze point so the result can be checked on the spot. Live distance and
//! head-pose guidance helps the user stay in a posture that matches the calibration.
//!
//! Modes:
//!   optic-gaze-calibrate              run the 9-point fullscreen calibration window
//!   optic-gaze-calibrate --dense      run the 15-point (5x3) calibration window
//!   optic-gaze-calibrate --drift      run the 5-point session drift correction (keeps calibration)
//!   optic-gaze-calibrate --drift-clear  drop the session drift correction (headless)
//!   optic-gaze-calibrate --verify     measure the active calibration on the 9-point grid
//!   optic-gaze-calibrate --check      show the live crosshair without changing calibration
//!   optic-gaze-calibrate --selftest   run the flow state machine on a synthetic clock
//!
//! Diagnostics: `OPTIC_CALIB_LOG=<path>` writes a timestamped trace of the raw gaze, head
//! pose and every submitted sample.

use optic_client::{LeaseGuard, OpticClient, TelemetryReader};
use optic_core::vision::{
    eye_aspect_ratio, eye_openness, BS_EYE_BLINK_LEFT, BS_EYE_BLINK_RIGHT, EYE_CONTOUR_LEFT,
    EYE_CONTOUR_RIGHT,
};
use optic_protocol::{status_flags, FaceTelemetry, Modality};

use std::fs::File;
use std::io::Write;
use std::time::Instant;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, Ellipse, EndPaint, FillRect, HGDIOBJ, InvalidateRect,
    SelectObject, SetBkMode, SetTextColor, TextOutW, TRANSPARENT, HDC, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, GetSystemMetrics,
    GetWindowLongPtrW, PostQuitMessage, RegisterClassW, SetForegroundWindow, SetTimer,
    TranslateMessage, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, MSG, SM_CXSCREEN, SM_CYSCREEN,
    SetWindowLongPtrW, WINDOW_EX_STYLE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_PAINT,
    WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

/// Screen-normalised target positions (u from the left edge, v from the top edge): a 3x3 grid
/// so the 11-active-feature fit is over-determined and the residual is a real quality number.
pub const TARGETS: [[f32; 2]; 9] = [
    [0.1, 0.1],
    [0.5, 0.1],
    [0.9, 0.1],
    [0.1, 0.5],
    [0.5, 0.5],
    [0.9, 0.5],
    [0.1, 0.9],
    [0.5, 0.9],
    [0.9, 0.9],
];
/// Five-point grid (four corners and the centre) for session drift correction: it only fits a
/// per-axis stretch and offset over the active calibration, so a sparse grid is enough.
pub const DRIFT_TARGETS: [[f32; 2]; 5] = [
    [0.1, 0.1],
    [0.9, 0.1],
    [0.5, 0.5],
    [0.1, 0.9],
    [0.9, 0.9],
];
/// Fifteen-point (5x3) grid for the denser optional calibration: 90 samples stay inside the
/// host's 128 sample slots.
pub const DENSE_TARGETS: [[f32; 2]; 15] = [
    [0.1, 0.1],
    [0.3, 0.1],
    [0.5, 0.1],
    [0.7, 0.1],
    [0.9, 0.1],
    [0.1, 0.5],
    [0.3, 0.5],
    [0.5, 0.5],
    [0.7, 0.5],
    [0.9, 0.5],
    [0.1, 0.9],
    [0.3, 0.9],
    [0.5, 0.9],
    [0.7, 0.9],
    [0.9, 0.9],
];
/// Face width (landmark 234 to 454, pixels at 1280x720) that keeps the eye distance near the
/// calibration posture; outside the warn band the guidance line turns red.
pub const FACE_WIDTH_OK_PX: (f32, f32) = (240.0, 310.0);
/// Max absolute head yaw / pitch / roll (degrees) that still counts as a level, forward pose.
pub const HEAD_GUIDE_DEG: f32 = 8.0;
/// Time a dot is shown before sampling starts so the eyes can saccade and settle.
pub const SETTLE_MS: u64 = 1300;
/// Longer settle for the first target so the user can notice the window and look at it.
pub const FIRST_SETTLE_MS: u64 = 2600;
/// Give up waiting for a steady pose after this long; the target is retried.
pub const COLLECT_MS: u64 = 6000;
/// The pose must stay inside the stability window for this long before sampling starts.
pub const STABLE_MS: u128 = 450;
/// Max peak-to-peak head yaw / pitch (degrees) inside the stability window. Only the head pose
/// gates sampling: the iris landmarks jitter by ~0.05 rad frame to frame (more with glasses)
/// even when the user is perfectly still, so gating on gaze would never open.
pub const STABLE_HEAD_DEG: f32 = 1.5;
/// If the pose never settles, start sampling anyway after this long so a run cannot stall.
pub const STABLE_FALLBACK_MS: u64 = 2500;
/// Minimum gap between two submitted samples (the host keeps the last frame per slot index).
pub const SAMPLE_INTERVAL_MS: u64 = 80;
/// Samples per target; the host fits 11 active features once it has 5+ samples, so 6 per target
/// averages the per-frame noise instead of interpolating a single noisy frame per dot.
pub const SAMPLES_PER_TARGET: u32 = 6;
/// Confidence floor matching the host's `CALIB_MIN_CONFIDENCE`.
pub const MIN_CONFIDENCE: f32 = 0.5;

const COLOR_BG: u32 = 0x0016_1412;
const COLOR_TEXT: u32 = 0x00F0_F0F0;
const COLOR_DIM: u32 = 0x0088_8888;
const COLOR_TARGET: u32 = 0x0030_D8FF;
const COLOR_DONE: u32 = 0x0050_C850;
const COLOR_IDLE: u32 = 0x0060_6060;
const COLOR_RING: u32 = 0x0040_7060;
const COLOR_BAD: u32 = 0x0048_48E8;
const COLOR_GAZE: u32 = 0x00E8_C848;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Settle,
    Collect,
    Commit,
    Finished,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    Idle,
    Submit { index: u8, target_uv: [f32; 2] },
    Commit,
    Done,
}

/// Sample-and-advance state machine over an ordered list of targets, independent of Win32
/// and the host.
pub struct Flow {
    pub targets: Vec<[f32; 2]>,
    pub samples_per_target: u32,
    pub target: usize,
    pub phase: Phase,
    pub samples_done: u32,
    pub retries: u32,
    pub ok: Option<bool>,
    pub message: String,
    pub stable: bool,
    elapsed_ms: u64,
    since_submit_ms: u64,
}

impl Flow {
    /// The default 9-point grid with 6 samples per target.
    pub fn new() -> Self {
        Self::with_targets(TARGETS.to_vec(), SAMPLES_PER_TARGET)
    }

    pub fn with_targets(targets: Vec<[f32; 2]>, samples_per_target: u32) -> Self {
        assert!(!targets.is_empty(), "calibration needs at least one target");
        assert!(samples_per_target > 0, "calibration needs at least one sample per target");
        Self {
            targets,
            samples_per_target,
            target: 0,
            phase: Phase::Settle,
            samples_done: 0,
            retries: 0,
            ok: None,
            message: String::new(),
            stable: false,
            elapsed_ms: 0,
            since_submit_ms: 0,
        }
    }

    /// The caller's stability gate: samples are only requested while the pose is steady.
    pub fn set_stable(&mut self, stable: bool) {
        self.stable = stable;
    }

    /// Advance the clock by `dt_ms` and report what the caller should do now.
    pub fn tick(&mut self, dt_ms: u64) -> Action {
        self.elapsed_ms += dt_ms;
        self.since_submit_ms += dt_ms;
        match self.phase {
            Phase::Settle => {
                let settle = if self.target == 0 { FIRST_SETTLE_MS } else { SETTLE_MS };
                if self.elapsed_ms >= settle {
                    self.phase = Phase::Collect;
                    self.elapsed_ms = 0;
                    self.samples_done = 0;
                    self.since_submit_ms = SAMPLE_INTERVAL_MS;
                }
                Action::Idle
            }
            Phase::Collect => {
                if self.samples_done >= self.samples_per_target || self.elapsed_ms >= COLLECT_MS {
                    self.finish_target();
                    return Action::Idle;
                }
                let ready = self.stable || self.elapsed_ms >= STABLE_FALLBACK_MS;
                if ready && self.since_submit_ms >= SAMPLE_INTERVAL_MS {
                    self.since_submit_ms = 0;
                    Action::Submit {
                        index: (self.target as u32 * self.samples_per_target + self.samples_done)
                            as u8,
                        target_uv: self.targets[self.target],
                    }
                } else {
                    Action::Idle
                }
            }
            Phase::Commit => Action::Commit,
            Phase::Finished => Action::Done,
        }
    }

    fn finish_target(&mut self) {
        if self.samples_done == 0 && self.retries < 1 {
            self.retries += 1;
            self.phase = Phase::Settle;
            self.elapsed_ms = 0;
            self.message = format!(
                "No confident face sample for target {} - keep your face in view and look at the dot",
                self.target + 1
            );
            return;
        }
        self.message.clear();
        if self.target + 1 < self.targets.len() {
            self.target += 1;
            self.phase = Phase::Settle;
        } else {
            self.phase = Phase::Commit;
        }
        self.elapsed_ms = 0;
    }

    /// The host accepted (`ok`) or rejected the sample the caller just submitted.
    pub fn sample_accepted(&mut self, ok: bool) {
        if ok {
            self.samples_done += 1;
        }
    }

    /// The commit attempt resolved (or the run was aborted); the window then only waits for ESC/R.
    pub fn finish(&mut self, ok: bool, message: String) {
        self.phase = Phase::Finished;
        self.ok = Some(ok);
        self.message = message;
    }

    pub fn status_line(&self) -> String {
        let n = self.targets.len();
        match self.phase {
            Phase::Settle => format!(
                "Target {}/{} - look at the bright dot and hold still",
                self.target + 1,
                n
            ),
            Phase::Collect if !self.stable => format!(
                "Target {}/{} - keep looking at the dot, waiting for a steady pose...",
                self.target + 1,
                n
            ),
            Phase::Collect => format!(
                "Target {}/{} - hold still, sampling ({}/{})",
                self.target + 1,
                n,
                self.samples_done,
                self.samples_per_target
            ),
            Phase::Commit => "Fitting and saving calibration...".to_string(),
            Phase::Finished => self.message.clone(),
        }
    }
}

impl Default for Flow {
    fn default() -> Self {
        Self::new()
    }
}

/// Index of the 3x3 screen region (0..8, row-major) a normalised `uv` falls into.
pub fn region_of(uv: [f32; 2]) -> u8 {
    let cell = |v: f32| -> u8 {
        if !v.is_finite() {
            return 0;
        }
        (v * 3.0).floor().clamp(0.0, 2.0) as u8
    };
    cell(uv[1]) * 3 + cell(uv[0])
}

/// One verify target: the mean predicted `uv` over its samples and the error vs the target.
#[derive(Debug, Clone, PartialEq)]
pub struct VerifyPoint {
    pub target: usize,
    pub want: [f32; 2],
    pub got: [f32; 2],
    pub ex: f32,
    pub ey: f32,
    pub n: usize,
    pub want_region: u8,
    pub got_region: u8,
}

impl VerifyPoint {
    pub fn region_hit(&self) -> bool {
        self.want_region == self.got_region
    }

    pub fn error(&self) -> f32 {
        (self.ex * self.ex + self.ey * self.ey).sqrt()
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct VerifySummary {
    pub points: Vec<VerifyPoint>,
    pub hits: usize,
    pub mean_err: f32,
    pub max_err: f32,
}

/// Fold `(sample_index, target_uv, predicted_uv)` verify samples into per-target means, screen
/// errors and 3x3 region hits. Sample index `t * SAMPLES_PER_TARGET + k` belongs to target `t`.
pub fn summarize_verify(samples: &[(u8, [f32; 2], [f32; 2])]) -> VerifySummary {
    let mut points = Vec::new();
    for (t, want) in TARGETS.iter().enumerate() {
        let got: Vec<[f32; 2]> = samples
            .iter()
            .filter(|(i, _, _)| *i as u32 / SAMPLES_PER_TARGET == t as u32)
            .map(|(_, _, uv)| *uv)
            .collect();
        if got.is_empty() {
            continue;
        }
        let mut mean = [0.0f32; 2];
        for uv in &got {
            mean[0] += uv[0];
            mean[1] += uv[1];
        }
        mean[0] /= got.len() as f32;
        mean[1] /= got.len() as f32;
        let want = *want;
        points.push(VerifyPoint {
            target: t,
            want,
            got: mean,
            ex: mean[0] - want[0],
            ey: mean[1] - want[1],
            n: got.len(),
            want_region: region_of(want),
            got_region: region_of(mean),
        });
    }
    let hits = points.iter().filter(|p| p.region_hit()).count();
    let mean_err = if points.is_empty() {
        0.0
    } else {
        points.iter().map(|p| p.error()).sum::<f32>() / points.len() as f32
    };
    let max_err = points.iter().map(|p| p.error()).fold(0.0f32, f32::max);
    VerifySummary {
        points,
        hits,
        mean_err,
        max_err,
    }
}

/// Confidence the host uses when fitting: `gaze_confidence` when published, else face confidence.
pub fn face_confidence(face: &FaceTelemetry) -> f32 {
    if face.gaze_confidence > 0.0 {
        face.gaze_confidence
    } else {
        face.confidence
    }
}

struct AppState {
    reader: Option<TelemetryReader>,
    lease: Option<LeaseGuard<'static>>,
    flow: Flow,
    last_tick: Instant,
    last_heartbeat: Instant,
    lease_lost: bool,
    gaze_uv: Option<[f32; 2]>,
    conf: f32,
    width: i32,
    height: i32,
    log: Option<File>,
    landmark_log: Option<File>,
    log_at: Instant,
    started: Instant,
    pose_buf: Vec<(Instant, [f32; 2])>,
    verify: bool,
    drift: bool,
    verify_samples: Vec<(u8, [f32; 2], [f32; 2])>,
    head_deg: [f32; 3],
    eye_z_mm: f32,
    face_width_px: f32,
    status_flags: u8,
}

impl AppState {
    fn log_line(&mut self, line: &str) {
        if let Some(file) = self.log.as_mut() {
            let _ = writeln!(file, "{line}");
        }
    }

    fn log_landmarks(&mut self, index: u8, target_uv: [f32; 2], landmarks: &[[f32; 3]; 478]) {
        let Some(file) = self.landmark_log.as_mut() else {
            return;
        };
        let mut line = format!("L {index} {:.2} {:.2}", target_uv[0], target_uv[1]);
        for lm in landmarks {
            line.push_str(&format!(" {:.3} {:.3} {:.3}", lm[0], lm[1], lm[2]));
        }
        let _ = writeln!(file, "{line}");
    }

    /// Feed the newest HeadEye pose into the rolling window and report whether the last
    /// `STABLE_MS` stayed inside the stability bounds.
    fn update_stability(&mut self, now: Instant) -> bool {
        let Some(t) = self.reader.as_ref().and_then(|r| r.latest()) else {
            self.pose_buf.clear();
            return false;
        };
        let face = &t.faces[0];
        if face.valid != 1 || face.gaze_confidence < MIN_CONFIDENCE {
            self.pose_buf.clear();
            return false;
        }
        let snap = [face.head_euler_deg[0], face.head_euler_deg[1]];
        match self.pose_buf.last() {
            Some(last) if last.1 == snap => {}
            _ => self.pose_buf.push((now, snap)),
        }
        self.pose_buf
            .retain(|(at, _)| now.duration_since(*at).as_millis() <= STABLE_MS + 150);
        let newest = self.pose_buf.last().map(|(at, _)| *at).unwrap_or(now);
        let filled = newest.duration_since(self.pose_buf[0].0).as_millis();
        let window: Vec<&(Instant, [f32; 2])> = self
            .pose_buf
            .iter()
            .filter(|(at, _)| newest.duration_since(*at).as_millis() <= STABLE_MS)
            .collect();
        if filled < STABLE_MS || window.len() < 4 {
            return false;
        }
        let mut lo = [f32::INFINITY; 2];
        let mut hi = [f32::NEG_INFINITY; 2];
        for (_, s) in &window {
            for k in 0..2 {
                lo[k] = lo[k].min(s[k]);
                hi[k] = hi[k].max(s[k]);
            }
        }
        (hi[0] - lo[0]) <= STABLE_HEAD_DEG && (hi[1] - lo[1]) <= STABLE_HEAD_DEG
    }

    fn step(&mut self, now: Instant) {
        let dt = now.duration_since(self.last_tick).as_millis() as u64;
        self.last_tick = now;

        if !self.lease_lost && now.duration_since(self.last_heartbeat).as_millis() >= 400 {
            self.last_heartbeat = now;
            if let Some(lease) = self.lease.as_mut() {
                match lease.heartbeat() {
                    Ok(true) => {}
                    Ok(false) | Err(_) => self.lease_lost = true,
                }
            }
        }

        if self.flow.phase == Phase::Collect && !self.lease_lost {
            let stable = self.update_stability(now);
            self.flow.set_stable(stable);
        } else {
            self.pose_buf.clear();
            self.flow.set_stable(false);
        }

        if self.lease_lost {
            if self.flow.phase != Phase::Finished {
                self.flow.finish(
                    false,
                    "HeadEye lease lost (another client took it) - press ESC".to_string(),
                );
            }
        } else {
            match self.flow.tick(dt) {
                Action::Submit { index, target_uv } => self.submit(index, target_uv),
                Action::Commit => self.commit(),
                Action::Idle | Action::Done => {}
            }
        }

        if let Some(reader) = self.reader.as_ref() {
            self.status_flags = reader.status().2;
            if let Some(t) = reader.latest() {
                let face = &t.faces[0];
                if face.valid == 1 {
                    self.gaze_uv = if face.gaze_confidence > 0.0 {
                        Some(face.gaze_screen_uv)
                    } else {
                        None
                    };
                    self.conf = face.gaze_confidence;
                    self.head_deg = face.head_euler_deg;
                    self.eye_z_mm = face.eye_center_raw_mm[2];
                    let a = t.raw_face_landmarks[234];
                    let b = t.raw_face_landmarks[454];
                    let width = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt();
                    if width.is_finite() && width > 1.0 {
                        self.face_width_px = width;
                    }
                } else {
                    self.gaze_uv = None;
                    self.conf = 0.0;
                    self.head_deg = [0.0; 3];
                    self.eye_z_mm = 0.0;
                    self.face_width_px = 0.0;
                }
            }
        }

        if self.log.is_some() && now.duration_since(self.log_at).as_millis() >= 40 {
            self.log_at = now;
            let ms = now.duration_since(self.started).as_millis();
            let line = match self.reader.as_ref().and_then(|r| r.latest()) {
                Some(t) => {
                    let f = &t.faces[0];
                    let blink = 0.5
                        * (f.blendshapes[BS_EYE_BLINK_LEFT] + f.blendshapes[BS_EYE_BLINK_RIGHT]);
                    let ear = match (
                        eye_openness(&t.raw_face_landmarks, &EYE_CONTOUR_RIGHT),
                        eye_openness(&t.raw_face_landmarks, &EYE_CONTOUR_LEFT),
                    ) {
                        (Some(a), Some(b)) => Some(a.min(b)),
                        _ => None,
                    };
                    let ear_text = match ear {
                        Some(e) => format!("{e:.3}"),
                        None => "nan".to_string(),
                    };
                    let ear2 = match (
                        eye_aspect_ratio(&t.raw_face_landmarks, &EYE_CONTOUR_RIGHT),
                        eye_aspect_ratio(&t.raw_face_landmarks, &EYE_CONTOUR_LEFT),
                    ) {
                        (Some(a), Some(b)) => Some(a.min(b)),
                        _ => None,
                    };
                    let ear2_text = match ear2 {
                        Some(e) => format!("{e:.3}"),
                        None => "nan".to_string(),
                    };
                    format!(
                        "{ms} {:?} target={} n={} valid={} conf={:.3} gconf={:.3} raw=({:+.4},{:+.4}) head=({:+.2},{:+.2},{:+.2}) uv=({:.4},{:.4}) face_px={:.0} eye_z={:.0} flags={:#04x} blink={:.3} ear={} ear2={}",
                        self.flow.phase,
                        self.flow.target,
                        self.flow.samples_done,
                        f.valid,
                        face_confidence(f),
                        f.gaze_confidence,
                        f.gaze_raw_rad[0],
                        f.gaze_raw_rad[1],
                        f.head_euler_deg[0],
                        f.head_euler_deg[1],
                        f.head_euler_deg[2],
                        f.gaze_screen_uv[0],
                        f.gaze_screen_uv[1],
                        self.face_width_px,
                        self.eye_z_mm,
                        self.status_flags,
                        blink,
                        ear_text,
                        ear2_text
                    )
                }
                None => format!(
                    "{ms} {:?} target={} n={} no-telemetry",
                    self.flow.phase, self.flow.target, self.flow.samples_done
                ),
            };
            self.log_line(&line);
        }
    }

    fn submit(&mut self, index: u8, target_uv: [f32; 2]) {
        if self.verify {
            if let Some(uv) = self.gaze_uv {
                self.verify_samples.push((index, target_uv, uv));
                self.flow.sample_accepted(true);
                if let Some(t) = self.reader.as_ref().and_then(|r| r.latest()) {
                    self.log_landmarks(index, target_uv, &t.raw_face_landmarks);
                }
            } else {
                self.flow.sample_accepted(false);
            }
            return;
        }
        let (Some(lease), Some(reader)) = (self.lease.as_ref(), self.reader.as_ref()) else {
            self.flow.sample_accepted(false);
            return;
        };
        let Some(t) = reader.latest() else {
            self.flow.sample_accepted(false);
            return;
        };
        let face = &t.faces[0];
        let conf = face.gaze_confidence;
        if face.valid != 1 || conf < MIN_CONFIDENCE {
            self.flow.sample_accepted(false);
            return;
        }
        let line = format!(
            "SAMPLE index={index} target=({:.2},{:.2}) raw=({:+.4},{:+.4}) head=({:+.2},{:+.2},{:+.2}) conf={:.3}",
            target_uv[0], target_uv[1], face.gaze_raw_rad[0], face.gaze_raw_rad[1],
            face.head_euler_deg[0], face.head_euler_deg[1], face.head_euler_deg[2], conf
        );
        match lease.submit_gaze_sample(index, target_uv, t.timestamp_us) {
            Ok(_) => {
                self.flow.sample_accepted(true);
                self.log_line(&line);
                self.log_landmarks(index, target_uv, &t.raw_face_landmarks);
            }
            Err(e) => {
                self.flow.sample_accepted(false);
                self.log_line(&format!("REJECT index={index} {e}"));
            }
        }
    }

    fn commit(&mut self) {
        if self.verify {
            let summary = summarize_verify(&self.verify_samples);
            for p in &summary.points {
                self.log_line(&format!(
                    "VERIFY target={} want=({:.2},{:.2}) got=({:.3},{:.3}) err=({:+.3},{:+.3}) region={}->{} hit={} n={}",
                    p.target,
                    p.want[0],
                    p.want[1],
                    p.got[0],
                    p.got[1],
                    p.ex,
                    p.ey,
                    p.want_region,
                    p.got_region,
                    u8::from(p.region_hit()),
                    p.n
                ));
            }
            self.log_line(&format!(
                "VERIFY summary points={} region_hits={}/{} mean_err={:.3} max_err={:.3}",
                summary.points.len(),
                summary.hits,
                TARGETS.len(),
                summary.mean_err,
                summary.max_err
            ));
            self.flow.finish(
                true,
                format!(
                    "Verify: {} points, region hits {}/{} (3x3), mean error {:.1}% of screen, max {:.1}% (ESC closes)",
                    summary.points.len(),
                    summary.hits,
                    TARGETS.len(),
                    summary.mean_err * 100.0,
                    summary.max_err * 100.0
                ),
            );
            return;
        }
        let Some(lease) = self.lease.as_ref() else {
            self.flow
                .finish(false, "No host connection - start optic-host first".to_string());
            return;
        };
        let (result, tag, ok_message) = if self.drift {
            (
                lease.commit_gaze_drift(),
                "DRIFT COMMIT",
                "Drift correction saved (kept up to 30 min across restarts) - the crosshair now follows your current posture. ESC closes.",
            )
        } else {
            (
                lease.commit_gaze_calibration(),
                "COMMIT",
                "Calibration saved - the crosshair now shows your calibrated gaze. ESC closes.",
            )
        };
        self.log_line(&format!(
            "{tag} {}",
            match &result {
                Ok(()) => "ok".to_string(),
                Err(e) => e.to_string(),
            }
        ));
        match result {
            Ok(()) => self.flow.finish(true, ok_message.to_string()),
            Err(e) => self.flow.finish(
                false,
                format!("Commit failed: {e} - press R to retry, ESC quits"),
            ),
        }
    }

    fn restart(&mut self) {
        if self.flow.phase != Phase::Finished || self.flow.ok == Some(true) || self.lease_lost {
            return;
        }
        if let Some(lease) = self.lease.as_ref() {
            if lease.start_gaze_calibration().is_ok() {
                let targets = self.flow.targets.clone();
                let samples = self.flow.samples_per_target;
                self.flow = Flow::with_targets(targets, samples);
                self.verify_samples.clear();
                self.log_line("RESTART");
            }
        }
    }
}

fn draw_dot(hdc: HDC, cx: i32, cy: i32, radius: i32, color: u32) {
    unsafe {
        let brush = CreateSolidBrush(COLORREF(color));
        let old = SelectObject(hdc, HGDIOBJ(brush.0));
        let _ = Ellipse(hdc, cx - radius, cy - radius, cx + radius, cy + radius);
        SelectObject(hdc, old);
        let _ = DeleteObject(HGDIOBJ(brush.0));
    }
}

fn draw_text(hdc: HDC, x: i32, y: i32, color: u32, text: &str) {
    unsafe {
        SetTextColor(hdc, COLORREF(color));
        let wide: Vec<u16> = text.encode_utf16().collect();
        let _ = TextOutW(hdc, x, y, &wide);
    }
}

fn paint(hdc: HDC, state: &AppState) {
    let w = state.width;
    let h = state.height;
    unsafe {
        let brush = CreateSolidBrush(COLORREF(COLOR_BG));
        let full = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        FillRect(hdc, &full, brush);
        let _ = DeleteObject(HGDIOBJ(brush.0));
        let _ = SetBkMode(hdc, TRANSPARENT);
    }

    let flow = &state.flow;
    let finished = flow.phase == Phase::Finished;
    let ok = flow.ok == Some(true);

    for (i, uv) in flow.targets.iter().enumerate() {
        let cx = (uv[0] * w as f32).round() as i32;
        let cy = (uv[1] * h as f32).round() as i32;
        let current = i == flow.target && !finished;
        let done = (finished && ok) || i < flow.target || (current && flow.phase == Phase::Collect);
        if current {
            draw_dot(hdc, cx, cy, 36, COLOR_RING);
            draw_dot(hdc, cx, cy, 18, COLOR_TARGET);
        } else if done {
            draw_dot(hdc, cx, cy, 10, COLOR_DONE);
        } else {
            draw_dot(hdc, cx, cy, 8, COLOR_IDLE);
        }
    }

    let header = if state.verify {
        "OpticGazeCalibrate verify - look at the bright dot without touching the mouse (ESC to cancel)"
    } else if state.drift {
        "OpticGazeCalibrate drift - keep your current posture and look at the bright dot (ESC to cancel)"
    } else {
        "OpticGazeCalibrate - keep your face in view and look at the bright dot (ESC to cancel)"
    };
    draw_text(hdc, 24, 20, COLOR_TEXT, header);
    let status_color = match flow.ok {
        Some(false) => COLOR_BAD,
        _ => COLOR_TEXT,
    };
    draw_text(hdc, 24, 44, status_color, &flow.status_line());
    if flow.retries > 0 && !finished {
        draw_text(
            hdc,
            24,
            68,
            COLOR_DIM,
            &format!(
                "retries: {} (face must be detected with confidence >= {MIN_CONFIDENCE})",
                flow.retries
            ),
        );
    }

    if state.gaze_uv.is_some() {
        let width = state.face_width_px;
        let (dist_color, dist_text) = if width <= 0.0 {
            (COLOR_DIM, "distance: detecting face...".to_string())
        } else if width < FACE_WIDTH_OK_PX.0 {
            (
                COLOR_BAD,
                format!(
                    "too far: face {width:.0} px - move closer (target {:.0}-{:.0} px)",
                    FACE_WIDTH_OK_PX.0, FACE_WIDTH_OK_PX.1
                ),
            )
        } else if width > FACE_WIDTH_OK_PX.1 {
            (
                COLOR_BAD,
                format!(
                    "too close: face {width:.0} px - move back (target {:.0}-{:.0} px)",
                    FACE_WIDTH_OK_PX.0, FACE_WIDTH_OK_PX.1
                ),
            )
        } else {
            (COLOR_DONE, format!("distance ok: face {width:.0} px"))
        };
        draw_text(hdc, 24, 92, dist_color, &dist_text);
        let head = state.head_deg;
        let head_ok = head.iter().all(|d| d.abs() <= HEAD_GUIDE_DEG);
        let head_text = if head_ok {
            format!(
                "head ok: yaw {:+.1} pitch {:+.1} roll {:+.1} deg",
                head[0], head[1], head[2]
            )
        } else {
            format!(
                "head moved: yaw {:+.1} pitch {:+.1} roll {:+.1} deg - face the screen, keep level",
                head[0], head[1], head[2]
            )
        };
        draw_text(hdc, 24, 112, if head_ok { COLOR_DONE } else { COLOR_BAD }, &head_text);
        if state.eye_z_mm > 0.0 {
            draw_text(
                hdc,
                24,
                132,
                COLOR_DIM,
                &format!("eye distance {:.0} mm", state.eye_z_mm),
            );
        }
        let mut note_y = 152;
        if state.status_flags & status_flags::GAZE_DRIFT_ACTIVE != 0 {
            draw_text(
                hdc,
                24,
                note_y,
                COLOR_GAZE,
                "session drift correction active",
            );
            note_y += 20;
        }
        if state.status_flags & status_flags::GAZE_POSE_OFFSET != 0 && !state.drift {
            draw_text(
                hdc,
                24,
                note_y,
                COLOR_BAD,
                "posture differs from the calibration reference - run --drift or recalibrate",
            );
        }
    }

    if let Some(uv) = state.gaze_uv {
        let gx = (uv[0].clamp(0.0, 1.0) * w as f32).round() as i32;
        let gy = (uv[1].clamp(0.0, 1.0) * h as f32).round() as i32;
        draw_dot(hdc, gx, gy, 9, COLOR_GAZE);
        draw_dot(hdc, gx, gy, 3, COLOR_BG);
        let label = format!(
            "gaze ({:.3}, {:.3})  conf {:.2}{}",
            uv[0],
            uv[1],
            state.conf,
            if ok { "  [calibrated]" } else { "" }
        );
        draw_text(hdc, 24, h - 44, COLOR_GAZE, &label);
    } else {
        draw_text(hdc, 24, h - 44, COLOR_DIM, "gaze: no valid face frame yet");
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TIMER => {
            let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut AppState;
            if !ptr.is_null() {
                let state = unsafe { &mut *ptr };
                state.step(Instant::now());
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 == 0x1B {
                unsafe { PostQuitMessage(0) };
            } else if wparam.0 == b'R' as usize || wparam.0 == b'r' as usize {
                let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut AppState;
                if !ptr.is_null() {
                    unsafe { &mut *ptr }.restart();
                }
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const AppState;
            if !ptr.is_null() {
                paint(hdc, unsafe { &*ptr });
            }
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn run_window(check_only: bool, verify: bool, drift: bool, dense: bool) -> Result<(), String> {
    let hinstance: HINSTANCE = unsafe { GetModuleHandleW(None) }
        .map_err(|e| format!("GetModuleHandleW: {e}"))?
        .into();
    let class_name: Vec<u16> = "OpticGazeCalibrate\0".encode_utf16().collect();
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinstance,
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    if unsafe { RegisterClassW(&wc) } == 0 {
        return Err("RegisterClassW failed".into());
    }

    let (width, height) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    let title: Vec<u16> = "OpticGazeCalibrate\0".encode_utf16().collect();
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_POPUP | WS_VISIBLE,
            0,
            0,
            width,
            height,
            None,
            None,
            hinstance,
            None,
        )
    }
    .map_err(|e| format!("CreateWindowExW: {e}"))?;
    unsafe {
        let _ = SetForegroundWindow(hwnd);
    }

    // Hold a HeadEye lease so the host keeps the camera running and publishes telemetry.
    let mut flow = if drift {
        Flow::with_targets(DRIFT_TARGETS.to_vec(), SAMPLES_PER_TARGET)
    } else if dense {
        Flow::with_targets(DENSE_TARGETS.to_vec(), SAMPLES_PER_TARGET)
    } else {
        Flow::new()
    };
    let mut lease = None;
    let reader = TelemetryReader::open().ok();
    match OpticClient::connect() {
        Ok(client) => {
            let client: &'static OpticClient = Box::leak(Box::new(client));
            match client.acquire(Modality::HeadEye) {
                Ok(guard) => {
                    if check_only {
                        lease = Some(guard);
                        flow.finish(
                            true,
                            "Check mode - look at a dot and see where the crosshair lands (ESC closes)"
                                .to_string(),
                        );
                    } else if verify || guard.start_gaze_calibration().is_ok() {
                        lease = Some(guard);
                    } else {
                        flow.finish(false, "Host rejected StartGazeCalibration".to_string());
                    }
                }
                Err(e) => flow.finish(false, format!("HeadEye lease denied: {e}")),
            }
        }
        Err(e) => flow.finish(
            false,
            format!("Cannot reach optic-host ({e}) - start the host first"),
        ),
    }

    let now = Instant::now();
    let log = std::env::var_os("OPTIC_CALIB_LOG").and_then(|p| File::create(p).ok());
    let landmark_log = std::env::var_os("OPTIC_CALIB_LANDMARKS").and_then(|p| File::create(p).ok());
    let mut state = Box::new(AppState {
        reader,
        lease,
        flow,
        last_tick: now,
        last_heartbeat: now,
        lease_lost: false,
        gaze_uv: None,
        conf: 0.0,
        width,
        height,
        log,
        landmark_log,
        log_at: now,
        started: now,
        pose_buf: Vec::new(),
        verify,
        drift,
        verify_samples: Vec::new(),
        head_deg: [0.0; 3],
        eye_z_mm: 0.0,
        face_width_px: 0.0,
        status_flags: 0,
    });
    state.log_line("# OpticGazeCalibrate trace (OPTIC_CALIB_LOG)");
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, &mut *state as *mut AppState as isize);
        SetTimer(hwnd, 1, 20, None);
    }

    let mut msg = MSG::default();
    loop {
        let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if ret.0 <= 0 {
            break;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    if let Some(lease) = state.lease.take() {
        lease.release();
    }
    let ok = state.flow.ok == Some(true);
    drop(state);
    if ok {
        Ok(())
    } else {
        Err("calibration did not complete".into())
    }
}

/// Headless --drift-clear: drop the session drift correction while keeping the calibration.
fn run_drift_clear() -> Result<(), String> {
    let client = OpticClient::connect().map_err(|e| format!("cannot reach optic-host: {e}"))?;
    let guard = client
        .acquire(Modality::HeadEye)
        .map_err(|e| format!("HeadEye lease denied: {e}"))?;
    let result = guard.clear_gaze_drift();
    guard.release();
    result.map_err(|e| format!("clear drift: {e}"))?;
    println!("gaze drift cleared");
    Ok(())
}

/// Run a flow over `targets` with a steady pose and return the submitted slot indices.
fn selftest_run(targets: Vec<[f32; 2]>, samples_per_target: u32) -> Vec<u8> {
    let mut flow = Flow::with_targets(targets, samples_per_target);
    flow.set_stable(true);
    let mut indices = Vec::new();
    let mut committed = false;
    for _ in 0..8000u64 {
        match flow.tick(20) {
            Action::Submit { index, target_uv } => {
                assert_eq!(target_uv, flow.targets[flow.target]);
                indices.push(index);
                flow.sample_accepted(true);
            }
            Action::Commit => {
                committed = true;
                flow.finish(true, "ok".into());
            }
            Action::Done => break,
            Action::Idle => {}
        }
    }
    assert!(committed, "flow must request a commit");
    indices
}

fn run_selftest() {
    let mut flow = Flow::new();
    flow.set_stable(true);
    let mut submits = [0u32; TARGETS.len()];
    let mut indices = Vec::new();
    let mut order = Vec::new();
    let mut commit_at = None;
    let mut done = 0;
    for tick in 0..4000u64 {
        match flow.tick(20) {
            Action::Submit { index, target_uv } => {
                assert_eq!(target_uv, TARGETS[flow.target]);
                assert_eq!(index as u32, flow.target as u32 * SAMPLES_PER_TARGET + flow.samples_done);
                submits[flow.target] += 1;
                indices.push(index);
                if order.last() != Some(&(flow.target as u8)) {
                    order.push(flow.target as u8);
                }
                flow.sample_accepted(true);
            }
            Action::Commit => {
                commit_at.get_or_insert(tick);
                flow.finish(true, "ok".into());
            }
            Action::Done => done += 1,
            Action::Idle => {}
        }
    }
    assert_eq!(
        order,
        (0..TARGETS.len() as u8).collect::<Vec<_>>(),
        "targets must be visited in order"
    );
    for (i, n) in submits.iter().enumerate() {
        assert_eq!(*n, SAMPLES_PER_TARGET, "target {i} sample count");
    }
    indices.sort_unstable();
    assert_eq!(
        indices,
        (0..(TARGETS.len() as u8 * SAMPLES_PER_TARGET as u8)).collect::<Vec<_>>(),
        "sample slots must be contiguous"
    );
    assert!(commit_at.is_some(), "commit must be requested after the last target");
    assert!(done > 0, "flow must report Done once finished");

    let mut stuck = Flow::new();
    stuck.set_stable(true);
    for _ in 0..((FIRST_SETTLE_MS + COLLECT_MS) / 20 + 5) {
        if let Action::Submit { .. } = stuck.tick(20) {
            stuck.sample_accepted(false);
        }
    }
    assert_eq!(stuck.target, 0, "a target without samples must not advance");
    assert!(stuck.retries >= 1, "a target without samples must retry");

    // Verify summary: a perfect run hits every 3x3 region.
    let perfect: Vec<(u8, [f32; 2], [f32; 2])> = (0..TARGETS.len() as u8)
        .flat_map(|t| {
            (0..SAMPLES_PER_TARGET as u8).map(move |k| {
                (t * SAMPLES_PER_TARGET as u8 + k, TARGETS[t as usize], TARGETS[t as usize])
            })
        })
        .collect();
    let summary = summarize_verify(&perfect);
    assert_eq!(summary.hits, TARGETS.len());
    assert!(summary.max_err < 1e-6, "selftest verify error {}", summary.max_err);

    // Drift grid: 5 corner/centre targets, contiguous slots 0..30.
    let drift = selftest_run(DRIFT_TARGETS.to_vec(), SAMPLES_PER_TARGET);
    assert_eq!(
        drift,
        (0..DRIFT_TARGETS.len() as u8 * SAMPLES_PER_TARGET as u8).collect::<Vec<_>>()
    );
    // Dense grid: 15 targets, contiguous slots 0..90.
    let dense = selftest_run(DENSE_TARGETS.to_vec(), SAMPLES_PER_TARGET);
    assert_eq!(
        dense,
        (0..DENSE_TARGETS.len() as u8 * SAMPLES_PER_TARGET as u8).collect::<Vec<_>>()
    );

    println!(
        "gaze-calibrate selftest ok: targets={} samples_per_target={} total_samples={} retries_on_miss={} region_hits={}/{}",
        TARGETS.len(),
        SAMPLES_PER_TARGET,
        submits.iter().sum::<u32>(),
        stuck.retries,
        summary.hits,
        TARGETS.len()
    );
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    if has("--selftest") {
        run_selftest();
        return;
    }
    if has("--drift-clear") {
        if let Err(e) = run_drift_clear() {
            eprintln!("gaze-calibrate: {e}");
            std::process::exit(1);
        }
        return;
    }
    let check_only = has("--check");
    let verify = has("--verify");
    let drift = has("--drift");
    let dense = has("--dense");
    if verify && (drift || dense) {
        eprintln!(
            "gaze-calibrate: --verify measures the 9-point grid and cannot be combined with --drift/--dense"
        );
        std::process::exit(1);
    }
    if drift && dense {
        eprintln!("gaze-calibrate: --drift and --dense are separate modes");
        std::process::exit(1);
    }
    if let Err(e) = run_window(check_only, verify, drift, dense) {
        eprintln!("gaze-calibrate: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flow_visits_five_targets_and_commits() {
        let mut flow = Flow::new();
        flow.set_stable(true);
        let mut seen = Vec::new();
        let mut total = 0;
        let mut committed = false;
        for _ in 0..4000 {
            match flow.tick(20) {
                Action::Submit { index, .. } => {
                    assert_eq!(
                        index as u32,
                        flow.target as u32 * SAMPLES_PER_TARGET + flow.samples_done
                    );
                    total += 1;
                    if seen.last() != Some(&(flow.target as u8)) {
                        seen.push(flow.target as u8);
                    }
                    flow.sample_accepted(true);
                }
                Action::Commit => {
                    committed = true;
                    flow.finish(true, "ok".into());
                }
                Action::Done => break,
                Action::Idle => {}
            }
        }
        assert_eq!(seen, (0..TARGETS.len() as u8).collect::<Vec<_>>());
        assert_eq!(total, TARGETS.len() as u32 * SAMPLES_PER_TARGET);
        assert!(committed);
        assert_eq!(flow.ok, Some(true));
        assert_eq!(flow.phase, Phase::Finished);
    }

    #[test]
    fn flow_waits_for_settle_before_sampling() {
        let mut flow = Flow::new();
        let mut t = 0;
        while t + 20 < FIRST_SETTLE_MS {
            t += 20;
            assert_eq!(flow.tick(20), Action::Idle, "no sample before settle ends");
        }
        flow.tick(20);
        assert_eq!(flow.phase, Phase::Collect);
    }

    #[test]
    fn flow_retries_target_without_confident_samples() {
        let mut flow = Flow::new();
        flow.set_stable(true);
        for _ in 0..((FIRST_SETTLE_MS + COLLECT_MS) / 20 + 5) {
            if let Action::Submit { .. } = flow.tick(20) {
                flow.sample_accepted(false);
            }
        }
        assert_eq!(flow.target, 0);
        assert_eq!(flow.retries, 1);
        assert_eq!(flow.phase, Phase::Settle);
        assert!(!flow.message.is_empty());
    }

    #[test]
    fn flow_advances_with_partial_samples_when_window_ends() {
        let mut flow = Flow::new();
        flow.set_stable(true);
        let mut accepted = 0;
        for _ in 0..200 {
            if let Action::Submit { .. } = flow.tick(20) {
                accepted += 1;
                if accepted % 2 == 0 {
                    flow.sample_accepted(true);
                } else {
                    flow.sample_accepted(false);
                }
            }
            if flow.target > 0 {
                break;
            }
        }
        assert_eq!(flow.target, 1, "partial samples still advance the target");
    }

    #[test]
    fn region_of_maps_uv_into_a_row_major_3x3_grid() {
        assert_eq!(region_of(TARGETS[0]), 0);
        assert_eq!(region_of(TARGETS[4]), 4);
        assert_eq!(region_of(TARGETS[8]), 8);
        for (t, uv) in TARGETS.iter().enumerate() {
            assert_eq!(region_of(*uv) as usize, t, "target {t}");
        }
        assert_eq!(region_of([0.0, 0.0]), 0);
        assert_eq!(region_of([1.0, 1.0]), 8);
        assert_eq!(region_of([-0.5, 2.0]), 6, "out-of-range uv clamps to the edge cell");
        assert_eq!(region_of([f32::NAN, 0.5]), 3, "non-finite u falls in column 0");
        assert_eq!(region_of([0.5, f32::INFINITY]), 1, "non-finite v falls in row 0");
        // Cell boundaries: 1/3 belongs to column 1, just below belongs to column 0.
        assert_eq!(region_of([1.0 / 3.0, 0.5]), 4);
        assert_eq!(region_of([0.333, 0.5]), 3);
    }

    #[test]
    fn summarize_verify_counts_region_hits_and_errors() {
        let mut samples = Vec::new();
        for (t, target) in TARGETS.iter().enumerate() {
            let want = *target;
            for k in 0..SAMPLES_PER_TARGET {
                // Targets 0..6 land in their own cell; 6, 7, 8 are shifted up by one row.
                let uv = if t >= 6 {
                    [want[0], want[1] - 0.4]
                } else {
                    [want[0] + 0.02, want[1] - 0.01]
                };
                samples.push((t as u8 * SAMPLES_PER_TARGET as u8 + k as u8, want, uv));
            }
        }
        let s = summarize_verify(&samples);
        assert_eq!(s.points.len(), 9);
        assert_eq!(s.hits, 6, "targets 0..6 hit their region, 6..9 miss: {:?}", s.points);
        assert!(s.points.iter().all(|p| p.n == SAMPLES_PER_TARGET as usize));
        for p in &s.points {
            assert_eq!(p.want_region as usize, p.target);
            assert_eq!(p.region_hit(), p.target < 6);
        }
        // Targets 0..6: error is hypot(0.02, 0.01) = 0.02236. Targets 6..9: vertical 0.4 error.
        assert!((s.points[0].error() - 0.02f32.hypot(0.01)).abs() < 1e-5);
        assert!((s.points[6].error() - 0.4).abs() < 1e-5);
        assert!((s.max_err - 0.4).abs() < 1e-5);
        let expect_mean = (6.0 * 0.02f32.hypot(0.01) + 3.0 * 0.4) / 9.0;
        assert!((s.mean_err - expect_mean).abs() < 1e-5, "{}", s.mean_err);

        // A perfect run hits all 9 with zero error; an empty run yields zeros.
        let perfect: Vec<(u8, [f32; 2], [f32; 2])> = (0..9u8)
            .flat_map(|t| {
                (0..SAMPLES_PER_TARGET as u8).map(move |k| {
                    (t * SAMPLES_PER_TARGET as u8 + k, TARGETS[t as usize], TARGETS[t as usize])
                })
            })
            .collect();
        let p = summarize_verify(&perfect);
        assert_eq!(p.hits, 9);
        assert!(p.mean_err < 1e-6, "perfect run mean error {}", p.mean_err);
        assert!(p.max_err < 1e-6, "perfect run max error {}", p.max_err);
        let empty = summarize_verify(&[]);
        assert_eq!((empty.points.len(), empty.hits, empty.mean_err, empty.max_err), (0, 0, 0.0, 0.0));
    }

    #[test]
    fn drift_and_dense_flows_use_their_own_grids() {
        let drift = selftest_run(DRIFT_TARGETS.to_vec(), SAMPLES_PER_TARGET);
        assert_eq!(drift.len(), 5 * SAMPLES_PER_TARGET as usize);
        assert_eq!(
            drift,
            (0..5u8 * SAMPLES_PER_TARGET as u8).collect::<Vec<_>>(),
            "drift slots must be contiguous"
        );
        let dense = selftest_run(DENSE_TARGETS.to_vec(), SAMPLES_PER_TARGET);
        assert_eq!(dense.len(), 15 * SAMPLES_PER_TARGET as usize);
        assert_eq!(
            dense,
            (0..15u8 * SAMPLES_PER_TARGET as u8).collect::<Vec<_>>(),
            "dense slots must be contiguous"
        );
        // Every drift point keeps its 3x3 cell, and the dense grid is a 5x3 row-major layout.
        for (i, uv) in DRIFT_TARGETS.iter().enumerate() {
            assert_eq!(region_of(*uv) as usize, [0usize, 2, 4, 6, 8][i], "drift cell {i}");
        }
        for (i, uv) in DENSE_TARGETS.iter().enumerate() {
            assert_eq!(i / 5, (uv[1] * 3.0).floor() as usize, "dense row of {uv:?}");
            assert_eq!(i % 5, ((uv[0] - 0.1) / 0.2).round() as usize, "dense col of {uv:?}");
        }
        // A 3-target flow honours its own samples-per-target count and target list.
        let custom = vec![[0.2, 0.2], [0.8, 0.2], [0.5, 0.8]];
        let mut flow = Flow::with_targets(custom.clone(), 2);
        flow.set_stable(true);
        let mut seen = Vec::new();
        for _ in 0..2000 {
            match flow.tick(20) {
                Action::Submit { index, target_uv } => {
                    assert_eq!(target_uv, custom[flow.target]);
                    seen.push(index);
                    flow.sample_accepted(true);
                }
                Action::Commit => flow.finish(true, "ok".into()),
                Action::Done => break,
                Action::Idle => {}
            }
        }
        assert_eq!(seen, vec![0, 1, 2, 3, 4, 5]);
        assert_eq!(flow.ok, Some(true));
    }

    #[test]
    fn face_confidence_falls_back_to_face_confidence() {
        let mut face: FaceTelemetry = unsafe { std::mem::zeroed() };
        face.confidence = 0.9;
        face.gaze_confidence = 0.0;
        assert!((face_confidence(&face) - 0.9).abs() < 1e-6);
        face.gaze_confidence = 0.6;
        assert!((face_confidence(&face) - 0.6).abs() < 1e-6);
    }
}
