//! Tray icon with a context menu on its own message-loop thread.
//!
//! `Shell_NotifyIconW` requires an interactive shell; when it is unavailable (CI runners,
//! session 0) [`TrayIcon::start`] returns an error and the host keeps running headless.

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, LoadIconW, PostMessageW, PostQuitMessage,
    RegisterClassW, SetForegroundWindow, TrackPopupMenu, TranslateMessage, IDI_APPLICATION,
    MF_STRING, MSG, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RIGHTBUTTON, WINDOW_EX_STYLE, WM_APP,
    WM_CLOSE, WM_COMMAND, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONDBLCLK, WM_RBUTTONUP, WNDCLASSW,
    WS_OVERLAPPED,
};

/// Callback message delivered to the tray window for icon mouse events.
pub const WM_TRAY: u32 = WM_APP + 1;
const TRAY_ICON_ID: u32 = 1;
const CMD_STATUS: usize = 1;
const CMD_EXIT: usize = 2;
const CMD_CALIB: usize = 3;
const CMD_DRIFT: usize = 4;
const CMD_DRIFT_CLEAR: usize = 5;
const TIP_LEN: usize = 128;

static STOP_FLAG: OnceLock<Arc<AtomicBool>> = OnceLock::new();
static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);

/// Copy `text` into a NUL-terminated UTF-16 tooltip buffer, truncating on a char boundary.
pub fn tooltip_bytes(text: &str) -> [u16; TIP_LEN] {
    let mut out = [0u16; TIP_LEN];
    let mut n = 0usize;
    for ch in text.chars() {
        let mut buf = [0u16; 2];
        let enc = ch.encode_utf16(&mut buf);
        if n + enc.len() >= TIP_LEN {
            break;
        }
        out[n..n + enc.len()].copy_from_slice(enc);
        n += enc.len();
    }
    out
}

fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: core::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        ..Default::default()
    }
}

/// The calibrator sibling of the running host executable.
pub fn calibrate_exe_path() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(exe.parent()?.join("optic-gaze-calibrate.exe"))
}

/// Spawn the fullscreen calibrator with the given mode flags (e.g. `--drift`).
pub fn launch_calibrate(args: &[&str]) -> Result<(), String> {
    let exe = calibrate_exe_path().ok_or_else(|| "cannot locate the host executable".to_string())?;
    std::process::Command::new(&exe)
        .args(args)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("cannot start {}: {e}", exe.display()))
}

/// Calibrator arguments for a tray menu command id.
fn calibrate_args_for(cmd: usize) -> Option<&'static [&'static str]> {
    match cmd {
        CMD_CALIB => Some(&[]),
        CMD_DRIFT => Some(&["--drift"]),
        CMD_DRIFT_CLEAR => Some(&["--drift-clear"]),
        _ => None,
    }
}

unsafe fn show_context_menu(hwnd: HWND) {
    let Ok(menu) = CreatePopupMenu() else {
        return;
    };
    let calib: Vec<u16> = "重新标定（9 点）\0".encode_utf16().collect();
    let drift: Vec<u16> = "漂移校正（5 点）\0".encode_utf16().collect();
    let drift_clear: Vec<u16> = "清除漂移校正\0".encode_utf16().collect();
    let status: Vec<u16> = "显示状态\0".encode_utf16().collect();
    let exit: Vec<u16> = "退出 OpticBus\0".encode_utf16().collect();
    let _ = AppendMenuW(menu, MF_STRING, CMD_CALIB, PCWSTR(calib.as_ptr()));
    let _ = AppendMenuW(menu, MF_STRING, CMD_DRIFT, PCWSTR(drift.as_ptr()));
    let _ = AppendMenuW(menu, MF_STRING, CMD_DRIFT_CLEAR, PCWSTR(drift_clear.as_ptr()));
    let _ = AppendMenuW(menu, windows::Win32::UI::WindowsAndMessaging::MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, CMD_STATUS, PCWSTR(status.as_ptr()));
    let _ = AppendMenuW(menu, MF_STRING, CMD_EXIT, PCWSTR(exit.as_ptr()));
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    // Required so the menu dismisses correctly when the user clicks elsewhere.
    let _ = SetForegroundWindow(hwnd);
    let _ = TrackPopupMenu(
        menu,
        TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_LEFTALIGN,
        pt.x,
        pt.y,
        0,
        hwnd,
        None,
    );
    let _ = DestroyMenu(menu);
}

fn status_balloon(hwnd: HWND) {
    let mut nid = icon_data(hwnd);
    nid.uFlags = windows::Win32::UI::Shell::NIF_INFO;
    let title: Vec<u16> = "OpticBus\0".encode_utf16().collect();
    let text: Vec<u16> = "本地视觉传感总线正在运行\0".encode_utf16().collect();
    for (i, w) in title.iter().enumerate().take(nid.szInfoTitle.len()) {
        nid.szInfoTitle[i] = *w;
    }
    for (i, w) in text.iter().enumerate().take(nid.szInfo.len()) {
        nid.szInfo[i] = *w;
    }
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TRAY => {
            match lparam.0 as u32 {
                WM_RBUTTONUP | WM_CONTEXTMENU => show_context_menu(hwnd),
                WM_LBUTTONDBLCLK => status_balloon(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            match wparam.0 & 0xFFFF {
                CMD_STATUS => status_balloon(hwnd),
                cmd if calibrate_args_for(cmd).is_some() => {
                    let args = calibrate_args_for(cmd).unwrap_or(&[]);
                    let _ = launch_calibrate(args);
                }
                CMD_EXIT => {
                    if let Some(stop) = STOP_FLAG.get() {
                        stop.store(true, Ordering::Relaxed);
                    }
                    let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            let nid = icon_data(hwnd);
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn create_tray_window(tooltip: &str) -> Result<HWND, String> {
    let hinstance: HINSTANCE = unsafe { GetModuleHandleW(None) }
        .map_err(|e| format!("GetModuleHandleW: {e}"))?
        .into();
    let class_name: Vec<u16> = "OpticBusTrayWindow\0".encode_utf16().collect();
    let wc = WNDCLASSW {
        lpfnWndProc: Some(tray_wnd_proc),
        hInstance: hinstance,
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    unsafe { RegisterClassW(&wc) };
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(class_name.as_ptr()),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            hinstance,
            None,
        )
    }
    .map_err(|e| format!("CreateWindowExW: {e}"))?;

    let mut nid = icon_data(hwnd);
    nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap_or_default();
    nid.szTip = tooltip_bytes(tooltip);
    let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid).as_bool() };
    if !ok {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return Err("Shell_NotifyIconW(NIM_ADD) failed (no interactive shell?)".into());
    }
    Ok(hwnd)
}

fn message_loop() {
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
}

/// Owns the tray icon thread; dropping it removes the icon and joins the thread.
pub struct TrayIcon {
    hwnd: Arc<AtomicIsize>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl TrayIcon {
    pub fn start(stop: Arc<AtomicBool>, tooltip: &str) -> Result<Self, String> {
        let _ = STOP_FLAG.set(stop);
        let hwnd_slot = Arc::new(AtomicIsize::new(0));
        let slot = Arc::clone(&hwnd_slot);
        let tip = tooltip.to_string();
        let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let thread = std::thread::spawn(move || match create_tray_window(&tip) {
            Ok(hwnd) => {
                slot.store(hwnd.0 as isize, Ordering::SeqCst);
                TRAY_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
                let _ = tx.send(Ok(()));
                message_loop();
                TRAY_HWND.store(0, Ordering::SeqCst);
            }
            Err(e) => {
                let _ = tx.send(Err(e));
            }
        });
        match rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Ok(())) => Ok(Self {
                hwnd: hwnd_slot,
                thread: Some(thread),
            }),
            Ok(Err(e)) => Err(e),
            Err(_) => Err("tray icon thread did not start".into()),
        }
    }

    /// Replace the hover tooltip (e.g. to reflect the active modality).
    pub fn set_tooltip(&self, text: &str) {
        let raw = self.hwnd.load(Ordering::SeqCst);
        if raw == 0 {
            return;
        }
        let mut nid = icon_data(HWND(raw as *mut core::ffi::c_void));
        nid.uFlags = NIF_TIP;
        nid.szTip = tooltip_bytes(text);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn stop(mut self) {
        self.close();
    }

    fn close(&mut self) {
        let raw = self.hwnd.load(Ordering::SeqCst);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(
                    HWND(raw as *mut core::ffi::c_void),
                    WM_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tooltip_truncates_on_char_boundary_and_nuls() {
        let b = tooltip_bytes("OpticBus — HeadEye");
        let end = b.iter().position(|&w| w == 0).unwrap();
        assert_eq!(String::from_utf16(&b[..end]).unwrap(), "OpticBus — HeadEye");
        let long = "x".repeat(500);
        let b = tooltip_bytes(&long);
        assert_eq!(b[TIP_LEN - 1], 0);
        assert_eq!(b.iter().filter(|&&w| w != 0).count(), TIP_LEN - 1);
        // Multi-byte chars never split a surrogate pair.
        let b = tooltip_bytes(&"中".repeat(200));
        assert_eq!(b[TIP_LEN - 1], 0);
        let end = b.iter().position(|&w| w == 0).unwrap();
        assert!(String::from_utf16(&b[..end]).is_ok());
    }

    #[test]
    fn tray_calibrate_commands_map_to_mode_flags() {
        assert_eq!(calibrate_args_for(CMD_CALIB), Some(&[][..]));
        assert_eq!(calibrate_args_for(CMD_DRIFT), Some(&["--drift"][..]));
        assert_eq!(calibrate_args_for(CMD_DRIFT_CLEAR), Some(&["--drift-clear"][..]));
        assert_eq!(calibrate_args_for(CMD_STATUS), None);
        assert_eq!(calibrate_args_for(CMD_EXIT), None);
        let exe = calibrate_exe_path().expect("host exe path");
        assert_eq!(exe.file_name().and_then(|n| n.to_str()), Some("optic-gaze-calibrate.exe"));
    }

    #[test]
    fn tray_starts_and_stops_cleanly_when_shell_is_available() {
        let stop = Arc::new(AtomicBool::new(false));
        match TrayIcon::start(Arc::clone(&stop), "OpticBus test") {
            Ok(tray) => {
                tray.set_tooltip("OpticBus — Hand");
                tray.stop();
            }
            // Headless CI / session 0 has no shell; the host runs without a tray icon.
            Err(e) => assert!(e.contains("Shell_NotifyIconW"), "unexpected error: {e}"),
        }
        assert!(!stop.load(Ordering::Relaxed));
    }
}
