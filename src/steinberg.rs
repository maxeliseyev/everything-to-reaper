//! Import Cubase / Nuendo projects with fixed tempo and per-object time bases.
mod audio;
mod file;
mod midi;

use std::{collections::BTreeSet, fmt::Write as _, path::Path};

use anyhow::{Result, ensure};

use crate::{
    binary::{Binary, find},
    report::{self, Warnings},
    rpp::{self, Audio, Folder, Item, MIDI_PPQ, Project, Source, TrackState},
};
use audio::{AudioPool, Overlaps, Piece};
use file::{Node, Tree};

const TRACKS: &[&str] = &[
    "MAudioTrackEvent",
    "MMidiTrackEvent",
    "MDeviceTrackEvent",
    "MFolderTrack",
];
const PART_OR_TRACK: &[&str] = &[
    "MAudioPartEvent",
    "MAudioTrackEvent",
    "MMidiTrackEvent",
    "MDeviceTrackEvent",
    "MFolderTrack",
];

#[derive(Debug, Default)]
struct Channel {
    raw: Option<f64>,
    vol: Option<f64>,
    pan: f64,
    plugins: Vec<String>,
}

#[derive(Debug)]
struct Track {
    name: String,
    depth: usize,
    mute: bool,
    folder: bool,
    linear: bool,
    chan: Channel,
    events: usize,
    overlap: Overlaps,
    audio: Vec<Piece>,
    midi: Vec<Item>,
}

pub(crate) fn convert(
    raw: Vec<u8>,
    input: &Path,
    dir: &Path,
    output: &Path,
) -> Result<(Project, String)> {
    let tree = Tree::read(raw)?;
    let mut warn = Warnings::default();
    let (bpm, meter) = tempo(&tree, &mut warn)?;
    let spt = 60.0 / bpm / f64::from(MIDI_PPQ);
    let mut pool = AudioPool::new(&tree, dir);
    let tracks = read_tracks(&tree, &mut pool, spt, &mut warn)?;
    let rate = pool.project_rate();
    let markers = markers(&tree, spt, &mut warn)?;
    let project = Project {
        rate,
        bpm,
        meter,
        tempo_map: Vec::new(),
        markers,
        cursor: None,
        tracks: Vec::new(),
    };
    let text = report(
        &project,
        &tracks,
        &pool,
        &warn,
        report::heading(input, output),
    )?;
    let depths: Vec<_> = tracks.iter().skip(1).map(|t| t.depth).chain([0]).collect();
    let tracks = tracks
        .into_iter()
        .zip(depths)
        .map(|(t, next)| {
            let folder = if t.folder && next > t.depth {
                Folder::Start
            } else if next < t.depth {
                Folder::End(t.depth - next)
            } else {
                Folder::None
            };
            let items = t
                .audio
                .into_iter()
                .map(|p| {
                    let (name, path) = pool.file(p.file);
                    let path = path.map_or_else(
                        || {
                            dir.join("Audio").join(if name.is_empty() {
                                "missing.wav"
                            } else {
                                name
                            })
                        },
                        Path::to_owned,
                    );
                    Item {
                        pos: p.pos,
                        len: p.len,
                        name: p.name,
                        mute: Some(p.mute),
                        source: Source::Audio(Audio {
                            path,
                            offset: p.offset,
                            vol: Some(p.volume),
                            fin: p.fin,
                            fout: p.fout,
                            chanmode: None,
                            playback: None,
                        }),
                    }
                })
                .chain(t.midi)
                .collect();
            rpp::Track {
                name: t.name,
                vol: Some(t.chan.vol.unwrap_or(1.0)),
                pan: t.chan.pan,
                state: Some(TrackState {
                    mute: t.mute,
                    folder,
                }),
                items,
            }
        })
        .collect();
    Ok((Project { tracks, ..project }, text))
}

fn tempo(tree: &Tree, warn: &mut Warnings) -> Result<(f64, (u16, u16))> {
    let mut tempo = 120.0;
    let mut meter = (4, 4);
    for n in &tree.nodes {
        if n.class == "MTempoTrackEvent" {
            ensure!(n.end - n.start >= 10, "неполный блок темпа");
            let count = tree.bin.u32(n.start)?;
            let fixed = tree.bin.f32(n.end - 10)?;
            let use_fixed = tree.bin.u16(n.end - 6)?;
            ensure!(
                use_fixed == 1 && fixed > 10.0 && fixed < 400.0,
                "проект использует темповую дорожку: этот случай пока не поддержан"
            );
            tempo = f64::from(fixed);
            if count != 1 {
                warn.add("в проекте есть темповая дорожка, но включён фиксированный темп");
            }
        } else if n.class == "MSignatureTrackEvent" && n.end - n.start >= 12 {
            meter = (tree.bin.u16(n.start + 8)?, tree.bin.u16(n.start + 10)?);
        }
    }
    Ok((
        tempo,
        (
            if meter.0 == 0 { 4 } else { meter.0 },
            if meter.1 == 0 { 4 } else { meter.1 },
        ),
    ))
}

fn list_node<'a>(tree: &'a Tree, node: &Node) -> Option<&'a Node> {
    node.children
        .iter()
        .map(|&id| &tree.nodes[id])
        .find(|n| matches!(n.class.as_str(), "MListNode" | "MTrackList"))
}

fn unit(tree: &Tree, holder: Option<&Node>, spt: f64, warn: &mut Warnings) -> Result<f64> {
    let Some(holder) = holder else {
        return Ok(spt);
    };
    let i = holder.start + 4 + tree.bin.size(holder.start)?;
    let kind = tree.bin.u32(i)?;
    if kind == 1 && tree.bin.f64(i + 4)? == 1.0 {
        return Ok(1.0);
    }
    if kind != 0 {
        warn.add("неизвестный тип временной базы (принят музыкальный)");
    }
    Ok(spt)
}

fn event_times(bin: &Binary, node: &Node) -> Result<(f64, f64, f64)> {
    let pos = bin.f64(node.start + 2)?;
    let len = bin.f64(node.start + 10)?;
    let offset = bin.f64(node.start + 18)?;
    ensure!(
        pos.is_finite() && len.is_finite() && offset.is_finite(),
        "некорректное время события"
    );
    Ok((pos, len, offset))
}

fn channel(tree: &Tree, t: &Node, warn: &mut Warnings) -> Result<Channel> {
    let d = &tree.bin;
    let dev = &d.data[t.start..t.end];
    let mut c = Channel::default();
    if let Some(k) = find(dev, b"\0\0\0\x07Volume\0")
        && let Some(v) = find(&dev[k..(k + 80).min(dev.len())], b"Value\0\x00\x04")
    {
        let raw = d.f64(t.start + k + v + 8)?;
        c.raw = Some(raw);
        c.vol = Some(if raw > 0.0 {
            (raw / 25856.0).powf(2.93)
        } else {
            0.0
        });
    }
    if let Some(k) = find(dev, b"Standard Panner\0")
        && let Some(a) = find(&dev[k..], b"audioComponent")
    {
        let at = t.start + k + a + 23;
        let (x, y) = (d.f32_le(at)?, d.f32_le(at + 4)?);
        if x == y && (0.0..=1.0).contains(&x) {
            c.pan = f64::from(x) * 2.0 - 1.0;
        } else if !(x == 0.0 && y == 1.0) {
            warn.add("нестандартная стереопанорама (оставлена по центру)");
        }
    }
    let mut i = 1;
    while let Some(n) = dev
        .get(i..)
        .and_then(|p| find(p, b"\0\0\0\x0cPlugin Name\0"))
    {
        let name = tree.string(t.start + i + n + 19)?;
        if !name.is_empty() && name != "Standard Panner" {
            c.plugins.push(name);
        }
        i += n + 1;
    }
    Ok(c)
}

fn read_tracks(
    tree: &Tree,
    pool: &mut AudioPool<'_>,
    spt: f64,
    warn: &mut Warnings,
) -> Result<Vec<Track>> {
    let mut depths = vec![0; tree.nodes.len()];
    let mut out = Vec::new();
    for (id, node) in tree
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| TRACKS.contains(&n.class.as_str()))
    {
        let depth = tree.owner(node, TRACKS).map_or(0, |id| depths[id] + 1);
        depths[id] = depth;
        let holder = list_node(tree, node);
        let name = holder
            .map(|h| tree.string(h.start))
            .transpose()?
            .unwrap_or_default();
        let mute = tree.bin.u16(node.start)? & 0x41 != 0;
        let mut t = Track {
            name,
            depth,
            mute,
            folder: node.class == "MFolderTrack",
            linear: false,
            chan: Channel::default(),
            events: 0,
            overlap: Overlaps::default(),
            audio: Vec::new(),
            midi: Vec::new(),
        };
        if !t.folder {
            t.chan = channel(tree, node, warn)?;
            let track_unit = unit(tree, holder, spt, warn)?;
            t.linear = track_unit == 1.0;
            for e in tree
                .inside(id)
                .filter(|e| tree.owner(e, TRACKS) == Some(id))
            {
                if node.class == "MAudioTrackEvent" && e.class == "MAudioEvent" {
                    let part = tree
                        .owner(e, PART_OR_TRACK)
                        .map(|id| &tree.nodes[id])
                        .filter(|n| n.class == "MAudioPartEvent");
                    let pieces = pool.event(e, part, track_unit, spt, warn)?;
                    t.events += usize::from(!pieces.is_empty());
                    t.audio.extend(pieces);
                } else if node.class == "MMidiTrackEvent"
                    && e.class == "MMidiPartEvent"
                    && let Some(part) = midi::part(tree, e, track_unit, spt, warn)?
                {
                    t.midi.push(part);
                }
            }
            (t.audio, t.overlap) = audio::resolve(t.audio);
        }
        out.push(t);
    }
    Ok(out)
}

fn markers(tree: &Tree, spt: f64, warn: &mut Warnings) -> Result<Vec<(f64, String)>> {
    let mut times = Vec::new();
    for n in tree.nodes.iter().filter(|n| n.class == "MMarkerEvent") {
        let Some(id) = tree.owner(n, &["MMarkerTrackEvent", "PAudioClip"]) else {
            continue;
        };
        let track = &tree.nodes[id];
        if track.class != "MMarkerTrackEvent" {
            continue;
        }
        let pos = tree.bin.f64(n.start + 2)? * unit(tree, list_node(tree, track), spt, warn)?;
        if (0.0..36_000.0).contains(&pos) {
            times.push(pos);
        }
    }
    times.sort_by(f64::total_cmp);
    Ok(times
        .into_iter()
        .enumerate()
        .map(|(i, pos)| (pos, format!("Marker {}", i + 1)))
        .collect())
}

fn report(
    project: &Project,
    tracks: &[Track],
    pool: &AudioPool<'_>,
    warn: &Warnings,
    mut text: String,
) -> Result<String> {
    let audio = tracks.iter().flat_map(|t| &t.audio);
    let used: BTreeSet<_> = audio.clone().map(|p| pool.file(p.file).0).collect();
    let missing: BTreeSet<_> = audio
        .clone()
        .filter_map(|p| {
            let (name, path) = pool.file(p.file);
            path.is_none().then_some(name)
        })
        .collect();
    let events: usize = tracks.iter().map(|t| t.events).sum();
    let midi: usize = tracks.iter().map(|t| t.midi.len()).sum();
    let crossfades: usize = tracks.iter().map(|t| t.overlap.crossfade).sum();
    let covered: usize = tracks.iter().map(|t| t.overlap.covered).sum();
    writeln!(
        text,
        "Темп {}, размер {}/{}, частота {} Гц",
        report::bpm(project.bpm),
        project.meter.0,
        project.meter.1,
        project.rate
    )?;
    writeln!(
        text,
        "Дорожек и папок: {}; аудиособытий в оригинале: {events}; аудиоайтемов в REAPER: {}; MIDI-партий: {midi}",
        tracks.len(),
        audio.count()
    )?;
    writeln!(
        text,
        "Используется аудиофайлов: {}; не найдено: {}",
        used.len(),
        missing.len()
    )?;
    writeln!(
        text,
        "Наложения: кроссфейдов сохранено {crossfades}, перекрытых участков обрезано {covered}"
    )?;
    for name in missing {
        writeln!(text, "  НЕ НАЙДЕН: {name}")?;
    }
    let linear = tracks.iter().filter(|t| t.linear).count();
    if linear > 0 {
        writeln!(
            text,
            "Дорожек с линейной временной базой (позиции в секундах): {linear}"
        )?;
    }
    warn.write(&mut text)?;
    text.push_str("\nДорожки (фейдер: значение из оригинала -> дБ приблизительно; плагины только перечислены):\n");
    for t in tracks {
        write!(
            text,
            "{}{}{} | айтемов {}",
            "  ".repeat(t.depth),
            if t.name.is_empty() {
                "(без имени)"
            } else {
                &t.name
            },
            if t.mute { " [mute]" } else { "" },
            t.audio.len() + t.midi.len()
        )?;
        if let Some((raw, vol)) = t.chan.raw.zip(t.chan.vol) {
            let db = if vol == 0.0 {
                String::from("-inf")
            } else {
                format!("{:+.1} дБ", 20.0 * vol.log10())
            };
            write!(text, " | фейдер {raw:.0} -> {db}")?;
        }
        if !t.chan.plugins.is_empty() {
            write!(text, " | плагины: {}", t.chan.plugins.join(", "))?;
        }
        text.push('\n');
    }
    Ok(text)
}
