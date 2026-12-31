//! `--sla` latency report: percentiles and gate verdicts for the capture -> crop -> inference ->
//! publish loop.
//!
//! The crop gate is the P0-1 budget (mean <= 400 us for a model-input crop). The e2e gate is the
//! M4 budget (mean < 10 ms, p99 < 14 ms) applied to dequeue -> crop -> model inference ->
//! telemetry publish, i.e. everything the host does with a frame before publishing it.

/// P0-1 budget for one 256x256 crop (mean, microseconds).
pub const CROP_MEAN_BUDGET_US: u64 = 400;
/// M4 e2e mean budget (dequeue -> publish, microseconds).
pub const E2E_MEAN_BUDGET_US: u64 = 10_000;
/// M4 e2e p99 budget (microseconds).
pub const E2E_P99_BUDGET_US: u64 = 14_000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stats {
    pub count: usize,
    pub mean: f64,
    pub p50: u64,
    pub p99: u64,
    pub max: u64,
}

impl Stats {
    pub fn from_samples(samples: &[u64]) -> Self {
        if samples.is_empty() {
            return Self::default();
        }
        let mut sorted = samples.to_vec();
        sorted.sort_unstable();
        let n = sorted.len();
        let mean = sorted.iter().sum::<u64>() as f64 / n as f64;
        Self {
            count: n,
            mean,
            p50: sorted[n / 2],
            p99: sorted[(n * 99) / 100],
            max: sorted[n - 1],
        }
    }
}

/// Capture-side frame outcome counters (diagnostic breakdown of the same run).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SlaCounts {
    pub valid: usize,
    pub gated: usize,
    pub invalid: usize,
    pub detect: usize,
    pub landmark: usize,
    pub iris_fail: usize,
    /// Inter-frame intervals above LONG_GAP_US.
    pub long_gaps: usize,
}

/// An inter-frame gap above this is reported as a capture stall candidate.
pub const LONG_GAP_US: u64 = 50_000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SlaReport {
    pub crop: Stats,
    pub e2e: Stats,
    pub interval: Stats,
    pub counts: SlaCounts,
}

impl SlaReport {
    pub fn new(crop_us: &[u64], e2e_us: &[u64], interval_us: &[u64]) -> Self {
        Self::new_with_counts(crop_us, e2e_us, interval_us, SlaCounts::default())
    }

    pub fn new_with_counts(
        crop_us: &[u64],
        e2e_us: &[u64],
        interval_us: &[u64],
        counts: SlaCounts,
    ) -> Self {
        Self {
            crop: Stats::from_samples(crop_us),
            e2e: Stats::from_samples(e2e_us),
            interval: Stats::from_samples(interval_us),
            counts,
        }
    }

    pub fn frames(&self) -> usize {
        self.crop.count
    }

    /// Effective frame rate implied by the mean inter-frame interval (0 when no interval was
    /// recorded). Bursty device delivery averages out here even when p50/p99 are far apart.
    pub fn effective_fps(&self) -> f64 {
        if self.interval.count == 0 || self.interval.mean <= 0.0 {
            0.0
        } else {
            1_000_000.0 / self.interval.mean
        }
    }

    pub fn crop_gate_ok(&self) -> bool {
        self.frames() > 0 && self.crop.mean <= CROP_MEAN_BUDGET_US as f64
    }

    pub fn e2e_gate_ok(&self) -> bool {
        self.frames() > 0
            && self.e2e.mean < E2E_MEAN_BUDGET_US as f64
            && self.e2e.p99 < E2E_P99_BUDGET_US
    }

    /// True when every gate the host can measure today passes. Inference gates are reported as
    /// unverified rather than passed.
    pub fn gates_ok(&self) -> bool {
        self.crop_gate_ok() && self.e2e_gate_ok()
    }

    pub fn format(&self) -> String {
        let mark = |ok: bool| if ok { "PASS" } else { "FAIL" };
        let mut out = String::new();
        out.push_str(&format!("SLA report: {} frames\n", self.frames()));
        out.push_str(&format!(
            "  crop      mean {:7.1} us  p50 {:6} us  p99 {:6} us  max {:6} us   [{} <= {} us mean]\n",
            self.crop.mean,
            self.crop.p50,
            self.crop.p99,
            self.crop.max,
            mark(self.crop_gate_ok()),
            CROP_MEAN_BUDGET_US
        ));
        out.push_str(&format!(
            "  e2e       mean {:7.1} us  p50 {:6} us  p99 {:6} us  max {:6} us   [{} mean < {} us, p99 < {} us]\n",
            self.e2e.mean,
            self.e2e.p50,
            self.e2e.p99,
            self.e2e.max,
            mark(self.e2e_gate_ok()),
            E2E_MEAN_BUDGET_US,
            E2E_P99_BUDGET_US
        ));
        out.push_str(&format!(
            "  interval  mean {:7.1} us  p50 {:6} us  p99 {:6} us  max {:6} us   [{:.1} fps effective]\n",
            self.interval.mean,
            self.interval.p50,
            self.interval.p99,
            self.interval.max,
            self.effective_fps()
        ));
        out.push_str(&format!(
            "  capture   valid {}  gated {}  invalid {}  detect {}  landmark {}  iris_fail {}  gaps>{}ms {}\n",
            self.counts.valid,
            self.counts.gated,
            self.counts.invalid,
            self.counts.detect,
            self.counts.landmark,
            self.counts.iris_fail,
            LONG_GAP_US / 1000,
            self.counts.long_gaps
        ));
        out.push_str(&format!(
            "  verdict: {} (capture -> crop -> inference -> publish)\n",
            if self.gates_ok() { "PASS" } else { "FAIL" }
        ));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_match_sorted_samples() {
        let samples: Vec<u64> = (1..=100).collect();
        let s = Stats::from_samples(&samples);
        assert_eq!(s.count, 100);
        assert_eq!(s.p50, 51);
        assert_eq!(s.p99, 100);
        assert_eq!(s.max, 100);
        assert!((s.mean - 50.5).abs() < 1e-9);

        let one = Stats::from_samples(&[42]);
        assert_eq!((one.p50, one.p99, one.max), (42, 42, 42));
        assert_eq!(Stats::from_samples(&[]), Stats::default());
    }

    #[test]
    fn gates_pass_inside_budget_and_fail_outside() {
        let ok = SlaReport::new(&[120, 130, 110], &[900, 1200, 1100], &[16666, 16700, 16600]);
        assert!(ok.crop_gate_ok());
        assert!(ok.e2e_gate_ok());
        assert!(ok.gates_ok());
        assert!((ok.effective_fps() - 60.0).abs() < 0.1, "fps {}", ok.effective_fps());

        let slow_crop = SlaReport::new(&[500, 520, 480], &[900, 1200, 1100], &[16666]);
        assert!(!slow_crop.crop_gate_ok());
        assert!(slow_crop.e2e_gate_ok());
        assert!(!slow_crop.gates_ok());

        // p99 over the M4 budget while the mean stays under it.
        let mut e2e: Vec<u64> = vec![1000; 99];
        e2e.push(20_000);
        let tail = SlaReport::new(&[100; 100], &e2e, &[16_666; 100]);
        assert!(tail.e2e.mean < E2E_MEAN_BUDGET_US as f64);
        assert!(!tail.e2e_gate_ok());
    }

    #[test]
    fn report_is_empty_safe_and_formats_verdict() {
        let empty = SlaReport::default();
        assert!(!empty.gates_ok());
        assert_eq!(empty.effective_fps(), 0.0);
        let text = empty.format();
        assert!(text.contains("0 frames"));
        assert!(text.contains("verdict: FAIL"));

        let report = SlaReport::new(&[120, 130], &[900, 1100], &[16_666, 16_700]);
        let text = report.format();
        assert!(text.contains("SLA report: 2 frames"));
        assert!(text.contains("crop"));
        assert!(text.contains("e2e"));
        assert!(text.contains("interval"));
        assert!(text.contains("fps effective"));
        assert!(text.contains("verdict: PASS"));
        assert!(text.contains("capture -> crop -> inference -> publish"));
        assert!(text.contains("capture   valid 0"));
    }

    #[test]
    fn counts_are_formatted_with_gap_breakdown() {
        let counts = SlaCounts {
            valid: 9,
            gated: 2,
            invalid: 1,
            detect: 3,
            landmark: 7,
            iris_fail: 1,
            long_gaps: 4,
        };
        let report = SlaReport::new_with_counts(&[100, 110], &[900, 1000], &[33_000, 80_000], counts);
        let text = report.format();
        assert!(text.contains("valid 9  gated 2  invalid 1  detect 3  landmark 7  iris_fail 1  gaps>50ms 4"), "{text}");
        assert!(text.contains("max  80000 us"), "{text}");
    }
}
