//! Opt-in acoustic measurements. Network time remains authoritative.
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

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
    let envelope = (std::f64::consts::PI * seconds / PROBE_SECONDS)
        .sin()
        .powi(2);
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
    let (index, &confidence) = scores
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))?;
    if confidence < MIN_CONFIDENCE {
        return None;
    }
    let guard = (rate as f64 * 0.002) as usize;
    if scores
        .iter()
        .enumerate()
        .any(|(i, &score)| i.abs_diff(index) > guard && score > confidence - 0.08)
    {
        return None;
    }
    let captured_at = window.first_frame + Duration::from_secs_f64(index as f64 / rate as f64);
    let peak = window.samples[index..index + n]
        .iter()
        .map(|x| x.abs())
        .fold(0., f32::max);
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
            || self
                .observations
                .back()
                .is_some_and(|last| observation.reference_at <= last.reference_at)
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
        let mean_x = self
            .observations
            .iter()
            .map(|o| {
                o.reference_at
                    .duration_since(first.reference_at)
                    .as_secs_f64()
            })
            .sum::<f64>()
            / n;
        let mean_y = self.observations.iter().map(|o| o.delay_ms).sum::<f64>() / n;
        let mut xx = 0.;
        let mut xy = 0.;
        for o in &self.observations {
            let x = o
                .reference_at
                .duration_since(first.reference_at)
                .as_secs_f64()
                - mean_x;
            xx += x * x;
            xy += x * (o.delay_ms - mean_y);
        }
        let mut delays: Vec<_> = self.observations.iter().map(|o| o.delay_ms).collect();
        delays.sort_by(f64::total_cmp);
        let drift_ppm = (count >= 3
            && last
                .reference_at
                .duration_since(first.reference_at)
                .as_secs_f64()
                >= 5.
            && xx > 0.)
            .then(|| 1000. * xy / xx);
        Some(Diagnostics {
            count,
            delay_ms: delays[count / 2],
            drift_ppm,
            confidence: self.observations.iter().map(|o| o.confidence).sum::<f64>() / n,
        })
    }
}

/// Default CPAL microphone; processing is platform-dependent. For guaranteed
/// preset selection, use android::RawMicrophone on supported Android devices or supply timestamped UNPROCESSED blocks
/// from AudioRecord/AAudio directly to detect(). No mic data is sent over LAN.
pub struct Microphone {
    _stream: cpal::Stream,
    pub blocks: std::sync::mpsc::Receiver<CaptureBlock>,
    pub errors: std::sync::mpsc::Receiver<String>,
}

impl Microphone {
    pub fn open_default() -> anyhow::Result<Self> {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
        let device = cpal::default_host()
            .default_input_device()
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
        Ok(Self {
            _stream: stream,
            blocks,
            errors,
        })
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
            let Some(age) = ts.callback.checked_duration_since(ts.capture) else {
                return;
            };
            if age > Duration::from_millis(500) || channels == 0 {
                return;
            }
            let Some(first_frame) = callback.checked_sub(age) else {
                return;
            };
            // Bounded queue, no blocking. Downmix to mono, cap each allocation.
            for (i, frames) in data.chunks(2048 * channels).enumerate() {
                let samples: Vec<f32> = frames
                    .chunks_exact(channels)
                    .map(|frame| {
                        frame.iter().map(|&x| f32::from_sample(x)).sum::<f32>() / channels as f32
                    })
                    .collect();
                let block = CaptureBlock {
                    first_frame: first_frame
                        + Duration::from_secs_f64((i * 2048) as f64 / rate as f64),
                    sample_rate: rate,
                    samples,
                };
                if tx.try_send(block).is_err() {
                    break;
                }
            }
        },
        move |error| {
            let _ = errors.try_send(error.to_string());
        },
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
        CaptureBlock {
            first_frame: at,
            sample_rate: rate,
            samples,
        }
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
                delay_ms,
                confidence: 0.95,
                peak: 0.1,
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
        let mut a = CaptureBlock {
            first_frame: at,
            sample_rate: 48000,
            samples: vec![0.; 480],
        };
        let b = |ms| CaptureBlock {
            first_frame: at + Duration::from_millis(ms),
            sample_rate: 48000,
            samples: vec![0.; 480],
        };
        assert!(append_block(&mut a, b(10)));
        assert!(!append_block(&mut a, b(50)));
        assert_eq!(a.samples.len(), 960);
    }
}

/// Android AAudio microphone that explicitly requests UNPROCESSED (API 28+).
/// Open and read on a dedicated worker, never the output callback. An Android
/// app must first obtain RECORD_AUDIO permission. The preset is a request, not
/// proof of an unprocessed hardware signal. Use Microphone for a default route.
#[cfg(all(target_os = "android", target_pointer_width = "64"))]
pub mod android {
    use super::CaptureBlock;
    use std::{
        ffi::{c_char, c_int, c_void},
        ptr,
        time::{Duration, Instant},
    };

    const MONOTONIC: c_int = 1;
    const INPUT: i32 = 1;
    const PCM_FLOAT: i32 = 2;
    const UNPROCESSED: i32 = 9;

    #[link(name = "aaudio")]
    extern "C" {
        fn AAudio_createStreamBuilder(builder: *mut *mut c_void) -> i32;
        fn AAudioStreamBuilder_delete(builder: *mut c_void) -> i32;
        fn AAudioStreamBuilder_setDirection(builder: *mut c_void, direction: i32);
        fn AAudioStreamBuilder_setFormat(builder: *mut c_void, format: i32);
        fn AAudioStreamBuilder_setChannelCount(builder: *mut c_void, channels: i32);
        fn AAudioStreamBuilder_setSampleRate(builder: *mut c_void, rate: i32);
        fn AAudioStreamBuilder_openStream(builder: *mut c_void, stream: *mut *mut c_void) -> i32;
        fn AAudioStream_requestStart(stream: *mut c_void) -> i32;
        fn AAudioStream_requestStop(stream: *mut c_void) -> i32;
        fn AAudioStream_close(stream: *mut c_void) -> i32;
        fn AAudioStream_getFormat(stream: *mut c_void) -> i32;
        fn AAudioStream_getChannelCount(stream: *mut c_void) -> i32;
        fn AAudioStream_getSampleRate(stream: *mut c_void) -> i32;
        fn AAudioStream_getFramesRead(stream: *mut c_void) -> i64;
        fn AAudioStream_read(
            stream: *mut c_void,
            data: *mut c_void,
            frames: i32,
            timeout_ns: i64,
        ) -> i32;
        fn AAudioStream_getTimestamp(
            stream: *mut c_void,
            clock: c_int,
            position: *mut i64,
            ns: *mut i64,
        ) -> i32;
    }

    #[link(name = "dl")]
    extern "C" {
        fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
        fn dlclose(handle: *mut c_void) -> c_int;
    }

    #[repr(C)]
    struct Timespec {
        sec: i64,
        nsec: i64,
    }
    extern "C" {
        fn clock_gettime(clock: c_int, time: *mut Timespec) -> c_int;
    }

    struct Builder(*mut c_void);
    impl Drop for Builder {
        fn drop(&mut self) {
            unsafe {
                AAudioStreamBuilder_delete(self.0);
            }
        }
    }

    /// Owns one mono float input stream; drop closes it. No permission request
    /// or microphone activation occurs until explicitly opened.
    pub struct RawMicrophone {
        stream: *mut c_void,
        sample_rate: u32,
    }

    impl RawMicrophone {
        pub fn open() -> anyhow::Result<Self> {
            unsafe {
                let mut builder = ptr::null_mut();
                let result = AAudio_createStreamBuilder(&mut builder);
                anyhow::ensure!(
                    result == 0 && !builder.is_null(),
                    "AAudio builder: {result}"
                );
                let builder = Builder(builder);
                // Resolve API-28 preset setter dynamically so API-26/27 devices
                // can still load the library and use the default CPAL path.
                let lib = dlopen(c"libaaudio.so".as_ptr(), 2);
                anyhow::ensure!(!lib.is_null(), "AAudio unavailable");
                let symbol = dlsym(lib, c"AAudioStreamBuilder_setInputPreset".as_ptr());
                if symbol.is_null() {
                    dlclose(lib);
                    anyhow::bail!("UNPROCESSED requires Android API 28+");
                }
                let set_preset: unsafe extern "C" fn(*mut c_void, i32) =
                    std::mem::transmute(symbol);
                set_preset(builder.0, UNPROCESSED);
                dlclose(lib);
                AAudioStreamBuilder_setDirection(builder.0, INPUT);
                AAudioStreamBuilder_setFormat(builder.0, PCM_FLOAT);
                AAudioStreamBuilder_setChannelCount(builder.0, 1);
                AAudioStreamBuilder_setSampleRate(builder.0, 48_000);
                let mut stream = ptr::null_mut();
                let result = AAudioStreamBuilder_openStream(builder.0, &mut stream);
                anyhow::ensure!(
                    result == 0 && !stream.is_null(),
                    "AAudio open: {result} (check microphone permission)"
                );
                let rate = AAudioStream_getSampleRate(stream);
                let mic = Self {
                    stream,
                    sample_rate: rate.max(0) as u32,
                };
                anyhow::ensure!(
                    AAudioStream_getFormat(stream) == PCM_FLOAT
                        && AAudioStream_getChannelCount(stream) == 1
                        && (16_000..=192_000).contains(&rate),
                    "Unsupported negotiated capture format"
                );
                let result = AAudioStream_requestStart(stream);
                anyhow::ensure!(result == 0, "AAudio start: {result}");
                Ok(mic)
            }
        }

        /// Reads up to 480 frames, bounded by 100 ms. Drops blocks without a
        /// valid hardware timestamp rather than substituting callback time.
        pub fn read_block(&mut self) -> anyhow::Result<Option<CaptureBlock>> {
            let mut samples = vec![0f32; 480];
            unsafe {
                let count =
                    AAudioStream_read(self.stream, samples.as_mut_ptr().cast(), 480, 100_000_000);
                anyhow::ensure!(count >= 0 && count <= 480, "AAudio read: {count}");
                if count == 0 {
                    return Ok(None);
                }
                let first = AAudioStream_getFramesRead(self.stream) - i64::from(count);
                let (mut position, mut ns) = (0, 0);
                if first < 0
                    || AAudioStream_getTimestamp(self.stream, MONOTONIC, &mut position, &mut ns)
                        != 0
                {
                    return Ok(None);
                }
                let mut now = Timespec { sec: 0, nsec: 0 };
                let before = Instant::now();
                if clock_gettime(MONOTONIC, &mut now) != 0 {
                    return Ok(None);
                }
                let after = Instant::now();
                let anchor = before + after.duration_since(before) / 2;
                let delta = (ns as i128 - (now.sec as i128 * 1_000_000_000 + now.nsec as i128))
                    as f64
                    / 1_000_000_000.
                    + (first as f64 - position as f64) / self.sample_rate as f64;
                if !(-1. ..=0.02).contains(&delta) {
                    return Ok(None);
                }
                let first_frame = if delta >= 0. {
                    anchor.checked_add(Duration::from_secs_f64(delta))
                } else {
                    anchor.checked_sub(Duration::from_secs_f64(-delta))
                };
                samples.truncate(count as usize);
                Ok(first_frame.map(|first_frame| CaptureBlock {
                    first_frame,
                    sample_rate: self.sample_rate,
                    samples,
                }))
            }
        }
    }

    impl Drop for RawMicrophone {
        fn drop(&mut self) {
            unsafe {
                AAudioStream_requestStop(self.stream);
                AAudioStream_close(self.stream);
            }
        }
    }
}
