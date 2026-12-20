//! Latest-value control path independent of the UI checkpoint timer.
use crate::session::{ApplicationCue, ApplicationSnapshot};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Instant,
};
type Listener = Arc<dyn Fn(&str, f64) -> bool + Send + Sync>;
#[derive(Default)]
struct Inner {
    inputs: VecDeque<(String, String, Instant)>,
    votes_locally: bool,
    application_ready: Option<(u32, Instant)>,
    pending: Option<(u64, String, Instant)>,
    listener: Option<(u64, Listener)>,
    samples: VecDeque<(Instant, f64)>,
}
#[derive(Default, Clone)]
pub struct LiveControls(Arc<Mutex<Inner>>);
impl std::fmt::Debug for LiveControls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LiveControls")
    }
}
impl LiveControls {
    pub(super) fn input(&self, node: String, data: String) {
        let mut inner = self.0.lock().unwrap();
        if data.len() <= 128 && inner.inputs.len() < 64 {
            inner.inputs.push_back((node, data, Instant::now()));
        }
    }
    pub fn take_input(&self) -> Option<(String, String)> {
        let mut inner = self.0.lock().unwrap();
        while let Some((node, data, at)) = inner.inputs.pop_front() {
            if at.elapsed().as_millis() < 400 {
                return Some((node, data));
            }
        }
        None
    }

    /// Acknowledge the currently prepared application transition. Refresh
    /// while it remains playable; old acknowledgements expire automatically.
    pub fn acknowledge(&self, token: Option<u32>) {
        let mut inner = self.0.lock().unwrap();
        inner.votes_locally = true;
        inner.application_ready = token.map(|id| (id, Instant::now()));
    }
    pub(crate) fn votes_locally(&self) -> bool {
        self.0.lock().unwrap().votes_locally
    }
    pub(crate) fn acknowledged(&self) -> Option<u32> {
        self.0
            .lock()
            .unwrap()
            .application_ready
            .filter(|(_, at)| at.elapsed().as_secs_f32() < 2.)
            .map(|(id, _)| id)
    }
    /// Replace the unsent update. Include enough history to tolerate coalescing.
    pub fn publish(&self, revision: u64, data: String) {
        if data.len() <= 3000
            && data
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+/=_-".contains(&b))
        {
            self.0.lock().unwrap().pending = Some((revision, data, Instant::now()));
        }
    }
    /// The session thread calls this before UI polling. Return false to leave
    /// normal checkpoint processing in place. Never call back into the session.
    pub fn listen(&self, revision: u64, listener: Listener) {
        self.0.lock().unwrap().listener = Some((revision, listener));
    }
    pub(super) fn take(
        &self,
        cue: Option<ApplicationCue>,
        now: f64,
    ) -> Option<ApplicationSnapshot> {
        let (rev, data, created) = self.0.lock().unwrap().pending.take()?;
        let at = now - created.elapsed().as_secs_f64() * 1000.;
        let cue = cue?;
        (rev == cue.revision && at >= cue.at).then_some(ApplicationSnapshot { at, data })
    }
    pub(crate) fn receive(
        &self,
        latest: Option<ApplicationCue>,
        cue: ApplicationCue,
        s: Option<&ApplicationSnapshot>,
        now: f64,
    ) -> bool {
        let Some(s) = s else { return false };
        if !latest.is_some_and(|c| {
            c.revision == cue.revision && c.schema == cue.schema && c.value == cue.value
        }) || !cue.at.is_finite()
            || s.at < cue.at
            || s.data.len() > 3000
            || !s.at.is_finite()
            || s.at > now + 500.
        {
            return false;
        }
        let Some((rev, callback)) = self.0.lock().unwrap().listener.clone() else {
            return false;
        };
        let age = (now - s.at).max(0.);
        if rev != cue.revision || !callback(&s.data, age) {
            return false;
        }
        let mut inner = self.0.lock().unwrap();
        if inner.samples.len() >= 32 {
            inner.samples.pop_front();
        }
        inner.samples.push_back((Instant::now(), age.min(1000.)));
        true
    }
    /// 90th percentile over recent deliveries, including scheduling jitter.
    pub(crate) fn delivery_ms(&self) -> Option<f64> {
        let mut inner = self.0.lock().unwrap();
        inner.samples.retain(|(at, _)| at.elapsed().as_secs() < 30);
        let mut values: Vec<_> = inner.samples.iter().map(|(_, ms)| *ms).collect();
        values.sort_by(f64::total_cmp);
        values
            .get((values.len() * 9).div_ceil(10).saturating_sub(1))
            .copied()
    }
}
