//! Registers S0ix suspend/resume and lid-switch notifications on a hidden message window and
//! feeds them into the shared [`PowerPolicy`].

use crate::power::{classify_power_broadcast, PowerPolicy};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{
    RegisterPowerSettingNotification, RegisterSuspendResumeNotification,
};
use windows::Win32::System::SystemServices::GUID_LIDSWITCH_STATE_CHANGE;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, PostMessageW,
    PostQuitMessage, RegisterClassW, TranslateMessage, DEVICE_NOTIFY_WINDOW_HANDLE, MSG,
    WINDOW_EX_STYLE, WM_CLOSE, WM_DESTROY, WM_POWERBROADCAST, WNDCLASSW, WS_OVERLAPPED,
};

static POLICY: OnceLock<Arc<Mutex<PowerPolicy>>> = OnceLock::new();

unsafe extern "system" fn power_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_POWERBROADCAST => {
            if let Some(event) = classify_power_broadcast(wparam.0, lparam.0) {
                if let Some(policy) = POLICY.get() {
                    if let Ok(mut guard) = policy.lock() {
                        let _ = guard.on_event(event);
                    }
                }
            }
            LRESULT(1)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn create_hidden_window() -> Result<HWND, String> {
    let hinstance: HINSTANCE = unsafe { GetModuleHandleW(None) }
        .map_err(|e| format!("GetModuleHandleW: {e}"))?
        .into();
    let class_name: Vec<u16> = "OpticBusPowerWindow\0".encode_utf16().collect();
    let wc = WNDCLASSW {
        lpfnWndProc: Some(power_wnd_proc),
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

    unsafe {
        RegisterSuspendResumeNotification(hwnd, DEVICE_NOTIFY_WINDOW_HANDLE)
            .map_err(|e| format!("RegisterSuspendResumeNotification: {e}"))?;
        RegisterPowerSettingNotification(
            hwnd,
            &GUID_LIDSWITCH_STATE_CHANGE,
            DEVICE_NOTIFY_WINDOW_HANDLE,
        )
        .map_err(|e| format!("RegisterPowerSettingNotification: {e}"))?;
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

/// Runs the power-notification window on its own thread.
pub struct PowerNotifier {
    hwnd: Arc<AtomicIsize>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl PowerNotifier {
    pub fn start(policy: Arc<Mutex<PowerPolicy>>) -> Result<Self, String> {
        let _ = POLICY.set(policy);
        let hwnd_slot = Arc::new(AtomicIsize::new(0));
        let slot = Arc::clone(&hwnd_slot);
        let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let thread = std::thread::spawn(move || match create_hidden_window() {
            Ok(hwnd) => {
                slot.store(hwnd.0 as isize, Ordering::SeqCst);
                let _ = tx.send(Ok(()));
                message_loop();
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
            Err(_) => Err("power notifier thread did not start".into()),
        }
    }

    pub fn stop(mut self) {
        let raw = self.hwnd.load(Ordering::SeqCst);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(HWND(raw as *mut core::ffi::c_void), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for PowerNotifier {
    fn drop(&mut self) {
        let raw = self.hwnd.load(Ordering::SeqCst);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(HWND(raw as *mut core::ffi::c_void), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::power::PowerEvent;
    use windows::Win32::System::Power::POWERBROADCAST_SETTING;
    use windows::Win32::UI::WindowsAndMessaging::{
        PBT_APMRESUMEAUTOMATIC, PBT_APMSUSPEND, PBT_POWERSETTINGCHANGE,
    };

    #[test]
    fn classify_suspend_resume_and_lid_switch() {
        assert_eq!(
            unsafe { classify_power_broadcast(PBT_APMSUSPEND as usize, 0) },
            Some(PowerEvent::Suspend)
        );
        assert_eq!(
            unsafe { classify_power_broadcast(PBT_APMRESUMEAUTOMATIC as usize, 0) },
            Some(PowerEvent::Resume)
        );

        // Real message layout: GUID (16 B) | DataLength (4 B) | Data DWORD (4 B).
        for (value, expected) in [(0u32, PowerEvent::LidClosed), (1u32, PowerEvent::LidOpened)] {
            let mut buf = [0u8; 24];
            unsafe {
                core::ptr::write_unaligned(
                    buf.as_mut_ptr() as *mut windows::core::GUID,
                    GUID_LIDSWITCH_STATE_CHANGE,
                );
            }
            buf[16..20].copy_from_slice(&4u32.to_le_bytes());
            buf[20..24].copy_from_slice(&value.to_le_bytes());
            let got = unsafe {
                classify_power_broadcast(PBT_POWERSETTINGCHANGE as usize, buf.as_ptr() as isize)
            };
            assert_eq!(got, Some(expected));
        }
        assert_eq!(
            unsafe { classify_power_broadcast(PBT_POWERSETTINGCHANGE as usize, 0) },
            None
        );
    }

    #[test]
    fn notifier_starts_and_stops_cleanly() {
        let policy = Arc::new(Mutex::new(PowerPolicy::new()));
        match PowerNotifier::start(policy) {
            Ok(notifier) => notifier.stop(),
            Err(e) => panic!("power notifier failed to start: {e}"),
        }
    }
}
