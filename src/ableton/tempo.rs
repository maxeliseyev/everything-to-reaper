//! Beats to seconds. Tempo ramps become short constant steps, so that the
//! positions written here and REAPER's own tempo map agree exactly.
use anyhow::{Result, ensure};

const STEP: f64 = 0.25;

#[derive(Debug)]
pub(super) struct TempoMap {
    /// (beat, second, BPM), starting at beat zero.
    points: Vec<(f64, f64, f64)>,
}

impl TempoMap {
    /// `events` are automation points (beat, BPM) in file order, linear between them.
    pub fn new(fixed: f64, events: &[(f64, f64)]) -> Result<Self> {
        let valid = |bpm: f64| (10.0..=999.0).contains(&bpm);
        ensure!(
            valid(fixed) && events.iter().all(|e| valid(e.1) && e.0 < 1_000_000.0),
            "некорректный темп"
        );
        // Everything before the song start only defines the initial tempo.
        let start = events
            .iter()
            .rev()
            .find(|e| e.0 <= 0.0)
            .map_or(events.first().map_or(fixed, |e| e.1), |e| e.1);
        let mut changes = vec![(0.0, start)];
        let mut last = (0.0, start);
        for &(beat, bpm) in events.iter().filter(|e| e.0 > 0.0) {
            if (bpm - last.1).abs() > 1e-9 && beat > last.0 {
                // A ramp: sample the middle of each step.
                let count = ((beat - last.0) / STEP).ceil().min(100_000.0) as usize;
                let width = (beat - last.0) / count as f64;
                for i in 0..count {
                    let mid = (i as f64 + 0.5) / count as f64;
                    changes.push((last.0 + i as f64 * width, last.1 + (bpm - last.1) * mid));
                }
            }
            changes.push((beat, bpm));
            last = (beat, bpm);
        }
        let mut points: Vec<(f64, f64, f64)> = Vec::new();
        for (beat, bpm) in changes {
            match points.last().copied() {
                Some(p) if beat - p.0 < 1e-9 => {
                    if let Some(p) = points.last_mut() {
                        p.2 = bpm;
                    }
                }
                Some(p) if (p.2 - bpm).abs() < 1e-9 => {}
                Some(p) => points.push((beat, p.1 + (beat - p.0) * 60.0 / p.2, bpm)),
                None => points.push((0.0, 0.0, bpm)),
            }
        }
        Ok(Self { points })
    }

    pub fn seconds(&self, beat: f64) -> f64 {
        let i = self.points.partition_point(|p| p.0 <= beat).max(1) - 1;
        let (b, s, bpm) = self.points[i];
        s + (beat - b) * 60.0 / bpm
    }

    pub fn initial(&self) -> f64 {
        self.points[0].2
    }

    pub fn changes(&self) -> usize {
        self.points.len() - 1
    }

    /// Beats strictly inside a range at which the tempo changes.
    pub fn breaks(&self, from: f64, to: f64) -> impl Iterator<Item = f64> {
        let first = self.points.partition_point(|p| p.0 <= from + 1e-9);
        self.points[first..]
            .iter()
            .map(|p| p.0)
            .take_while(move |&b| b < to - 1e-9)
    }

    /// Points for the REAPER tempo envelope, empty for a constant tempo.
    pub fn envelope(&self) -> Vec<(f64, f64)> {
        if self.changes() == 0 {
            return Vec::new();
        }
        self.points.iter().map(|p| (p.1, p.2)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_jump_and_ramp() -> Result<()> {
        let fixed = TempoMap::new(120.0, &[(-63_072_000.0, 120.0)])?;
        assert!((fixed.seconds(8.0) - 4.0).abs() < 1e-12);
        assert!(fixed.envelope().is_empty());
        let jump = TempoMap::new(120.0, &[(-63_072_000.0, 120.0), (4.0, 120.0), (4.0, 60.0)])?;
        assert!((jump.seconds(6.0) - 4.0).abs() < 1e-12);
        let ramp = TempoMap::new(60.0, &[(-63_072_000.0, 60.0), (0.0, 60.0), (60.0, 120.0)])?;
        // The exact duration of a linear ramp in beats is 60 * ln 2 seconds.
        assert!((ramp.seconds(60.0) - 60.0 * std::f64::consts::LN_2).abs() < 1e-3);
        Ok(())
    }
}
