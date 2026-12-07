use std::convert::TryInto;
use std::time::Duration;

extern crate ndk;

use crate::{
    BackendSpecificError, BuildStreamError, PauseStreamError, PlayStreamError, StreamError,
    StreamInstant,
};

pub fn to_stream_instant(duration: Duration) -> StreamInstant {
    StreamInstant::new(
        duration.as_secs().try_into().unwrap(),
        duration.subsec_nanos(),
    )
}

pub fn stream_instant(stream: &ndk::audio::AudioStream) -> StreamInstant {
    let ts = stream
        .timestamp(ndk::audio::Clockid::Monotonic)
        .unwrap_or(ndk::audio::Timestamp {
            frame_position: 0,
            time_nanoseconds: 0,
        });
    to_stream_instant(Duration::from_nanos(ts.time_nanoseconds as u64))
}

// AAudio timestamps are CLOCK_MONOTONIC absolute times, not stream age.
// Project the hardware frame timestamp to the first frame of this callback.
pub fn output_timestamps(
    stream: &ndk::audio::AudioStream,
    fallback: Duration,
) -> crate::OutputStreamTimestamp {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: now is a valid, writable timespec, and CLOCK_MONOTONIC is supported on Android.
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) } != 0 {
        let at = to_stream_instant(fallback);
        return crate::OutputStreamTimestamp {
            callback: at,
            playback: at,
        };
    }
    let callback = Duration::new(now.tv_sec.max(0) as u64, now.tv_nsec.max(0) as u32);
    let rate = stream.sample_rate().max(1) as i128;
    let written = stream.frames_written();
    let queued = (written - stream.frames_read()).max(0) as i128;
    let predicted = stream
        .timestamp(ndk::audio::Clockid::Monotonic)
        .ok()
        .map(|t| {
            t.time_nanoseconds as i128
                + (written as i128 - t.frame_position as i128) * 1_000_000_000 / rate
        });
    let ahead = output_latency_nanos(callback.as_nanos() as i128, predicted, queued, rate);
    crate::OutputStreamTimestamp {
        callback: to_stream_instant(callback),
        playback: to_stream_instant(callback + Duration::from_nanos(ahead as u64)),
    }
}

fn output_latency_nanos(callback: i128, predicted: Option<i128>, queued: i128, rate: i128) -> i128 {
    predicted
        .map(|p| p - callback)
        .filter(|n| (0..=500_000_000).contains(n))
        .unwrap_or(queued.max(0) * 1_000_000_000 / rate.max(1))
        .clamp(0, 500_000_000)
}
#[cfg(test)]
mod timing_tests {
    use super::*;
    #[test]
    fn absolute_hardware_time_produces_only_queue_latency() {
        let boot = 76_000_000_000_000i128;
        assert_eq!(
            output_latency_nanos(boot, Some(boot + 20_000_000), 960, 48000),
            20_000_000
        );
    }
    #[test]
    fn unavailable_or_mismatched_clock_falls_back_to_queued_frames() {
        assert_eq!(output_latency_nanos(1_000, None, 960, 48000), 20_000_000);
        assert_eq!(
            output_latency_nanos(1_000, Some(76_000_000_000_000), 960, 48000),
            20_000_000
        );
        assert_eq!(
            output_latency_nanos(76_000_000_000_000, Some(1_000), 960, 48000),
            20_000_000
        );
        assert_eq!(output_latency_nanos(1_000, None, 48000, 48000), 500_000_000);
    }
}

impl From<ndk::audio::AudioError> for StreamError {
    fn from(error: ndk::audio::AudioError) -> Self {
        use self::ndk::audio::AudioError::*;
        match error {
            Disconnected | Unavailable => Self::DeviceNotAvailable,
            e => (BackendSpecificError {
                description: e.to_string(),
            })
            .into(),
        }
    }
}

impl From<ndk::audio::AudioError> for PlayStreamError {
    fn from(error: ndk::audio::AudioError) -> Self {
        use self::ndk::audio::AudioError::*;
        match error {
            Disconnected | Unavailable => Self::DeviceNotAvailable,
            e => (BackendSpecificError {
                description: e.to_string(),
            })
            .into(),
        }
    }
}

impl From<ndk::audio::AudioError> for PauseStreamError {
    fn from(error: ndk::audio::AudioError) -> Self {
        use self::ndk::audio::AudioError::*;
        match error {
            Disconnected | Unavailable => Self::DeviceNotAvailable,
            e => (BackendSpecificError {
                description: e.to_string(),
            })
            .into(),
        }
    }
}

impl From<ndk::audio::AudioError> for BuildStreamError {
    fn from(error: ndk::audio::AudioError) -> Self {
        use self::ndk::audio::AudioError::*;
        match error {
            Disconnected | Unavailable => Self::DeviceNotAvailable,
            NoFreeHandles => Self::StreamIdOverflow,
            InvalidFormat | InvalidRate => Self::StreamConfigNotSupported,
            IllegalArgument => Self::InvalidArgument,
            e => (BackendSpecificError {
                description: e.to_string(),
            })
            .into(),
        }
    }
}
