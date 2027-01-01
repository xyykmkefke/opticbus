//! OpticParallax Demo: transparent 3-layer parallax cards driven by `eye_center_filtered_mm`,
//! with a live e2e-latency readout.
//!
//! Modes:
//!   optic-parallax-demo              run the transparent window
//!   optic-parallax-demo --region     run the 3x3 gaze-region grid (uses `gaze_screen_uv`)
//!   optic-parallax-demo --selftest   print parallax math + jitter + region stats and exit
//!   optic-parallax-demo --anchors    also turn global left clicks into online gaze anchors
//!                                    (requires an active calibration and HeadEye lease)

use optic_client::{ClickAnchorGate, LeaseGuard, OpticClient, TelemetryReader};
use optic_protocol::Modality;

use std::time::Instant;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, HGDIOBJ, InvalidateRect, SetBkMode,
    SetTextColor, TextOutW, TRANSPARENT, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics,
    PostQuitMessage, RegisterClassW, SetLayeredWindowAttributes, SetTimer, TranslateMessage,
    CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, LWA_COLORKEY, MSG, SetWindowLongPtrW, SM_CXSCREEN,
    SM_CYSCREEN, WINDOW_EX_STYLE, WM_DESTROY, WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_TOPMOST, WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
};

const WIN_W: i32 = 520;
const WIN_H: i32 = 320;
const COLOR_KEY: u32 = 0x00FF_00FF; // magenta key -> transparent
/// Live gaze jitter resets a 0.04 UV dwell window roughly every 100 ms (ready frames 1-6%),
/// so the demo accepts a fixation that stays inside 0.08 UV for the full 250 ms dwell.
const CLICK_DWELL_RADIUS_UV: f32 = 0.08;

/// Small top-left readiness hint for click anchors: no extra window, no animation.
fn anchor_hint(ready: bool, gaze_ok: bool, progress: f32) -> (String, u32) {
    if ready {
        ("READY  click".to_string(), 0x0000_FF66u32)
    } else if gaze_ok && progress >= 0.05 {
        (format!("HOLD {:>3.0}%", progress * 100.0), 0x0000_CCFFu32)
    } else {
        ("WAIT".to_string(), 0x0080_8080u32)
    }
}

/// Three card layers; `k` is how strongly each layer reacts to head motion.
#[derive(Copy, Clone, Debug)]
pub struct ParallaxModel {
    pub layers: [f32; 3],
    /// Pixels of card shift per millimetre of head motion.
    pub gain: f32,
}

impl Default for ParallaxModel {
    fn default() -> Self {
        Self {
            layers: [0.2, 0.5, 1.0],
            gain: 1.0,
        }
    }
}

impl ParallaxModel {
    /// Screen-space offsets in pixels for the three layers.
    /// Head moves right (`+X`) -> foreground card shifts left (`-x`), like looking past a window.
    /// Head moves up (`+Y`) -> foreground card shifts down (`+y` in screen coordinates).
    pub fn offsets(&self, eye_mm: [f32; 3]) -> [[f32; 2]; 3] {
        let mut out = [[0.0f32; 2]; 3];
        for (i, k) in self.layers.iter().enumerate() {
            out[i] = [-eye_mm[0] * k * self.gain, eye_mm[1] * k * self.gain];
        }
        out
    }
}

/// RMS of 2D offsets in pixels, used as the "static jitter" metric.
pub fn rms_offset(values: &[[f32; 2]]) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    let sum: f32 = values.iter().map(|v| v[0] * v[0] + v[1] * v[1]).sum();
    (sum / values.len() as f32).sqrt()
}

/// 3x3 screen region index (`row * 3 + col`) for a screen UV in `[0, 1]^2`.
///
/// Column 0 is the left third, row 0 the top third; values outside the screen clamp to the
/// nearest cell and non-finite input maps to the centre cell.
pub fn region_cell(uv: [f32; 2]) -> usize {
    let col = |x: f32| -> usize {
        if !x.is_finite() {
            return 1;
        }
        if x < 1.0 / 3.0 {
            0
        } else if x < 2.0 / 3.0 {
            1
        } else {
            2
        }
    };
    let row = |y: f32| -> usize {
        if !y.is_finite() {
            return 1;
        }
        if y < 1.0 / 3.0 {
            0
        } else if y < 2.0 / 3.0 {
            1
        } else {
            2
        }
    };
    row(uv[1].clamp(0.0, 1.0)) * 3 + col(uv[0].clamp(0.0, 1.0))
}

/// Gaze region tracker with dwell hysteresis: the highlighted cell only changes after the
/// mapped cell has been observed for `dwell_needed` consecutive updates, so a gaze sitting on a
/// cell border does not flicker. Missing frames reset the dwell but keep the last cell.
#[derive(Copy, Clone, Debug)]
pub struct RegionTracker {
    cell: Option<usize>,
    pending: Option<usize>,
    dwell: u32,
    dwell_needed: u32,
}

impl RegionTracker {
    pub fn new(dwell_needed: u32) -> Self {
        Self {
            cell: None,
            pending: None,
            dwell: 0,
            dwell_needed: dwell_needed.max(1),
        }
    }

    pub fn cell(&self) -> Option<usize> {
        self.cell
    }

    /// Feed one telemetry update; returns the highlighted cell.
    pub fn update(&mut self, uv: Option<[f32; 2]>) -> Option<usize> {
        let Some(uv) = uv else {
            self.pending = None;
            self.dwell = 0;
            return self.cell;
        };
        let mapped = region_cell(uv);
        if Some(mapped) == self.cell {
            self.pending = None;
            self.dwell = 0;
            return self.cell;
        }
        if self.pending == Some(mapped) {
            self.dwell += 1;
        } else {
            self.pending = Some(mapped);
            self.dwell = 1;
        }
        if self.dwell >= self.dwell_needed {
            self.cell = Some(mapped);
            self.pending = None;
            self.dwell = 0;
        }
        self.cell
    }
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum DemoMode {
    Parallax,
    Region,
}

struct AppState {
    reader: Option<TelemetryReader>,
    /// HeadEye lease held while the demo runs, so the host keeps publishing frames.
    lease: Option<LeaseGuard<'static>>,
    model: ParallaxModel,
    mode: DemoMode,
    offsets: [[f32; 2]; 3],
    region: RegionTracker,
    gaze_uv: Option<[f32; 2]>,
    gaze_ok: bool,
    last_e2e_us: u32,
    last_ts_us: u64,
    frames: u64,
    dropped: u64,
    ticks: u32,
    click_anchors: bool,
    anchor_gate: ClickAnchorGate,
    left_down: bool,
    anchors_sent: u64,
    anchors_rejected: u64,
}

impl AppState {
    fn update(&mut self) {
        self.ticks = self.ticks.wrapping_add(1);
        // The host expires leases after 2 s without a heartbeat; refresh every ~0.5 s.
        if self.ticks.is_multiple_of(30) {
            if let Some(lease) = self.lease.as_mut() {
                let _ = lease.heartbeat();
            }
        }
        let Some(reader) = self.reader.as_ref() else {
            return;
        };
        if let Some(t) = reader.latest() {
            if t.timestamp_us != self.last_ts_us {
                self.last_ts_us = t.timestamp_us;
                self.last_e2e_us = t.e2e_latency_us;
                self.frames += 1;
                let face = t.faces[0];
                let valid = face.valid != 0 && face.gaze_screen_uv.iter().all(|v| v.is_finite());
                let gaze_ok = valid && face.gaze_confidence >= 0.5;
                let gaze_uv = if gaze_ok { Some(face.gaze_screen_uv) } else { None };
                self.gaze_ok = gaze_ok;
                self.anchor_gate.observe(gaze_uv, t.timestamp_us);
                if self.mode == DemoMode::Region {
                    self.gaze_uv = gaze_uv;
                    self.region.update(gaze_uv);
                } else if face.valid != 0 {
                    self.offsets = self.model.offsets(face.eye_center_filtered_mm);
                }
            } else {
                self.dropped += 1;
            }
        }
        if self.click_anchors {
            self.poll_click_anchor();
        }
    }

    /// Poll the global left button; a click that follows a stable fixation and lands near the
    /// gaze point becomes an online anchor (click UV -> paired telemetry frame timestamp).
    fn poll_click_anchor(&mut self) {
        let down = unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16 & 0x8000 != 0;
        let clicked = down && !self.left_down;
        self.left_down = down;
        if !clicked || self.last_ts_us == 0 {
            return;
        }
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_err() {
            self.anchors_rejected += 1;
            return;
        }
        let primary = match optic_host::display::primary_monitor_rect() {
            Some(rect) if rect[2] > rect[0] && rect[3] > rect[1] => rect,
            _ => {
                let w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
                let h = unsafe { GetSystemMetrics(SM_CYSCREEN) };
                [0, 0, w, h]
            }
        };
        // Clicks on a secondary monitor are rejected: calibration and gaze UV are primary-only.
        let Some(click_uv) = optic_host::display::primary_uv_from_point([pt.x, pt.y], primary) else {
            self.anchors_rejected += 1;
            return;
        };
        let Some((target, frame_ts)) = self.anchor_gate.accept_click(click_uv, self.last_ts_us) else {
            self.anchors_rejected += 1;
            return;
        };
        let Some(lease) = self.lease.as_ref() else {
            self.anchors_rejected += 1;
            return;
        };
        match lease.submit_gaze_anchor(target, frame_ts) {
            Ok(_) => self.anchors_sent += 1,
            Err(_) => self.anchors_rejected += 1,
        }
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            let ptr = windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(
                hwnd,
                GWLP_USERDATA,
            ) as *mut AppState;
            if !ptr.is_null() {
                (*ptr).update();
            }
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let bg = CreateSolidBrush(COLORREF(COLOR_KEY));
            let full = RECT {
                left: 0,
                top: 0,
                right: WIN_W,
                bottom: WIN_H,
            };
            FillRect(hdc, &full, bg);
            let _ = DeleteObject(HGDIOBJ(bg.0));

            let ptr = windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(
                hwnd,
                GWLP_USERDATA,
            ) as *const AppState;
            let (mode, offsets, e2e, frames, region_cell, gaze_uv, anchors, anchor_ready) = if ptr.is_null() {
                (DemoMode::Parallax, [[0.0f32; 2]; 3], 0u32, 0u64, None, None, 0u64, None)
            } else {
                let ready = (*ptr).click_anchors
                    && (*ptr).anchor_gate.ready((*ptr).last_ts_us).is_some();
                let progress = (*ptr).anchor_gate.dwell_progress((*ptr).last_ts_us);
                (
                    (*ptr).mode,
                    (*ptr).offsets,
                    (*ptr).last_e2e_us,
                    (*ptr).frames,
                    (*ptr).region.cell(),
                    (*ptr).gaze_uv,
                    (*ptr).anchors_sent,
                    (*ptr).click_anchors.then_some((ready, (*ptr).gaze_ok, progress)),
                )
            };

            let text = if mode == DemoMode::Region {
                // 3x3 grid: the highlighted cell follows the calibrated screen UV.
                let (gx, gy, gw, gh) = (12i32, 10i32, WIN_W - 24, WIN_H - 48);
                let cw = gw / 3;
                let ch = gh / 3;
                for cell in 0..9usize {
                    let col = (cell % 3) as i32;
                    let row = (cell / 3) as i32;
                    let rect = RECT {
                        left: gx + col * cw + 2,
                        top: gy + row * ch + 2,
                        right: gx + (col + 1) * cw - 2,
                        bottom: gy + (row + 1) * ch - 2,
                    };
                    let color = if region_cell == Some(cell) {
                        0x0033_B5FFu32
                    } else {
                        0x0044_3322u32
                    };
                    let brush = CreateSolidBrush(COLORREF(color));
                    FillRect(hdc, &rect, brush);
                    let _ = DeleteObject(HGDIOBJ(brush.0));
                }
                match (region_cell, gaze_uv) {
                    (Some(cell), Some(uv)) => format!(
                        "OpticParallax region {} (col {}, row {})  uv ({:.3},{:.3})  e2e {} us  frames {}  anchors {}",
                        cell,
                        cell % 3,
                        cell / 3,
                        uv[0],
                        uv[1],
                        e2e,
                        frames,
                        anchors
                    ),
                    _ => format!(
                        "OpticParallax region - (no gaze yet; calibrate first)  e2e {} us  frames {}  anchors {}",
                        e2e, frames, anchors
                    ),
                }
            } else {
                let colors = [0x0033_6699u32, 0x0066_99CC, 0x00CC_6633];
                for layer in 0..3 {
                    let w = 140 - layer as i32 * 24;
                    let h = 110 - layer as i32 * 16;
                    let cx = WIN_W / 2 + offsets[layer][0].round() as i32;
                    let cy = WIN_H / 2 - 30 + offsets[layer][1].round() as i32;
                    let rect = RECT {
                        left: cx - w / 2,
                        top: cy - h / 2,
                        right: cx + w / 2,
                        bottom: cy + h / 2,
                    };
                    let brush = CreateSolidBrush(COLORREF(colors[layer]));
                    FillRect(hdc, &rect, brush);
                    let _ = DeleteObject(HGDIOBJ(brush.0));
                }
                format!(
                    "OpticParallax  e2e {} us  frames {}  anchors {}  layer0 ({:.1},{:.1}) px",
                    e2e, frames, anchors, offsets[0][0], offsets[0][1]
                )
            };

            let _ = SetBkMode(hdc, TRANSPARENT);
            if let Some((ready, gaze_ok, progress)) = anchor_ready {
                let (label, color) = anchor_hint(ready, gaze_ok, progress);
                let _ = SetTextColor(hdc, COLORREF(color));
                let hint: Vec<u16> = label.encode_utf16().collect();
                let _ = TextOutW(hdc, 12, 10, &hint);
            }
            let _ = SetTextColor(hdc, COLORREF(0x00FF_FFFF));
            let wide: Vec<u16> = text.encode_utf16().collect();
            let _ = TextOutW(hdc, 12, WIN_H - 28, &wide);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn run_window(mode: DemoMode, click_anchors: bool) -> Result<(), String> {
    let hinstance: HINSTANCE = unsafe { GetModuleHandleW(None) }
        .map_err(|e| format!("GetModuleHandleW: {e}"))?
        .into();
    let class_name: Vec<u16> = "OpticParallaxDemo\0".encode_utf16().collect();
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

    let title: Vec<u16> = if mode == DemoMode::Region {
        "OpticParallax Gaze Regions\0".encode_utf16().collect()
    } else {
        "OpticParallax Demo\0".encode_utf16().collect()
    };
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0 | WS_EX_LAYERED.0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_POPUP | WS_VISIBLE,
            80,
            80,
            WIN_W,
            WIN_H,
            None,
            None,
            hinstance,
            None,
        )
    }
    .map_err(|e| format!("CreateWindowExW: {e}"))?;

    unsafe {
        // WS_EX_LAYERED is required for SetLayeredWindowAttributes; without it the magenta
        // colour key stays opaque.
        SetLayeredWindowAttributes(hwnd, COLORREF(COLOR_KEY), 255, LWA_COLORKEY)
            .map_err(|e| format!("SetLayeredWindowAttributes: {e}"))?;
    }

    // Hold a HeadEye lease so the host keeps the camera running and publishing telemetry.
    let lease = match OpticClient::connect() {
        Ok(client) => {
            let client: &'static OpticClient = Box::leak(Box::new(client));
            client.acquire(Modality::HeadEye).ok()
        }
        Err(_) => None,
    };

    let mut state = Box::new(AppState {
        reader: TelemetryReader::open().ok(),
        lease,
        model: ParallaxModel::default(),
        mode,
        offsets: [[0.0; 2]; 3],
        region: RegionTracker::new(6),
        gaze_uv: None,
        gaze_ok: false,
        last_e2e_us: 0,
        last_ts_us: 0,
        frames: 0,
        dropped: 0,
        ticks: 0,
        click_anchors,
        anchor_gate: ClickAnchorGate::new(250, CLICK_DWELL_RADIUS_UV, 0.15),
        left_down: false,
        anchors_sent: 0,
        anchors_rejected: 0,
    });
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, &mut *state as *mut AppState as isize);
        SetTimer(hwnd, 1, 16, None);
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
    drop(state);
    Ok(())
}

fn run_selftest() {
    let model = ParallaxModel::default();
    let right = model.offsets([30.0, 0.0, 600.0]);
    assert!(right[2][0] < 0.0, "foreground must shift left when head moves right");
    assert!(right[0][0] > right[2][0], "foreground moves more than background");

    let up = model.offsets([0.0, 20.0, 600.0]);
    assert!(up[2][1] > 0.0, "foreground must shift down when head moves up");

    let still = [[0.0f32, 0.0]; 8];
    assert_eq!(rms_offset(&still), 0.0);
    let jitter = rms_offset(&[[0.05, -0.02], [-0.04, 0.03], [0.02, 0.01]]);
    assert!(jitter < 0.1, "jitter {jitter}");

    // Region mapping: corners, centre and out-of-range clamps.
    assert_eq!(region_cell([0.05, 0.05]), 0);
    assert_eq!(region_cell([0.5, 0.5]), 4);
    assert_eq!(region_cell([0.95, 0.95]), 8);
    assert_eq!(region_cell([0.95, 0.05]), 2);
    assert_eq!(region_cell([0.05, 0.95]), 6);
    assert_eq!(region_cell([-2.0, 3.0]), 6);
    assert_eq!(region_cell([f32::NAN, 0.5]), 4);

    // Hysteresis: a cell must be held for `dwell_needed` frames before it lights up, and a
    // one-frame excursion onto a border does not switch it.
    let mut tracker = RegionTracker::new(3);
    assert_eq!(tracker.update(Some([0.5, 0.5])), None);
    assert_eq!(tracker.update(Some([0.5, 0.5])), None);
    assert_eq!(tracker.update(Some([0.5, 0.5])), Some(4));
    assert_eq!(tracker.update(Some([0.9, 0.9])), Some(4));
    assert_eq!(tracker.update(Some([0.5, 0.5])), Some(4), "excursion suppressed");
    assert_eq!(tracker.update(Some([0.9, 0.9])), Some(4));
    assert_eq!(tracker.update(Some([0.9, 0.9])), Some(4));
    assert_eq!(tracker.update(Some([0.9, 0.9])), Some(8), "held long enough");
    assert_eq!(tracker.update(None), Some(8), "missing frame keeps the cell");
    assert_eq!(tracker.update(Some([0.5, 0.5])), Some(8), "dwell reset by the miss");
    assert_eq!(tracker.update(Some([0.5, 0.5])), Some(8));
    assert_eq!(tracker.update(Some([0.5, 0.5])), Some(4));

    // Click-anchor readiness: dwell progress, acceptance and stale/off-target rejection.
    let mut gate = ClickAnchorGate::new(250, CLICK_DWELL_RADIUS_UV, 0.15);
    assert_eq!(gate.dwell_progress(0), 0.0);
    gate.observe(Some([0.5, 0.5]), 1_000_000);
    assert!(gate.ready(1_100_000).is_none());
    assert!((gate.dwell_progress(1_125_000) - 0.5).abs() < 1e-5);
    assert_eq!(anchor_hint(false, true, gate.dwell_progress(1_125_000)).0, "HOLD  50%");
    gate.observe(Some([0.56, 0.5]), 1_260_000);
    assert_eq!(gate.ready(1_260_000), Some([0.5, 0.5]));
    assert_eq!(anchor_hint(true, true, gate.dwell_progress(1_260_000)).0, "READY  click");
    assert_eq!(gate.accept_click([0.56, 0.5], 1_260_000), Some(([0.56, 0.5], 1_260_000)));
    assert_eq!(gate.accept_click([0.9, 0.9], 1_260_000), None, "far click rejected");
    assert_eq!(gate.accept_click([0.56, 0.5], 1_500_000), None, "stale frame rejected");
    assert_eq!(anchor_hint(false, false, 0.0).0, "WAIT");

    let reader = TelemetryReader::open().ok();
    println!(
        "parallax selftest ok: offsets right={:?} up={:?} jitter={:.4}px region 0/4/8={} click_gate=ready reader={}",
        right[2],
        up[2],
        jitter,
        [region_cell([0.1, 0.1]), region_cell([0.5, 0.5]), region_cell([0.9, 0.9])]
            .map(|c| c.to_string())
            .join("/"),
        if reader.is_some() { "connected" } else { "no host" }
    );
    let _ = Instant::now();
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--selftest") {
        run_selftest();
        return;
    }
    let mode = if args.iter().any(|a| a == "--region") {
        DemoMode::Region
    } else {
        DemoMode::Parallax
    };
    let click_anchors = args.iter().any(|a| a == "--anchors");
    if let Err(e) = run_window(mode, click_anchors) {
        eprintln!("demo failed: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreground_parallax_opposes_head_motion() {
        let model = ParallaxModel::default();
        let o = model.offsets([25.0, 10.0, 600.0]);
        assert!(o[2][0] < o[1][0] && o[1][0] < o[0][0]);
        assert!(o[2][1] > o[1][1] && o[1][1] > o[0][1]);
    }

    #[test]
    fn zero_head_motion_is_zero_offset() {
        let model = ParallaxModel::default();
        assert_eq!(model.offsets([0.0, 0.0, 600.0]), [[0.0, 0.0]; 3]);
    }

    #[test]
    fn rms_offset_measures_static_jitter() {
        assert_eq!(rms_offset(&[]), 0.0);
        let r = rms_offset(&[[0.3, 0.4], [0.3, 0.4]]);
        assert!((r - 0.5).abs() < 1e-5);
    }

    #[test]
    fn region_cell_maps_grid_and_clamps() {
        for row in 0..3 {
            for col in 0..3 {
                let uv = [(col as f32 + 0.5) / 3.0, (row as f32 + 0.5) / 3.0];
                assert_eq!(region_cell(uv), row * 3 + col);
            }
        }
        assert_eq!(region_cell([-1.0, -1.0]), 0);
        assert_eq!(region_cell([2.0, 2.0]), 8);
        assert_eq!(region_cell([f32::INFINITY, 0.5]), 5);
    }

    #[test]
    fn anchor_hint_shows_wait_hold_and_ready_without_extra_ui() {
        assert_eq!(anchor_hint(false, false, 0.0).0, "WAIT");
        assert_eq!(anchor_hint(false, true, 0.0).0, "WAIT");
        assert_eq!(anchor_hint(false, true, 0.5).0, "HOLD  50%");
        assert_eq!(anchor_hint(true, true, 1.0).0, "READY  click");
        assert_ne!(anchor_hint(false, true, 0.5).1, anchor_hint(true, true, 1.0).1);
    }

    #[test]
    fn click_anchor_gate_accepts_live_jitter_within_dwell_radius() {
        let mut gate = ClickAnchorGate::new(250, CLICK_DWELL_RADIUS_UV, 0.15);
        gate.observe(Some([0.5, 0.5]), 1_000_000);
        gate.observe(Some([0.56, 0.5]), 1_260_000);
        assert_eq!(gate.accept_click([0.56, 0.5], 1_260_000), Some(([0.56, 0.5], 1_260_000)));
        let mut tight = ClickAnchorGate::new(250, 0.04, 0.15);
        tight.observe(Some([0.5, 0.5]), 1_000_000);
        tight.observe(Some([0.56, 0.5]), 1_260_000);
        assert!(tight.accept_click([0.56, 0.5], 1_260_000).is_none());
    }

    #[test]
    fn region_tracker_needs_a_held_cell_and_survives_dropouts() {
        let mut t = RegionTracker::new(2);
        assert_eq!(t.update(Some([0.5, 0.1])), None);
        assert_eq!(t.update(Some([0.9, 0.1])), None, "pending reset by a different cell");
        assert_eq!(t.update(Some([0.9, 0.1])), Some(2));
        assert_eq!(t.update(Some([0.1, 0.1])), Some(2));
        assert_eq!(t.update(None), Some(2));
        assert_eq!(t.update(Some([0.1, 0.1])), Some(2));
        assert_eq!(t.update(Some([0.1, 0.1])), Some(0));
        assert_eq!(t.cell(), Some(0));
    }
}
