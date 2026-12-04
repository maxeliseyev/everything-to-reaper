//! Arrangement of one clip: loop passes, warping, and MIDI notes.
use anyhow::{Result, bail, ensure};
use roxmltree::Node;

use super::{
    tempo::TempoMap,
    xml::{at, attr, flag, list, or, required, text},
};
use crate::{
    report::Warnings,
    rpp::{Audio, Fade, Item, MIDI_PPQ, MidiEvent, Playback, Source},
};

const EPS: f64 = 1e-7;
const MAX_PASSES: usize = 20_000;
const REPITCH: &str = "3";

/// Where a clip sits on the timeline (beats) and which content it plays.
#[derive(Debug, Clone, Copy)]
pub(super) struct Span {
    pub start: f64,
    pub end: f64,
}

#[derive(Debug, Clone, Copy)]
struct Looping {
    on: bool,
    start: f64,
    end: f64,
    relative: f64,
}

fn looping(clip: Node<'_, '_>) -> Result<Looping> {
    Ok(Looping {
        on: flag(clip, "Loop/LoopOn").unwrap_or(false),
        start: required(clip, "Loop/LoopStart")?,
        end: required(clip, "Loop/LoopEnd")?,
        relative: or(clip, "Loop/StartRelative", 0.0)?,
    })
}

pub(super) fn span(clip: Node<'_, '_>) -> Result<Span> {
    let start = required(clip, "CurrentStart")?;
    let end = required(clip, "CurrentEnd")?;
    ensure!(
        (-1_000_000.0..1_000_000.0).contains(&start) && (start..1_000_000.0).contains(&end),
        "некорректные границы клипа"
    );
    Ok(Span { start, end })
}

/// Length of one pass of a session clip, in its content units (beats when warped).
pub(super) fn own_length(clip: Node<'_, '_>) -> Result<(f64, bool)> {
    let l = looping(clip)?;
    Ok(((l.end - l.start).max(0.0), l.on))
}

/// Split `[from, to)` into passes of (timeline position, length, content position).
fn passes(from: f64, to: f64, l: Looping) -> Result<Vec<(f64, f64, f64)>> {
    let mut out = Vec::new();
    let (mut time, mut content) = (from, l.start + l.relative);
    while to - time > EPS {
        let mut length = to - time;
        if l.on {
            ensure!(l.end - l.start > EPS, "пустой цикл клипа");
            if l.end - content <= EPS {
                content = l.start;
            }
            length = length.min(l.end - content);
        }
        out.push((time, length, content));
        ensure!(out.len() <= MAX_PASSES, "слишком много повторов цикла");
        time += length;
        content += length;
    }
    Ok(out)
}

/// Piecewise linear map from content beats to source seconds.
#[derive(Debug)]
struct Warp(Vec<(f64, f64)>);

impl Warp {
    fn read(clip: Node<'_, '_>) -> Result<Self> {
        let mut markers = list(clip, "WarpMarkers")
            .into_iter()
            .map(|m| Ok((attr(m, "BeatTime")?, attr(m, "SecTime")?)))
            .collect::<Result<Vec<_>>>()?;
        markers.sort_by(|a, b| a.0.total_cmp(&b.0));
        markers.dedup_by(|b, a| b.0 - a.0 < 1e-9);
        ensure!(
            markers.len() >= 2 && markers.windows(2).all(|w| w[1].1 > w[0].1),
            "некорректные варп-маркеры"
        );
        Ok(Self(markers))
    }

    fn source(&self, beat: f64) -> f64 {
        let i = self
            .0
            .partition_point(|m| m.0 <= beat)
            .clamp(1, self.0.len() - 1);
        let (a, b) = (self.0[i - 1], self.0[i]);
        a.1 + (beat - a.0) * (b.1 - a.1) / (b.0 - a.0)
    }
}

/// Item offset and playback for one warped pass starting at timeline beat `time`.
fn warped(
    warp: &Warp,
    tempo: &TempoMap,
    (time, length, content): (f64, f64, f64),
    preserve_pitch: bool,
    semitones: f64,
) -> (f64, Playback) {
    let mut beats = vec![content, content + length];
    beats.extend(
        warp.0
            .iter()
            .map(|m| m.0)
            .filter(|&b| b > content + EPS && b < content + length - EPS),
    );
    beats.extend(
        tempo
            .breaks(time, time + length)
            .map(|b| content + (b - time)),
    );
    beats.sort_by(f64::total_cmp);
    beats.dedup_by(|b, a| *b - *a < EPS);
    let origin = tempo.seconds(time);
    let points: Vec<_> = beats
        .iter()
        .map(|&b| (tempo.seconds(time + b - content) - origin, warp.source(b)))
        .collect();
    let slope = |w: &[(f64, f64)]| (w[1].1 - w[0].1) / (w[1].0 - w[0].0);
    let first = slope(&points[..2]);
    // Ableton stores markers rounded; ignore differences far below audibility.
    let constant = points
        .windows(2)
        .all(|w| (slope(w) / first - 1.0).abs() < 1e-5);
    let (offset, rate, markers) = if constant {
        let last = points[points.len() - 1];
        let rate = (last.1 - points[0].1) / last.0;
        (points[0].1, rate, Vec::new())
    } else {
        (0.0, 1.0, points)
    };
    let rate = if (rate - 1.0).abs() < 1e-7 { 1.0 } else { rate };
    (
        offset,
        Playback {
            rate,
            preserve_pitch,
            semitones,
            markers,
        },
    )
}

pub(super) fn audio(
    clip: Node<'_, '_>,
    span: Span,
    path: &std::path::Path,
    tempo: &TempoMap,
    warn: &mut Warnings,
) -> Result<Vec<Item>> {
    let name = text(clip, "Name").unwrap_or_default();
    let l = looping(clip)?;
    let is_warped = flag(clip, "IsWarped").unwrap_or(false);
    let semitones = or(clip, "PitchCoarse", 0.0)? + or(clip, "PitchFine", 0.0)? / 100.0;
    let volume = or(clip, "SampleVolume", 1.0)?;
    let muted = flag(clip, "Disabled").unwrap_or(false);
    let fades = flag(clip, "Fade").unwrap_or(false);
    let fade_in = if fades {
        or(clip, "Fades/FadeInLength", 0.0)?
    } else {
        0.0
    };
    let fade_out = if fades {
        or(clip, "Fades/FadeOutLength", 0.0)?
    } else {
        0.0
    };

    let mut pieces = Vec::new();
    if is_warped {
        let warp = Warp::read(clip)?;
        let repitch = text(clip, "WarpMode") == Some(REPITCH);
        for pass in passes(span.start, span.end, l)? {
            let pos = tempo.seconds(pass.0);
            let len = tempo.seconds(pass.0 + pass.1) - pos;
            let shift = if repitch { 0.0 } else { semitones };
            let (offset, play) = warped(&warp, tempo, pass, !repitch, shift);
            if !play.markers.is_empty() {
                warn.add("клипы с неравномерным варпом (перенесены маркерами растяжения)");
            }
            pieces.push((pos, len, offset, play));
        }
    } else {
        // Without warping the loop is measured in source seconds and pitch changes speed.
        let rate = (semitones / 12.0).exp2();
        let from = tempo.seconds(span.start);
        let length = (tempo.seconds(span.end) - from) * rate;
        for (time, len, offset) in passes(0.0, length, l)? {
            let play = Playback {
                rate,
                preserve_pitch: false,
                semitones: 0.0,
                markers: Vec::new(),
            };
            pieces.push((from + time / rate, len / rate, offset, play));
        }
    }

    // Warped clips keep fade lengths in beats, others in seconds.
    let fade_seconds = |length: f64, from_end: bool| {
        if !is_warped {
            length
        } else if from_end {
            tempo.seconds(span.end) - tempo.seconds(span.end - length)
        } else {
            tempo.seconds(span.start + length) - tempo.seconds(span.start)
        }
    };
    let count = pieces.len();
    Ok(pieces
        .into_iter()
        .enumerate()
        .map(|(i, (pos, len, offset, play))| {
            let fade = |wanted: bool, amount: f64, from_end: bool| Fade {
                len: if wanted && amount > 0.0 {
                    fade_seconds(amount, from_end).min(len)
                } else {
                    0.0
                },
                shape: 0,
            };
            let plain = play.rate == 1.0 && play.semitones == 0.0 && play.markers.is_empty();
            Item {
                pos,
                len,
                name: name.to_owned(),
                mute: Some(muted),
                source: Source::Audio(Audio {
                    path: path.to_owned(),
                    offset,
                    vol: Some(volume),
                    fin: fade(i == 0, fade_in, false),
                    fout: fade(i + 1 == count, fade_out, true),
                    chanmode: None,
                    playback: (!plain).then_some(play),
                }),
            }
        })
        .collect())
}

/// A MIDI clip becomes one item with its loop written out.
pub(super) fn midi(clip: Node<'_, '_>, span: Span, tempo: &TempoMap) -> Result<Option<Item>> {
    let mut notes = Vec::new();
    for key in list(clip, "Notes/KeyTracks") {
        let pitch = required(key, "MidiKey")?;
        ensure!((0.0..128.0).contains(&pitch), "некорректная нота");
        for note in at(key, "Notes").into_iter().flat_map(|n| n.children()) {
            if !note.has_tag_name("MidiNoteEvent") || note.attribute("IsEnabled") == Some("false") {
                continue;
            }
            let velocity = attr(note, "Velocity")?.round().clamp(1.0, 127.0) as u8;
            notes.push((
                attr(note, "Time")?,
                attr(note, "Duration")?,
                pitch as u8,
                velocity,
            ));
        }
    }
    if span.end - span.start <= EPS {
        return Ok(None);
    }
    let ppq = f64::from(MIDI_PPQ);
    let mut events = Vec::new();
    let passes = passes(span.start, span.end, looping(clip)?)?;
    if passes.len().saturating_mul(notes.len()) > 1_000_000 {
        bail!("слишком много MIDI-нот в зацикленном клипе");
    }
    for (time, length, content) in passes {
        for &(start, duration, pitch, velocity) in &notes {
            if start < content - EPS || start >= content + length - EPS {
                continue;
            }
            let on = time - span.start + (start - content).max(0.0);
            let off = on + duration.min(content + length - start);
            let on = (on * ppq).round();
            let off = (off * ppq).round().max(on + 1.0);
            events.push(MidiEvent {
                tick: on,
                bytes: [0x90, pitch, velocity],
            });
            events.push(MidiEvent {
                tick: off,
                bytes: [0x80, pitch, 0],
            });
        }
    }
    // At equal times release before striking again.
    events.sort_by(|a, b| a.tick.total_cmp(&b.tick).then(a.bytes[0].cmp(&b.bytes[0])));
    let pos = tempo.seconds(span.start);
    Ok(Some(Item {
        pos,
        len: tempo.seconds(span.end) - pos,
        name: text(clip, "Name").unwrap_or_default().to_owned(),
        mute: Some(flag(clip, "Disabled").unwrap_or(false)),
        source: Source::Midi {
            ticks: (span.end - span.start) * ppq,
            events,
        },
    }))
}
