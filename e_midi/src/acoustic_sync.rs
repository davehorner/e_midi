//! Opt-in acoustic measurements. Network time remains authoritative.
use std::{collections::VecDeque, time::{Duration, Instant}};

/// Quiet, windowed broadband reference pulse (12 ms).
pub const PROBE_SECONDS: f64 = 0.012;
const MIN_CONFIDENCE: f64 = 0.60;
const MAX_WINDOW_SECONDS: f64 = 0.6;

pub(crate) fn probe_sample(seconds: f64) -> f32 {
    if !(0.0..PROBE_SECONDS).contains(&seconds) {
        return 0.;
    }
    let phase = std::f64::consts::TAU
        * (800. * seconds + 0.5 * (4500. - 800.) / PROBE_SECONDS * seconds * seconds);
    let envelope = (std::f64::consts::PI * seconds / PROBE_SECONDS).sin().powi(2);
    (phase.sin() * envelope * 0.15) as f32
}

fn signed_ms(a: Instant, b: Instant) -> f64 {
    if a >= b {
        a.duration_since(b).as_secs_f64() * 1000.
    } else {
        -b.duration_since(a).as_secs_f64() * 1000.
    }
}

/// Timestamp of the first captured sample, not the callback arrival.
#[derive(Debug)]
pub struct CaptureBlock {
    pub first_frame: Instant,
    pub sample_rate: u32,
    pub samples: Vec<f32>,
}

/// Append consecutive capture blocks to a bounded analysis window.
/// Timestamp discontinuities are rejected, not silently stitched together.
pub fn append_block(window: &mut CaptureBlock, block: CaptureBlock) -> bool {
    if window.sample_rate != block.sample_rate || window.sample_rate == 0 {
        return false;
    }
    let expected = window.first_frame
        + Duration::from_secs_f64(window.samples.len() as f64 / window.sample_rate as f64);
    if signed_ms(block.first_frame, expected).abs() > 5.
        || window.samples.len().saturating_add(block.samples.len())
            > (window.sample_rate as f64 * MAX_WINDOW_SECONDS) as usize
    {
        return false;
    }
    window.samples.extend(block.samples);
    true
}

#[derive(Clone, Copy, Debug)]
pub struct Observation {
    pub reference_at: Instant,
    pub captured_at: Instant,
    /// Signed arrival minus scheduled emission, including all path delays.
    pub delay_ms: f64,
    /// Absolute normalized correlation, 0..=1 (not a probability).
    pub confidence: f64,
    pub peak: f32,
}

/// Match a known chirp in a short, timestamped capture window. Runs off the
/// real-time thread. Reject silence, weak matches and ambiguous echoes.
pub fn detect(window: &CaptureBlock, reference_at: Instant) -> Option<Observation> {
    let rate = window.sample_rate;
    if !(16_000..=192_000).contains(&rate)
        || window.samples.len() > (rate as f64 * MAX_WINDOW_SECONDS) as usize
        || window.samples.iter().any(|x| !x.is_finite())
    {
        return None;
    }
    let n = (rate as f64 * PROBE_SECONDS).ceil() as usize;
    if window.samples.len() < n {
        return None;
    }
    let mut reference: Vec<f64> = (0..n)
        .map(|i| probe_sample(i as f64 / rate as f64) as f64)
        .collect();
    let mean = reference.iter().sum::<f64>() / n as f64;
    for x in &mut reference {
        *x -= mean;
    }
    let energy = reference.iter().map(|x| x * x).sum::<f64>();
    let mut scores = Vec::with_capacity(window.samples.len() - n + 1);
    for segment in window.samples.windows(n) {
        let mut sum = 0.;
        let mut squares = 0.;
        let mut dot = 0.;
        for (&x, &r) in segment.iter().zip(&reference) {
            let x = x as f64;
            sum += x;
            squares += x * x;
            dot += x * r;
        }
        let variance = (squares - sum * sum / n as f64).max(0.);
        let score = if variance > n as f64 * 1e-10 {
            (dot.abs() / (variance * energy).sqrt()).min(1.)
        } else {
            0.
        };
        scores.push(score);
    }
    let (index, &confidence) = scores.iter().enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))?;
    if confidence < MIN_CONFIDENCE {
        return None;
    }
    let guard = (rate as f64 * 0.002) as usize;
    if scores.iter().enumerate().any(|(i, &score)| {
        i.abs_diff(index) > guard && score > confidence - 0.08
    }) {
        return None;
    }
    let captured_at = window.first_frame + Duration::from_secs_f64(index as f64 / rate as f64);
    let peak = window.samples[index..index + n].iter().map(|x| x.abs()).fold(0., f32::max);
    Some(Observation {
        reference_at,
        captured_at,
        delay_ms: signed_ms(captured_at, reference_at),
        confidence,
        peak,
    })
}

/// Rolling least-squares fit of acoustic path delay against reference time.
/// Drift also includes changing distance or device latency: not oscillator-only.
#[derive(Default)]
pub struct DelayTracker {
    observations: VecDeque<Observation>,
}

#[derive(Clone, Copy, Debug)]
pub struct Diagnostics {
    pub count: usize,
    pub delay_ms: f64,
    pub drift_ppm: Option<f64>,
    pub confidence: f64,
}

impl DelayTracker {
    pub fn reset(&mut self) {
        self.observations.clear();
    }

    pub fn observe(&mut self, observation: Observation) -> bool {
        if !(MIN_CONFIDENCE..=1.).contains(&observation.confidence)
            || !observation.delay_ms.is_finite()
            || observation.delay_ms.abs() > 600.
            || self.observations.back().is_some_and(|last| {
                observation.reference_at <= last.reference_at
            })
        {
            return false;
        }
        if self.observations.len() == 32 {
            self.observations.pop_front();
        }
        self.observations.push_back(observation);
        true
    }

    pub fn diagnostics(&self) -> Option<Diagnostics> {
        let first = self.observations.front()?;
        let last = self.observations.back()?;
        let count = self.observations.len();
        let n = count as f64;
        let mean_x = self.observations.iter()
            .map(|o| o.reference_at.duration_since(first.reference_at).as_secs_f64())
            .sum::<f64>() / n;
        let mean_y = self.observations.iter().map(|o| o.delay_ms).sum::<f64>() / n;
        let mut xx = 0.;
        let mut xy = 0.;
        for o in &self.observations {
            let x = o.reference_at.duration_since(first.reference_at).as_secs_f64() - mean_x;
            xx += x * x;
            xy += x * (o.delay_ms - mean_y);
        }
        let mut delays: Vec<_> = self.observations.iter().map(|o| o.delay_ms).collect();
        delays.sort_by(f64::total_cmp);
        let drift_ppm = (count >= 3
            && last.reference_at.duration_since(first.reference_at).as_secs_f64() >= 5.
            && xx > 0.).then(|| 1000. * xy / xx);
        Some(Diagnostics {
            count,
            delay_ms: delays[count / 2],
            drift_ppm,
            confidence: self.observations.iter().map(|o| o.confidence).sum::<f64>() / n,
        })
    }
}

/// Default CPAL microphone; processing is platform-dependent. For guaranteed
/// preset selection, an Android host can supply timestamped UNPROCESSED blocks
/// from AudioRecord/AAudio directly to detect(). No mic data is sent over LAN.
pub struct Microphone {
    _stream: cpal::Stream,
    pub blocks: std::sync::mpsc::Receiver<CaptureBlock>,
    pub errors: std::sync::mpsc::Receiver<String>,
}

impl Microphone {
    pub fn open_default() -> anyhow::Result<Self> {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
        let device = cpal::default_host().default_input_device()
            .ok_or_else(|| anyhow::anyhow!("No microphone available"))?;
        let supported = device.default_input_config()?;
        let config = supported.config();
        let (tx, blocks) = std::sync::mpsc::sync_channel(8);
        let (err_tx, errors) = std::sync::mpsc::sync_channel(4);
        let stream = match supported.sample_format() {
            cpal::SampleFormat::F32 => input::<f32>(&device, config, tx, err_tx)?,
            cpal::SampleFormat::I16 => input::<i16>(&device, config, tx, err_tx)?,
            cpal::SampleFormat::U16 => input::<u16>(&device, config, tx, err_tx)?,
            format => anyhow::bail!("Unsupported microphone sample format {format:?}"),
        };
        stream.play()?;
        Ok(Self { _stream: stream, blocks, errors })
    }
}

fn input<T: cpal::SizedSample>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    tx: std::sync::mpsc::SyncSender<CaptureBlock>,
    errors: std::sync::mpsc::SyncSender<String>,
) -> Result<cpal::Stream, cpal::Error>
where
    f32: cpal::FromSample<T>,
{
    use cpal::{traits::DeviceTrait, Sample};
    let rate = config.sample_rate;
    let channels = config.channels as usize;
    device.build_input_stream(
        config,
        move |data: &[T], info| {
            let callback = Instant::now();
            let ts = info.timestamp();
            let Some(age) = ts.callback.checked_duration_since(ts.capture) else { return; };
            if age > Duration::from_millis(500) || channels == 0 {
                return;
            }
            let Some(first_frame) = callback.checked_sub(age) else { return; };
            // Bounded queue, no blocking. Downmix to mono, cap each allocation.
            for (i, frames) in data.chunks(2048 * channels).enumerate() {
                let samples: Vec<f32> = frames.chunks_exact(channels)
                    .map(|frame| frame.iter().map(|&x| f32::from_sample(x)).sum::<f32>() / channels as f32)
                    .collect();
                let block = CaptureBlock {
                    first_frame: first_frame + Duration::from_secs_f64((i * 2048) as f64 / rate as f64),
                    sample_rate: rate,
                    samples,
                };
                if tx.try_send(block).is_err() {
                    break;
                }
            }
        },
        move |error| { let _ = errors.try_send(error.to_string()); },
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn impulse(rate: u32, at: Instant, lag: usize) -> CaptureBlock {
        let mut samples = vec![0.; rate as usize / 10];
        let n = (rate as f64 * PROBE_SECONDS).ceil() as usize;
        for (i, x) in samples.iter_mut().enumerate() {
            *x = ((i * 37 % 101) as f32 - 50.) * 0.00005;
        }
        for i in 0..n {
            samples[lag + i] -= probe_sample(i as f64 / rate as f64) * 0.7;
        }
        CaptureBlock { first_frame: at, sample_rate: rate, samples }
    }

    #[test]
    fn detects_inverted_noisy_probe_at_multiple_rates() {
        for rate in [44100, 48000] {
            let at = Instant::now();
            let lag = rate as usize / 50;
            let o = detect(&impulse(rate, at, lag), at).unwrap();
            assert!((o.delay_ms - 20.).abs() < 0.1);
            assert!(o.confidence > 0.9);
        }
    }

    #[test]
    fn rejects_silence_and_ambiguous_echo() {
        let at = Instant::now();
        let rate = 48000;
        let mut b = impulse(rate, at, 600);
        for i in 0..(rate as f64 * PROBE_SECONDS).ceil() as usize {
            b.samples[2000 + i] -= probe_sample(i as f64 / rate as f64) * 0.7;
        }
        assert!(detect(&b, at).is_none());
        b.samples.fill(0.);
        assert!(detect(&b, at).is_none());
    }

    #[test]
    fn tracks_signed_drift_and_rejects_stale_observations() {
        let at = Instant::now();
        let mut t = DelayTracker::default();
        for i in 0..8 {
            let reference_at = at + Duration::from_secs(i);
            let delay_ms = 20. + i as f64 * 0.1;
            assert!(t.observe(Observation {
                reference_at,
                captured_at: reference_at + Duration::from_secs_f64(delay_ms / 1000.),
                delay_ms, confidence: 0.95, peak: 0.1,
            }));
        }
        let d = t.diagnostics().unwrap();
        assert!((d.drift_ppm.unwrap() - 100.).abs() < 0.01);
        assert_eq!(d.count, 8);
        let stale = *t.observations.front().unwrap();
        assert!(!t.observe(stale));
        t.reset();
        assert!(t.diagnostics().is_none());
    }

    #[test]
    fn rejects_gaps_in_capture() {
        let at = Instant::now();
        let mut a = CaptureBlock { first_frame: at, sample_rate: 48000, samples: vec![0.; 480] };
        let b = |ms| CaptureBlock { first_frame: at + Duration::from_millis(ms), sample_rate: 48000, samples: vec![0.; 480] };
        assert!(append_block(&mut a, b(10)));
        assert!(!append_block(&mut a, b(50)));
        assert_eq!(a.samples.len(), 960);
    }
}
