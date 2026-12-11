//! Post-output RMS and decaying sample peaks; dBFS, silence floor -100.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Levels {
    pub rms: [f32; 2],
    pub peak: [f32; 2],
}
impl Default for Levels {
    fn default() -> Self {
        Self {
            rms: [-100.; 2],
            peak: [-100.; 2],
        }
    }
}
#[derive(Default)]
#[cfg(any(test, all(feature = "audio", not(target_family = "wasm"))))]
pub(crate) struct Meter {
    sum: [f64; 2],
    peak: [f32; 2],
    frames: usize,
    pub levels: Levels,
}
#[cfg(any(test, all(feature = "audio", not(target_family = "wasm"))))]
impl Meter {
    pub fn push(&mut self, sample: [f32; 2], rate: f64) {
        for i in 0..2 {
            self.sum[i] += sample[i] as f64 * sample[i] as f64;
            self.peak[i] = self.peak[i].max(sample[i].abs());
        }
        self.frames += 1;
        if self.frames >= (rate / 20.) as usize {
            let db = |v: f64| {
                if v <= 0.00001 {
                    -100.
                } else {
                    (20. * v.log10()) as f32
                }
            };
            for i in 0..2 {
                self.levels.rms[i] = db((self.sum[i] / self.frames as f64).sqrt());
                self.levels.peak[i] = db(self.peak[i] as f64).max(self.levels.peak[i] - 3.);
            }
            self.sum = [0.; 2];
            self.peak = [0.; 2];
            self.frames = 0;
        }
    }
    #[cfg(all(feature = "audio", not(target_family = "wasm")))]
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn calibrated_stereo_and_decay() {
        let mut meter = Meter::default();
        for _ in 0..4800 {
            meter.push([0.5, 0.25], 48000.);
        }
        assert!((meter.levels.rms[0] + 6.0206).abs() < 0.01);
        assert!((meter.levels.rms[1] + 12.0412).abs() < 0.01);
        for _ in 0..96000 {
            meter.push([0., 0.], 48000.);
        }
        assert_eq!(meter.levels.rms, [-100.; 2]);
        assert_eq!(meter.levels.peak, [-100.; 2]);
    }
}
