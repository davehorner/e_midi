//! Score parts and explicit group cues, independent of any network transport.
use crate::portable::Timeline;
use anyhow::{ensure, Result};

#[cfg_attr(
    any(feature = "network", feature = "web-network"),
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Clone, Debug)]
pub struct Group {
    pub name: String,
    pub parts: Vec<u16>,
}
#[cfg_attr(
    any(feature = "network", feature = "web-network"),
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Clone, Debug)]
pub struct Cue {
    pub name: String,
    pub bars: u16,
    pub groups: Vec<usize>,
}
#[cfg_attr(
    any(feature = "network", feature = "web-network"),
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Clone, Debug)]
pub struct Arrangement {
    pub groups: Vec<Group>,
    /// Repeated in score bars until the song ends. These are user-defined cues,
    /// not inferred verse/chorus labels.
    pub cues: Vec<Cue>,
}
impl Arrangement {
    /// Selection 0 means full score; 1.. select an actual part in score.parts.
    pub fn call_response(score: &Timeline, selections: [usize; 2], bars: u16) -> Result<Self> {
        let mut groups = Vec::new();
        for (i, selection) in selections.into_iter().enumerate() {
            let parts = if selection == 0 {
                score.parts.iter().map(|p| p.id).collect()
            } else {
                vec![
                    score
                        .parts
                        .get(selection - 1)
                        .ok_or_else(|| anyhow::anyhow!("Unknown score part"))?
                        .id,
                ]
            };
            groups.push(Group {
                name: format!("Group {}", if i == 0 { "A" } else { "B" }),
                parts,
            });
        }
        let plan = Self {
            groups,
            cues: vec![
                Cue {
                    name: "A call".into(),
                    bars,
                    groups: vec![0],
                },
                Cue {
                    name: "B response".into(),
                    bars,
                    groups: vec![1],
                },
                Cue {
                    name: if selections[0] == selections[1] {
                        "A + B unison"
                    } else {
                        "A + B ensemble"
                    }
                    .into(),
                    bars,
                    groups: vec![0, 1],
                },
            ],
        };
        plan.validate(score)?;
        Ok(plan)
    }
    pub fn validate(&self, score: &Timeline) -> Result<()> {
        #[cfg(any(feature = "network", feature = "web-network"))]
        ensure!(
            serde_json::to_vec(self)?.len() <= 3000,
            "Arrangement exceeds network command budget"
        );
        ensure!(
            !self.groups.is_empty() && self.groups.len() <= 8,
            "Arrangement needs 1–8 groups"
        );
        ensure!(
            !self.cues.is_empty() && self.cues.len() <= 64,
            "Arrangement needs 1–64 cues"
        );
        for g in &self.groups {
            ensure!(
                g.name.len() <= 64 && !g.parts.is_empty() && g.parts.len() <= 64,
                "Invalid group"
            );
            ensure!(
                g.parts
                    .iter()
                    .all(|id| score.parts.iter().any(|p| p.id == *id)),
                "Unknown score part"
            );
        }
        for c in &self.cues {
            ensure!(
                c.bars > 0 && c.name.len() <= 64 && !c.groups.is_empty() && c.groups.len() <= 8,
                "Invalid cue"
            );
            ensure!(
                c.groups.iter().all(|&g| g < self.groups.len()),
                "Unknown cue group"
            );
        }
        Ok(())
    }
    pub fn cue_at(&self, bar: usize) -> &Cue {
        let total: usize = self.cues.iter().map(|c| c.bars as usize).sum();
        let mut offset = bar % total;
        for cue in &self.cues {
            if offset < cue.bars as usize {
                return cue;
            }
            offset -= cue.bars as usize;
        }
        unreachable!("validated nonempty arrangement")
    }
    pub fn gain(&self, group: usize, position: f64, score: &Timeline) -> f32 {
        let bar = score.bar_at(position);
        if !self.cue_at(bar).groups.contains(&group) {
            return 0.;
        }
        let begin = score.bar_starts[bar];
        let end = score
            .bar_starts
            .get(bar + 1)
            .copied()
            .unwrap_or(score.duration as f64);
        let mut gain = 1f64;
        if bar == 0 || !self.cue_at(bar - 1).groups.contains(&group) {
            gain = gain.min((position - begin) / 0.003);
        }
        if bar + 1 == score.bar_starts.len() || !self.cue_at(bar + 1).groups.contains(&group) {
            gain = gain.min((end - position) / 0.003);
        }
        gain.clamp(0., 1.) as f32
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::portable::{embedded_songs, parse_midi};
    #[test]
    fn embedded_joplin_parts_are_real_upper_and_lower_tracks() {
        for song in &embedded_songs()[..3] {
            let s = parse_midi(song.bytes).unwrap();
            assert_eq!(s.parts.len(), 2);
            assert!(s.parts[0].name.starts_with("up:"));
            assert_eq!(s.parts[1].name, "down:");
            assert_eq!(
                s.parts.iter().map(|p| p.note_count).sum::<usize>(),
                s.notes.len()
            );
            assert!(s
                .notes
                .iter()
                .all(|n| s.parts.iter().any(|p| p.id == n.part)));
        }
    }
    #[test]
    fn groups_take_phrases_then_perform_the_same_part_in_unison() {
        let s = parse_midi(embedded_songs()[0].bytes).unwrap();
        let a = Arrangement::call_response(&s, [1, 1], 4).unwrap();
        assert_eq!(a.groups[0].parts, a.groups[1].parts);
        assert_eq!(a.cue_at(0).groups, vec![0]);
        assert_eq!(a.cue_at(4).groups, vec![1]);
        assert_eq!(a.cue_at(8).groups, vec![0, 1]);
        assert_eq!(a.cue_at(12).groups, vec![0]);
        assert_eq!(a.gain(1, s.bar_starts[1] + 0.1, &s), 0.);
        assert_eq!(a.gain(0, s.bar_starts[5] + 0.1, &s), 0.);
        assert_eq!(a.gain(0, s.bar_starts[9] + 0.1, &s), 1.);
        assert_eq!(a.gain(1, s.bar_starts[9] + 0.1, &s), 1.);
    }
    #[test]
    fn different_parts_form_an_ensemble_and_invalid_plans_are_rejected() {
        let s = parse_midi(embedded_songs()[0].bytes).unwrap();
        let a = Arrangement::call_response(&s, [1, 2], 2).unwrap();
        assert_ne!(a.groups[0].parts, a.groups[1].parts);
        assert!(a.cue_at(4).name.contains("ensemble"));
        assert!(Arrangement::call_response(&s, [999, 0], 4).is_err());
        assert!(Arrangement::call_response(&s, [0, 0], 0).is_err());
    }
}
