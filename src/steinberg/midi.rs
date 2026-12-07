//! Convert MIDI part windows and preserve note-off ordering at the same tick.
use anyhow::Result;

use super::{
    event_times,
    file::{Node, Tree},
    tempo::{Base, Clock},
    unit,
};
use crate::{
    report::Warnings,
    rpp::{Item, MidiEvent, Source},
};

pub(super) fn part(
    tree: &Tree,
    event: &Node,
    track_unit: Base,
    clock: &Clock,
    warn: &mut Warnings,
) -> Result<Option<Item>> {
    let Some(part) = tree.child(event, "MMidiPart") else {
        return Ok(None);
    };
    let (start, len, offset) = event_times(&tree.bin, event)?;
    let bin = &tree.bin;
    let head = part.start + 4 + bin.size(part.start)?;
    let count = bin.size(head + 12)?;
    let mut i = part
        .children
        .last()
        .map_or(head + 17, |&id| tree.nodes[id].end);
    let inner = unit(tree, Some(part), warn)?;
    let tick = |v: f64| clock.convert(track_unit, Base::Musical, v);
    let first = tick(start);
    let ticks = tick(start + len) - first;
    // Event positions are in the part's own time base, relative to the window.
    let origin = clock.convert(track_unit, inner, start) - offset;
    let at = |v: f64| clock.convert(inner, Base::Musical, origin + v) - first;
    let mut out = Vec::new();
    for _ in 0..count {
        if i + 18 > part.end {
            warn.add("MIDI: часть событий не распознана");
            break;
        }
        let kind = bin.byte(i)?;
        if !matches!(kind, 0x90 | 0xa0 | 0xb0 | 0xc0 | 0xd0 | 0xe0)
            || (kind == 0x90 && i + 43 > part.end)
        {
            warn.add("MIDI: часть событий не распознана");
            break;
        }
        let event = bin.f64(i + 1)?;
        let t = at(event);
        let d1 = bin.byte(i + 10)? & 127;
        let d2 = bin.byte(i + 11)? & 127;
        if t.is_finite() && t >= -1e-6 && t < ticks {
            if kind == 0x90 {
                let length = at(event + bin.f64(i + 18)?) - t;
                out.push((t, 1, [0x90, d1, d2.max(1)]));
                out.push((
                    (t + length).min(ticks),
                    0,
                    [0x80, d1, bin.byte(i + 42)? & 127],
                ));
            } else {
                out.push((t, 1, [kind, d1, d2]));
            }
        }
        i += if kind == 0x90 { 43 } else { 18 };
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    let events = out
        .into_iter()
        .map(|(tick, _, bytes)| MidiEvent { tick, bytes })
        .collect();
    Ok(Some(Item {
        pos: clock.time(track_unit, start),
        len: clock.time(track_unit, start + len) - clock.time(track_unit, start),
        name: tree.string(part.start)?,
        mute: Some(bin.u16(event.start)? & 1 != 0),
        source: Source::Midi { ticks, events },
    }))
}
