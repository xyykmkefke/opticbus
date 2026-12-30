//! Lid / S0ix power policy and camera reconnect backoff (pure state machines).

pub const BACKOFF_MS: [u64; 3] = [200, 500, 1000];

#[derive(Debug, Clone)]
pub struct ReconnectBackoff {
    attempt: usize,
}

impl Default for ReconnectBackoff {
    fn default() -> Self {
        Self::new()
    }
}

impl ReconnectBackoff {
    pub fn new() -> Self {
        Self { attempt: 0 }
    }

    /// 200 ms -> 500 ms -> 1000 ms -> 1000 ms ...
    pub fn next_delay_ms(&mut self) -> u64 {
        let idx = self.attempt.min(BACKOFF_MS.len() - 1);
        self.attempt += 1;
        BACKOFF_MS[idx]
    }

    pub fn reset(&mut self) {
        self.attempt = 0;
    }

    pub fn attempts(&self) -> usize {
        self.attempt
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PowerEvent {
    LidClosed,
    LidOpened,
    Suspend,
    Resume,
    ExternalCameraChanged(bool),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CaptureAction {
    /// Capture continues unchanged.
    KeepRunning,
    /// Release the source reader (camera LED off) and stop producing frames.
    StopAndRelease,
    /// Rebuild the capture stream immediately.
    ReopenNow,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CaptureState {
    Running,
    SuspendedLidClosed,
    SuspendedSystem,
}

#[derive(Debug, Clone)]
pub struct PowerPolicy {
    lid_closed: bool,
    has_external_camera: bool,
    state: CaptureState,
}

impl Default for PowerPolicy {
    fn default() -> Self {
        Self::new()
    }
}

impl PowerPolicy {
    pub fn new() -> Self {
        Self {
            lid_closed: false,
            has_external_camera: false,
            state: CaptureState::Running,
        }
    }

    pub fn state(&self) -> CaptureState {
        self.state
    }

    pub fn lid_closed(&self) -> bool {
        self.lid_closed
    }

    /// Whether capture should be active right now (lid open or an external camera attached).
    pub fn should_capture(&self) -> bool {
        self.state == CaptureState::Running
    }

    pub fn on_event(&mut self, event: PowerEvent) -> CaptureAction {
        match event {
            PowerEvent::LidClosed => {
                self.lid_closed = true;
                if self.has_external_camera {
                    CaptureAction::KeepRunning
                } else {
                    self.state = CaptureState::SuspendedLidClosed;
                    CaptureAction::StopAndRelease
                }
            }
            PowerEvent::LidOpened => {
                self.lid_closed = false;
                if self.state == CaptureState::SuspendedLidClosed {
                    self.state = CaptureState::Running;
                    CaptureAction::ReopenNow
                } else {
                    CaptureAction::KeepRunning
                }
            }
            PowerEvent::Suspend => {
                let was_running = self.state == CaptureState::Running;
                self.state = CaptureState::SuspendedSystem;
                if was_running {
                    CaptureAction::StopAndRelease
                } else {
                    CaptureAction::KeepRunning
                }
            }
            PowerEvent::Resume => {
                if self.state == CaptureState::SuspendedSystem {
                    if self.lid_closed && !self.has_external_camera {
                        self.state = CaptureState::SuspendedLidClosed;
                        CaptureAction::KeepRunning
                    } else {
                        self.state = CaptureState::Running;
                        CaptureAction::ReopenNow
                    }
                } else {
                    CaptureAction::KeepRunning
                }
            }
            PowerEvent::ExternalCameraChanged(present) => {
                self.has_external_camera = present;
                if self.lid_closed {
                    if present && self.state == CaptureState::SuspendedLidClosed {
                        self.state = CaptureState::Running;
                        CaptureAction::ReopenNow
                    } else if !present && self.state == CaptureState::Running {
                        self.state = CaptureState::SuspendedLidClosed;
                        CaptureAction::StopAndRelease
                    } else {
                        CaptureAction::KeepRunning
                    }
                } else {
                    CaptureAction::KeepRunning
                }
            }
        }
    }
}

/// Classify a `WM_POWERBROADCAST` message into a [`PowerEvent`].
///
/// For `PBT_POWERSETTINGCHANGE`, `lparam` points at a `POWERBROADCAST_SETTING` whose `Data`
/// holds a DWORD (0 = lid closed, 1 = lid opened).
///
/// # Safety
/// `lparam` must be the value delivered with `WM_POWERBROADCAST`.
pub unsafe fn classify_power_broadcast(wparam: usize, lparam: isize) -> Option<PowerEvent> {
    use windows::Win32::System::Power::POWERBROADCAST_SETTING;
    use windows::Win32::System::SystemServices::GUID_LIDSWITCH_STATE_CHANGE;
    use windows::Win32::UI::WindowsAndMessaging::{
        PBT_APMRESUMEAUTOMATIC, PBT_APMSUSPEND, PBT_POWERSETTINGCHANGE,
    };

    let w = wparam as u32;
    if w == PBT_APMSUSPEND {
        return Some(PowerEvent::Suspend);
    }
    if w == PBT_APMRESUMEAUTOMATIC {
        return Some(PowerEvent::Resume);
    }
    if w == PBT_POWERSETTINGCHANGE && lparam != 0 {
        let setting = *(lparam as *const POWERBROADCAST_SETTING);
        if setting.PowerSetting == GUID_LIDSWITCH_STATE_CHANGE {
            let offset = core::mem::offset_of!(POWERBROADCAST_SETTING, Data);
            let mut dword = [0u8; 4];
            core::ptr::copy_nonoverlapping(
                (lparam as *const u8).add(offset),
                dword.as_mut_ptr(),
                4,
            );
            let value = u32::from_le_bytes(dword);
            return Some(if value == 0 {
                PowerEvent::LidClosed
            } else {
                PowerEvent::LidOpened
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_follows_200_500_1000_and_caps() {
        let mut b = ReconnectBackoff::new();
        assert_eq!(b.next_delay_ms(), 200);
        assert_eq!(b.next_delay_ms(), 500);
        assert_eq!(b.next_delay_ms(), 1000);
        assert_eq!(b.next_delay_ms(), 1000);
        b.reset();
        assert_eq!(b.next_delay_ms(), 200);
    }

    #[test]
    fn lid_close_stops_capture_and_open_reopens() {
        let mut p = PowerPolicy::new();
        assert!(p.should_capture());
        assert_eq!(p.on_event(PowerEvent::LidClosed), CaptureAction::StopAndRelease);
        assert!(!p.should_capture());
        assert_eq!(p.state(), CaptureState::SuspendedLidClosed);
        assert_eq!(p.on_event(PowerEvent::LidOpened), CaptureAction::ReopenNow);
        assert!(p.should_capture());
    }

    #[test]
    fn external_camera_keeps_capture_alive_while_lid_closed() {
        let mut p = PowerPolicy::new();
        p.on_event(PowerEvent::ExternalCameraChanged(true));
        assert_eq!(p.on_event(PowerEvent::LidClosed), CaptureAction::KeepRunning);
        assert!(p.should_capture());
        assert_eq!(
            p.on_event(PowerEvent::ExternalCameraChanged(false)),
            CaptureAction::StopAndRelease
        );
        assert_eq!(p.on_event(PowerEvent::LidOpened), CaptureAction::ReopenNow);
    }

    #[test]
    fn external_camera_attached_while_lid_closed_reopens() {
        let mut p = PowerPolicy::new();
        p.on_event(PowerEvent::LidClosed);
        assert_eq!(
            p.on_event(PowerEvent::ExternalCameraChanged(true)),
            CaptureAction::ReopenNow
        );
        assert!(p.should_capture());
    }

    #[test]
    fn suspend_then_resume_reopens_only_when_lid_is_open() {
        let mut p = PowerPolicy::new();
        assert_eq!(p.on_event(PowerEvent::Suspend), CaptureAction::StopAndRelease);
        assert_eq!(p.on_event(PowerEvent::Resume), CaptureAction::ReopenNow);

        let mut p = PowerPolicy::new();
        p.on_event(PowerEvent::LidClosed);
        p.on_event(PowerEvent::Suspend);
        assert_eq!(p.on_event(PowerEvent::Resume), CaptureAction::KeepRunning);
        assert!(!p.should_capture());
        assert_eq!(p.state(), CaptureState::SuspendedLidClosed);
    }

    #[test]
    fn duplicate_events_are_idempotent() {
        let mut p = PowerPolicy::new();
        assert_eq!(p.on_event(PowerEvent::LidClosed), CaptureAction::StopAndRelease);
        assert_eq!(p.on_event(PowerEvent::LidClosed), CaptureAction::StopAndRelease);
        assert_eq!(p.on_event(PowerEvent::LidOpened), CaptureAction::ReopenNow);
        assert_eq!(p.on_event(PowerEvent::LidOpened), CaptureAction::KeepRunning);
    }
}
