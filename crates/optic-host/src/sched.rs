//! Windows scheduling hardening for the capture/pipeline path.
//!
//! The e2e budget is load-sensitive: on an idle machine the host is well inside the gate, but
//! with the desktop busy the pipeline thread and the ORT intra-op workers get preempted and the
//! p99 doubles. These helpers ask Windows to keep the host out of background throttling and on
//! the performance cores:
//!
//! * disable EcoQoS (`ProcessPowerThrottling` with `EXECUTION_SPEED` off);
//! * raise the process to `ABOVE_NORMAL_PRIORITY_CLASS`;
//! * pin the process (so threads created later, including the ORT pool, inherit it) and the
//!   calling thread to the performance cores on hybrid CPUs (the highest `EfficiencyClass`:
//!   on the i9-14900HX the P-cores carry class 1 and the E-cores class 0);
//! * boost the calling thread to `THREAD_PRIORITY_HIGHEST` and register it with MMCSS
//!   (`Games` task, `AVRT_PRIORITY_HIGH`);
//! * request 1 ms timer resolution for the lifetime of the process.
//!
//! `OPTIC_SCHED=off` makes this module a no-op (for A/B runs); `OPTIC_SCHED=normal` keeps the
//! EcoQoS and timer changes but leaves priorities and CPU sets alone. `OPTIC_SCHED_STEPS` is a
//! comma list (`prio,threadprio,mmcss,cpus`) that limits which `high` steps run, for bisecting.
//! `OPTIC_SCHED_LOG=1` prints the applied report to stderr.

use windows::core::w;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::SystemInformation::{
    GetSystemCpuSetInformation, CPU_SET_INFORMATION_TYPE, SYSTEM_CPU_SET_INFORMATION,
};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, AvSetMmThreadPriority,
    GetCurrentProcess, GetCurrentThread, SetPriorityClass, SetProcessDefaultCpuSets,
    SetProcessInformation, SetThreadPriority, SetThreadSelectedCpuSets,
    ABOVE_NORMAL_PRIORITY_CLASS, AVRT_PRIORITY_HIGH, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
    ProcessPowerThrottling, THREAD_PRIORITY_HIGHEST,
};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SchedMode {
    Off,
    Normal,
    High,
}

impl SchedMode {
    pub fn parse(value: Option<&str>) -> Self {
        match value.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
            Some("off") | Some("0") | Some("none") => SchedMode::Off,
            Some("normal") | Some("1") => SchedMode::Normal,
            _ => SchedMode::High,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            SchedMode::Off => "off",
            SchedMode::Normal => "normal",
            SchedMode::High => "high",
        }
    }
}

/// What [`apply_current_thread`] managed to change.
#[derive(Clone, Debug, Default)]
pub struct SchedReport {
    pub mode: &'static str,
    pub ecoqos_off: bool,
    pub process_priority: bool,
    pub thread_priority: bool,
    pub mmcss: bool,
    pub timer_1ms: bool,
    /// `(selected, total)` CPU sets on a hybrid CPU; `None` when the CPU is homogeneous.
    pub cpu_sets: Option<(usize, usize)>,
}

impl SchedReport {
    pub fn summary(&self) -> String {
        let cpus = match self.cpu_sets {
            Some((sel, total)) => format!("{sel}/{total} P-core sets"),
            None => "all cores".to_string(),
        };
        format!(
            "sched mode={} ecoqos_off={} process_prio={} thread_prio={} mmcss={} timer_1ms={} cpu={}",
            self.mode,
            self.ecoqos_off,
            self.process_priority,
            self.thread_priority,
            self.mmcss,
            self.timer_1ms,
            cpus
        )
    }
}

/// Reverts the per-thread and process-wide settings on drop.
pub struct SchedGuard {
    avrt: Option<HANDLE>,
    timer: bool,
}

impl Drop for SchedGuard {
    fn drop(&mut self) {
        if let Some(handle) = self.avrt.take() {
            let _ = unsafe { AvRevertMmThreadCharacteristics(handle) };
        }
        if self.timer {
            unsafe {
                timeEndPeriod(1);
            }
        }
    }
}

fn disable_ecoqos() -> bool {
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: 0,
    };
    unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            &state as *const PROCESS_POWER_THROTTLING_STATE as *const core::ffi::c_void,
            core::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
        .is_ok()
    }
}

fn pin_to_performance_cores() -> Option<(usize, usize)> {
    unsafe {
        let mut len = 0u32;
        let _ = GetSystemCpuSetInformation(None, 0, &mut len, GetCurrentProcess(), 0);
        if len == 0 {
            return None;
        }
        let words = (len as usize).div_ceil(8) + 1;
        let mut buf: Vec<u64> = vec![0; words];
        let mut got = len;
        if !GetSystemCpuSetInformation(
            Some(buf.as_mut_ptr() as *mut SYSTEM_CPU_SET_INFORMATION),
            len,
            &mut got,
            GetCurrentProcess(),
            0,
        )
        .as_bool()
        {
            return None;
        }
        let base = buf.as_ptr() as *const u8;
        let mut off = 0usize;
        let mut total = 0usize;
        let mut entries: Vec<(u8, u32)> = Vec::new();
        while off + 8 <= got as usize {
            let size = *(base.add(off) as *const u32) as usize;
            let ty = *(base.add(off + 4) as *const u32);
            if size < 8 || off + size > got as usize {
                break;
            }
            if ty == CPU_SET_INFORMATION_TYPE(0).0 as u32 {
                let id = *(base.add(off + 8) as *const u32);
                let class = *base.add(off + 18);
                entries.push((class, id));
                total += 1;
            }
            off += size;
        }
        if entries.is_empty() {
            return None;
        }
        let low_class = entries.iter().map(|(c, _)| *c).min().unwrap_or(0);
        let high_class = entries.iter().map(|(c, _)| *c).max().unwrap_or(0);
        if low_class == high_class {
            return None;
        }
        // On the i9-14900HX test machine the SMT pairs (P-cores, logical processors 0-15) carry
        // efficiency class 1 and the E-cores class 0, so the highest class is the fast one.
        let ids: Vec<u32> = entries
            .iter()
            .filter(|(c, _)| *c == high_class)
            .map(|(_, id)| *id)
            .collect();
        if ids.is_empty() {
            return None;
        }
        let _ = SetProcessDefaultCpuSets(GetCurrentProcess(), Some(&ids));
        let _ = SetThreadSelectedCpuSets(GetCurrentThread(), &ids);
        Some((ids.len(), total))
    }
}

/// Apply the scheduling policy to the calling process and thread.
pub fn apply_current_thread() -> (SchedGuard, SchedReport) {
    let env = std::env::var("OPTIC_SCHED").ok();
    let mode = SchedMode::parse(env.as_deref());
    let mut guard = SchedGuard {
        avrt: None,
        timer: false,
    };
    let mut report = SchedReport {
        mode: mode.as_str(),
        ..SchedReport::default()
    };
    if mode == SchedMode::Off {
        if std::env::var("OPTIC_SCHED_LOG").ok().as_deref() == Some("1") {
            eprintln!("{}", report.summary());
        }
        return (guard, report);
    }
    report.ecoqos_off = disable_ecoqos();
    if unsafe { timeBeginPeriod(1) } == 0 {
        guard.timer = true;
        report.timer_1ms = true;
    }
    if mode == SchedMode::High {
        let steps = std::env::var("OPTIC_SCHED_STEPS").unwrap_or_default();
        let want = |name: &str| steps.is_empty() || steps.split(',').any(|s| s.trim() == name);
        unsafe {
            if want("prio") {
                report.process_priority =
                    SetPriorityClass(GetCurrentProcess(), ABOVE_NORMAL_PRIORITY_CLASS).is_ok();
            }
            if want("threadprio") {
                report.thread_priority =
                    SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST).is_ok();
            }
            if want("mmcss") {
                let mut task_index = 0u32;
                if let Ok(handle) = AvSetMmThreadCharacteristicsW(w!("Games"), &mut task_index) {
                    let _ = AvSetMmThreadPriority(handle, AVRT_PRIORITY_HIGH);
                    guard.avrt = Some(handle);
                    report.mmcss = true;
                }
            }
        }
        if want("cpus") {
            report.cpu_sets = pin_to_performance_cores();
        }
    }
    if std::env::var("OPTIC_SCHED_LOG").ok().as_deref() == Some("1") {
        eprintln!("{}", report.summary());
    }
    (guard, report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_parsing_defaults_to_high_and_accepts_off_and_normal() {
        assert_eq!(SchedMode::parse(None), SchedMode::High);
        assert_eq!(SchedMode::parse(Some("off")), SchedMode::Off);
        assert_eq!(SchedMode::parse(Some(" OFF ")), SchedMode::Off);
        assert_eq!(SchedMode::parse(Some("0")), SchedMode::Off);
        assert_eq!(SchedMode::parse(Some("normal")), SchedMode::Normal);
        assert_eq!(SchedMode::parse(Some("high")), SchedMode::High);
        assert_eq!(SchedMode::parse(Some("anything-else")), SchedMode::High);
    }

    #[test]
    fn report_summary_names_every_field() {
        let report = SchedReport {
            mode: "high",
            ecoqos_off: true,
            process_priority: true,
            thread_priority: true,
            mmcss: true,
            timer_1ms: true,
            cpu_sets: Some((16, 32)),
        };
        let text = report.summary();
        assert!(text.contains("mode=high"));
        assert!(text.contains("ecoqos_off=true"));
        assert!(text.contains("cpu=16/32 P-core sets"));
        let empty = SchedReport::default().summary();
        assert!(empty.contains("cpu=all cores"));
    }
}
