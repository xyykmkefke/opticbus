//! OpticParallax Demo: transparent 3-layer parallax cards driven by `eye_center_filtered_mm`,
//! with a live e2e-latency readout.
//!
//! Modes:
//!   optic-parallax-demo              run the transparent window
//!   optic-parallax-demo --selftest   print parallax math + jitter stats and exit

use optic_client::{LeaseGuard, OpticClient, TelemetryReader};
use optic_protocol::Modality;

use std::time::Instant;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, HGDIOBJ, InvalidateRect, SetBkMode,
    SetTextColor, TextOutW, TRANSPARENT, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, PostQuitMessage,
    RegisterClassW, SetLayeredWindowAttributes, SetTimer, TranslateMessage, CS_HREDRAW, CS_VREDRAW,
    GWLP_USERDATA, LWA_COLORKEY, MSG, SetWindowLongPtrW, WINDOW_EX_STYLE,
    WM_DESTROY, WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_TOPMOST, WS_EX_TOOLWINDOW,
    WS_POPUP, WS_VISIBLE,
};

const WIN_W: i32 = 520;
const WIN_H: i32 = 320;
const COLOR_KEY: u32 = 0x00FF_00FF; // magenta key -> transparent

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

struct AppState {
    reader: Option<TelemetryReader>,
    /// HeadEye lease held while the demo runs, so the host keeps publishing frames.
    lease: Option<LeaseGuard<'static>>,
    model: ParallaxModel,
    offsets: [[f32; 2]; 3],
    last_e2e_us: u32,
    last_ts_us: u64,
    frames: u64,
    dropped: u64,
    ticks: u32,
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
                let eye = t.faces[0].eye_center_filtered_mm;
                if t.faces[0].valid != 0 {
                    self.offsets = self.model.offsets(eye);
                }
            } else {
                self.dropped += 1;
            }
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
            let (offsets, e2e, frames) = if ptr.is_null() {
                ([[0.0f32; 2]; 3], 0u32, 0u64)
            } else {
                ((*ptr).offsets, (*ptr).last_e2e_us, (*ptr).frames)
            };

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

            let _ = SetBkMode(hdc, TRANSPARENT);
            let _ = SetTextColor(hdc, COLORREF(0x00FF_FFFF));
            let text = format!(
                "OpticParallax  e2e {} us  frames {}  layer0 ({:.1},{:.1}) px",
                e2e, frames, offsets[0][0], offsets[0][1]
            );
            let wide: Vec<u16> = text.encode_utf16().collect();
            let mut pos = RECT {
                left: 12,
                top: WIN_H - 28,
                right: WIN_W - 12,
                bottom: WIN_H - 8,
            };
            let _ = TextOutW(hdc, pos.left, pos.top, &wide);
            let _ = &mut pos;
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

fn run_window() -> Result<(), String> {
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

    let title: Vec<u16> = "OpticParallax Demo\0".encode_utf16().collect();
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
        offsets: [[0.0; 2]; 3],
        last_e2e_us: 0,
        last_ts_us: 0,
        frames: 0,
        dropped: 0,
        ticks: 0,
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

    let reader = TelemetryReader::open().ok();
    println!(
        "parallax selftest ok: offsets right={:?} up={:?} jitter={:.4}px reader={}",
        right[2],
        up[2],
        jitter,
        if reader.is_some() { "connected" } else { "no host" }
    );
    let _ = Instant::now();
}

fn main() {
    if std::env::args().any(|a| a == "--selftest") {
        run_selftest();
        return;
    }
    if let Err(e) = run_window() {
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
}
