//! Tempo track, signature track and the two time bases of Cubase / Nuendo.
//!
//! Musical positions are ticks (480 per quarter note). The tempo track stores
//! one 22-byte record per point: seconds per quarter (f32), the point's time in
//! seconds (f64), its position in ticks (f64) and a two-byte point type. The
//! record list is followed by the fixed tempo (f32) and the "use fixed tempo"
//! switch (u16).
use anyhow::{Result, ensure};

use super::file::{Node, Tree};
use crate::{report::Warnings, rpp::MIDI_PPQ};

const RECORD: usize = 22;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Base {
    /// Positions in seconds.
    Linear,
    /// Positions in ticks.
    Musical,
}

/// Ticks to seconds for a stepped tempo map.
#[derive(Debug)]
pub(super) struct Clock {
    /// (tick, second, seconds per tick, BPM), the first at tick zero.
    points: Vec<(f64, f64, f64, f64)>,
}

impl Clock {
    fn new(changes: &[(f64, f64)]) -> Self {
        let mut points: Vec<(f64, f64, f64, f64)> = Vec::new();
        for &(tick, bpm) in changes {
            let spt = 60.0 / bpm / f64::from(MIDI_PPQ);
            match points.last_mut() {
                None => points.push((0.0, 0.0, spt, bpm)),
                Some(p) if tick - p.0 < 1e-6 => (p.2, p.3) = (spt, bpm),
                Some(p) if p.3 == bpm => {}
                Some(&mut p) => points.push((tick, p.1 + (tick - p.0) * p.2, spt, bpm)),
            }
        }
        Self { points }
    }

    pub fn initial(&self) -> f64 {
        self.points[0].3
    }

    pub fn changes(&self) -> usize {
        self.points.len() - 1
    }

    fn seconds(&self, tick: f64) -> f64 {
        let i = self.points.partition_point(|p| p.0 <= tick).max(1) - 1;
        let (t, s, spt, _) = self.points[i];
        // For the first segment this is exactly `tick * spt`, as before tempo maps.
        if i == 0 {
            tick * spt
        } else {
            s + (tick - t) * spt
        }
    }

    fn ticks(&self, seconds: f64) -> f64 {
        let i = self.points.partition_point(|p| p.1 <= seconds).max(1) - 1;
        let (t, s, spt, _) = self.points[i];
        if i == 0 {
            seconds / spt
        } else {
            t + (seconds - s) / spt
        }
    }

    /// A position in the given time base, in seconds.
    pub fn time(&self, base: Base, value: f64) -> f64 {
        match base {
            Base::Linear => value,
            Base::Musical => self.seconds(value),
        }
    }

    /// The same moment expressed in another time base.
    pub fn convert(&self, from: Base, to: Base, value: f64) -> f64 {
        match (from, to) {
            (Base::Linear, Base::Musical) => self.ticks(value),
            (Base::Musical, Base::Linear) => self.seconds(value),
            _ => value,
        }
    }

    /// Points for the REAPER tempo envelope, empty for a constant tempo.
    pub fn envelope(&self) -> Vec<(f64, f64)> {
        if self.changes() == 0 {
            return Vec::new();
        }
        self.points.iter().map(|p| (p.1, p.3)).collect()
    }
}

#[derive(Debug)]
pub(super) struct Tempo {
    pub clock: Clock,
    /// The first meter, then changes as (tick, meter).
    pub meter: (u16, u16),
    pub meters: Vec<(f64, (u16, u16))>,
}

/// The file keeps seconds per quarter as f32: 75 BPM reads back as 74.9999989.
fn tidy(bpm: f64) -> f64 {
    let rounded = (bpm * 1000.0).round() / 1000.0;
    if (rounded - bpm).abs() < 1e-4 {
        rounded
    } else {
        bpm
    }
}

fn valid(bpm: f64) -> bool {
    bpm.is_finite() && (10.0..=999.0).contains(&bpm)
}

pub(super) fn read(tree: &Tree, warn: &mut Warnings) -> Result<Tempo> {
    let mut changes = vec![(0.0, 120.0)];
    let mut meter = (4, 4);
    let mut meters = Vec::new();
    for n in &tree.nodes {
        if n.class == "MTempoTrackEvent" {
            changes = tempo_track(tree, n, warn)?;
        } else if n.class == "MSignatureTrackEvent" && n.end - n.start >= 12 {
            (meter, meters) = signatures(tree, n, warn)?;
        }
    }
    Ok(Tempo {
        clock: Clock::new(&changes),
        meter,
        meters,
    })
}

fn tempo_track(tree: &Tree, n: &Node, warn: &mut Warnings) -> Result<Vec<(f64, f64)>> {
    let bin = &tree.bin;
    ensure!(n.end - n.start >= 10, "неполный блок темпа");
    // Projects that already imported correctly keep exactly the same reading.
    let fixed = f64::from(bin.f32(n.end - 10)?);
    if bin.u16(n.end - 6)? == 1 && fixed > 10.0 && fixed < 400.0 {
        if bin.u32(n.start)? != 1 {
            warn.add("в проекте есть темповая дорожка, но включён фиксированный темп");
        }
        return Ok(vec![(0.0, fixed)]);
    }
    let count = bin.size(n.start)?;
    let tail = n.start + 4 + RECORD * count;
    ensure!(
        count > 0 && count < 100_000 && tail + 6 <= n.end,
        "не удалось прочитать темповую дорожку"
    );
    let fixed = f64::from(bin.f32(tail)?);
    match bin.u16(tail + 4)? {
        1 if valid(fixed) => return Ok(vec![(0.0, fixed)]),
        0 => {}
        _ => anyhow::bail!("не удалось прочитать темповую дорожку"),
    }
    let mut points = Vec::with_capacity(count);
    let mut ramps = false;
    let mut drift = false;
    let mut last: Option<(f64, f64, f64)> = None;
    for i in 0..count {
        let at = n.start + 4 + RECORD * i;
        let seconds_per_quarter = f64::from(bin.f32(at)?);
        let time = bin.f64(at + 4)?;
        let tick = bin.f64(at + 12)?;
        ramps |= bin.u16(at + 20)? != 0;
        let bpm = tidy(60.0 / seconds_per_quarter);
        ensure!(
            valid(bpm) && tick.is_finite() && tick >= 0.0 && time.is_finite(),
            "некорректная точка темпа"
        );
        ensure!(
            last.is_none_or(|l| tick >= l.0),
            "точки темпа идут не по порядку"
        );
        // The stored time of each point must follow from the steps before it.
        if let Some((t, s, b)) = last {
            drift |= (s + (tick - t) / f64::from(MIDI_PPQ) * 60.0 / b - time).abs() > 0.001;
        }
        last = Some((tick, time, bpm));
        points.push((tick, bpm));
    }
    if ramps || drift {
        warn.add("плавные изменения темпа заменены ступенями (позиции могут немного сдвинуться)");
    }
    Ok(points)
}

type Meters = ((u16, u16), Vec<(f64, (u16, u16))>);

fn signatures(tree: &Tree, n: &Node, warn: &mut Warnings) -> Result<Meters> {
    let bin = &tree.bin;
    let fix = |(a, b): (u16, u16)| (if a == 0 { 4 } else { a }, if b == 0 { 4 } else { b });
    // The first record, read as it always was.
    let first = fix((bin.u16(n.start + 8)?, bin.u16(n.start + 10)?));
    let count = bin.size(n.start)?;
    let mut changes = Vec::new();
    if count > 1 && count < 10_000 && n.start + 4 + 16 * count <= n.end {
        let mut current = first;
        for i in 1..count {
            let at = n.start + 4 + 16 * i;
            let tick = f64::from(bin.u32(at)?);
            let (num, den) = (bin.u16(at + 4)?, bin.u16(at + 6)?);
            if !(1..=64).contains(&num) || !matches!(den, 1 | 2 | 4 | 8 | 16 | 32 | 64) {
                warn.add("смена размера не распознана (пропущена)");
                continue;
            }
            if (num, den) != current {
                changes.push((tick, (num, den)));
                current = (num, den);
            }
        }
    }
    Ok((first, changes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stepped_map_round_trips() {
        let clock = Clock::new(&[(0.0, 75.0), (59_520.0, 100.0), (176_640.0, 95.0)]);
        assert!((clock.seconds(59_520.0) - 99.2).abs() < 1e-9);
        assert!((clock.seconds(176_640.0) - 245.6).abs() < 1e-9);
        assert!((clock.ticks(clock.seconds(100_000.0)) - 100_000.0).abs() < 1e-6);
        assert_eq!(clock.envelope().len(), 3);
        let constant = Clock::new(&[(0.0, 105.0), (83_520.0, 105.0)]);
        assert_eq!(constant.changes(), 0);
        assert!(constant.envelope().is_empty());
    }
}
