//! Multi-channel One Euro filter with real QPC time steps.

use core::f32::consts::PI;

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct OneEuroParams {
    pub min_cutoff_hz: f32,
    pub beta: f32,
    pub d_cutoff_hz: f32,
}

impl OneEuroParams {
    /// `eye_center_filtered_mm`: `fc_min = 1.2 Hz`, `beta = 0.04`.
    pub const EYE_CENTER: Self = Self {
        min_cutoff_hz: 1.2,
        beta: 0.04,
        d_cutoff_hz: 1.0,
    };

    /// `gaze_screen_uv`: `fc_min = 2.5 Hz`, `beta = 0.15`.
    pub const GAZE_UV: Self = Self {
        min_cutoff_hz: 2.5,
        beta: 0.15,
        d_cutoff_hz: 1.0,
    };
}

#[inline]
fn alpha(cutoff_hz: f32, dt: f32) -> f32 {
    let tau = 1.0 / (2.0 * PI * cutoff_hz);
    1.0 / (1.0 + tau / dt)
}

#[derive(Copy, Clone, Debug)]
pub struct OneEuroFilter {
    params: OneEuroParams,
    prev_raw: Option<f32>,
    prev_x_hat: f32,
    prev_dx_hat: f32,
}

impl OneEuroFilter {
    pub fn new(params: OneEuroParams) -> Self {
        Self {
            params,
            prev_raw: None,
            prev_x_hat: 0.0,
            prev_dx_hat: 0.0,
        }
    }

    /// Forget history. Call on tracking loss or modality switch.
    pub fn reset(&mut self) {
        self.prev_raw = None;
        self.prev_x_hat = 0.0;
        self.prev_dx_hat = 0.0;
    }

    pub fn params(&self) -> OneEuroParams {
        self.params
    }

    /// Filter one sample. `dt` is the real elapsed time in seconds since the previous sample.
    pub fn filter(&mut self, x: f32, dt: f32) -> f32 {
        if !x.is_finite() {
            return if self.prev_raw.is_some() { self.prev_x_hat } else { 0.0 };
        }
        let dt = if dt.is_finite() && dt > 1e-4 { dt } else { 1e-4 };
        let Some(prev) = self.prev_raw else {
            self.prev_raw = Some(x);
            self.prev_x_hat = x;
            self.prev_dx_hat = 0.0;
            return x;
        };

        let dx = (x - prev) / dt;
        let a_d = alpha(self.params.d_cutoff_hz, dt);
        let dx_hat = a_d * dx + (1.0 - a_d) * self.prev_dx_hat;
        let cutoff = self.params.min_cutoff_hz + self.params.beta * dx_hat.abs();
        let a = alpha(cutoff, dt);
        let x_hat = a * x + (1.0 - a) * self.prev_x_hat;

        self.prev_raw = Some(x);
        self.prev_x_hat = x_hat;
        self.prev_dx_hat = dx_hat;
        x_hat
    }
}

/// Fixed-size bank of independent filters, one per scalar channel.
#[derive(Clone, Debug)]
pub struct OneEuroBank<const N: usize> {
    filters: [OneEuroFilter; N],
}

impl<const N: usize> OneEuroBank<N> {
    pub fn new(params: OneEuroParams) -> Self {
        Self {
            filters: [OneEuroFilter::new(params); N],
        }
    }

    pub fn reset(&mut self) {
        for f in &mut self.filters {
            f.reset();
        }
    }

    pub fn update(&mut self, values: &[f32; N], dt: f32) -> [f32; N] {
        let mut out = [0.0f32; N];
        for (i, f) in self.filters.iter_mut().enumerate() {
            out[i] = f.filter(values[i], dt);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_sample_passes_through_and_constant_input_stays_put() {
        let mut f = OneEuroFilter::new(OneEuroParams::EYE_CENTER);
        assert_eq!(f.filter(42.0, 1.0 / 60.0), 42.0);
        let mut y = 42.0;
        for _ in 0..120 {
            y = f.filter(42.0, 1.0 / 60.0);
        }
        assert!((y - 42.0).abs() < 1e-4);
    }

    #[test]
    fn attenuates_static_jitter() {
        let mut f = OneEuroFilter::new(OneEuroParams::EYE_CENTER);
        let mut max_dev = 0.0f32;
        for i in 0..240 {
            let raw = if i % 2 == 0 { 1.0 } else { -1.0 };
            let last = f.filter(raw, 1.0 / 60.0);
            if i > 60 {
                max_dev = max_dev.max(last.abs());
            }
        }
        assert!(max_dev < 0.25, "filtered jitter too high: {max_dev}");
    }

    #[test]
    fn higher_beta_tracks_motion_faster() {
        let dt = 1.0 / 60.0;
        let mut slow = OneEuroFilter::new(OneEuroParams {
            min_cutoff_hz: 1.2,
            beta: 0.0,
            d_cutoff_hz: 1.0,
        });
        let mut fast = OneEuroFilter::new(OneEuroParams::EYE_CENTER);
        let mut y_slow = 0.0;
        let mut y_fast = 0.0;
        for i in 0..60 {
            let x = i as f32 * 2.0;
            y_slow = slow.filter(x, dt);
            y_fast = fast.filter(x, dt);
        }
        assert!(y_fast > y_slow, "fast={y_fast} slow={y_slow}");
    }

    #[test]
    fn bank_filters_channels_independently_and_resets() {
        let mut bank = OneEuroBank::<2>::new(OneEuroParams::GAZE_UV);
        let a = bank.update(&[0.2, 0.8], 1.0 / 60.0);
        assert_eq!(a, [0.2, 0.8]);
        bank.reset();
        let b = bank.update(&[0.9, 0.1], 1.0 / 60.0);
        assert_eq!(b, [0.9, 0.1]);
    }

    #[test]
    fn non_positive_dt_is_clamped_not_nan() {
        let mut f = OneEuroFilter::new(OneEuroParams::EYE_CENTER);
        f.filter(1.0, 0.016);
        let y = f.filter(2.0, 0.0);
        assert!(y.is_finite());
    }

    #[test]
    fn non_finite_samples_do_not_poison_the_filter() {
        let mut f = OneEuroFilter::new(OneEuroParams::GAZE_UV);
        assert_eq!(f.filter(f32::NAN, 0.016), 0.0, "no history yet -> 0.0");
        assert_eq!(f.filter(0.5, 0.016), 0.5);
        assert_eq!(f.filter(f32::NAN, 0.016), 0.5, "NaN returns the last filtered value");
        assert_eq!(f.filter(f32::INFINITY, 0.016), 0.5);
        let next = f.filter(0.55, 0.016);
        assert!(next.is_finite() && next > 0.5, "state survived: {next}");

        let mut bank = OneEuroBank::<3>::new(OneEuroParams::EYE_CENTER);
        let out = bank.update(&[1.0, f32::NAN, -2.0], 0.016);
        assert_eq!(out[0], 1.0);
        assert_eq!(out[1], 0.0);
        assert_eq!(out[2], -2.0);
        let out2 = bank.update(&[1.0, 0.5, -2.0], 0.016);
        assert!(out2.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn extreme_steps_stay_finite_and_reset_restarts_cleanly() {
        let mut f = OneEuroFilter::new(OneEuroParams::GAZE_UV);
        for i in 0..40 {
            let x = if i % 2 == 0 { 1e6 } else { -1e6 };
            let last = f.filter(x, 0.016);
            assert!(last.is_finite(), "iter {i}: {last}");
        }
        f.reset();
        assert_eq!(f.filter(0.42, 0.016), 0.42, "first sample after reset passes through");
        // Zero / negative / NaN dt are clamped to a small positive step, never NaN.
        for dt in [0.0f32, -1.0, f32::NAN, f32::INFINITY, 1e-9] {
            let v = f.filter(0.5, dt);
            assert!(v.is_finite(), "dt={dt} -> {v}");
        }
    }
}
