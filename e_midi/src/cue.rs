//! Short local notifications, independent of the shared musical transport.
use crate::portable::{parse_midi, PlaybackNote, SONGS};
pub(crate) fn coin_notes() -> Vec<PlaybackNote> {
    parse_midi(SONGS[4].bytes)
        .map(|t| t.notes)
        .unwrap_or_default()
}
#[cfg(all(feature = "audio", not(target_family = "wasm")))]
pub(crate) struct Cue {
    notes: Vec<PlaybackNote>,
    position: f64,
    end: f64,
}
#[cfg(all(feature = "audio", not(target_family = "wasm")))]
impl Cue {
    pub fn coin() -> Self {
        let notes = coin_notes();
        let end = notes
            .iter()
            .map(|n| (n.start + n.duration) as f64 + 0.15)
            .fold(0., f64::max);
        Self {
            notes,
            position: 0.,
            end,
        }
    }
    pub fn sample(&mut self, rate: f64) -> Option<f32> {
        if self.position > self.end {
            return None;
        }
        let mut sum = 0.;
        for note in &self.notes {
            let age = (self.position - note.start as f64) as f32;
            if age < 0. || age > note.duration + 0.15 {
                continue;
            }
            let hz = 440. * 2f32.powf((note.key as f32 - 69.) / 12.);
            let wave = 1. - 4. * ((age * hz).fract() - 0.5).abs();
            let envelope =
                (age / 0.004).min(1.) * (1. - ((age - note.duration) / 0.15).clamp(0., 1.)).powi(2);
            sum += wave * envelope * 0.07 * (note.velocity as f32 / 127.).powf(1.5);
        }
        self.position += 1. / rate;
        Some(sum)
    }
}
