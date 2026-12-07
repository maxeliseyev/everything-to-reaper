//! Import Ableton Live sets: the arrangement, or the session scenes if it is empty.
mod clip;
mod media;
mod tempo;
mod xml;

use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
    path::Path,
};

use anyhow::{Context as _, Result, ensure};
use roxmltree::{Document, Node};

use crate::{
    report::{self, Warnings},
    rpp::{self, Folder, Item, Project, TrackState},
};
use clip::Span;
use media::Samples;
use tempo::TempoMap;
use xml::{at, attr, flag, list, or, required, text};

const ARRANGED_AUDIO: &str = "DeviceChain/MainSequencer/Sample/ArrangerAutomation/Events";
const ARRANGED_MIDI: &str = "DeviceChain/MainSequencer/ClipTimeable/ArrangerAutomation/Events";
const SLOTS: &str = "DeviceChain/MainSequencer/ClipSlotList";

#[derive(Debug)]
struct Track<'a, 'i> {
    node: Node<'a, 'i>,
    name: String,
    depth: usize,
    group: bool,
    mute: bool,
    vol: f64,
    pan: f64,
    items: Vec<Item>,
}

#[derive(Debug, Default)]
struct Counts {
    audio_clips: usize,
    midi_clips: usize,
    session_clips: usize,
}

pub(crate) fn convert(
    raw: &[u8],
    input: &Path,
    dir: &Path,
    output: &Path,
) -> Result<(Project, String)> {
    let source = xml::unpack(raw)?;
    let document = Document::parse(&source).context("повреждённый XML проекта Ableton")?;
    let root = document.root_element();
    ensure!(root.has_tag_name("Ableton"), "это не проект Ableton Live");
    let set = at(root, "LiveSet").context("в файле нет LiveSet (это не .als проект)")?;
    let creator = root.attribute("Creator").unwrap_or("неизвестная версия");
    let mut warn = Warnings::default();
    let minor = root.attribute("MinorVersion").unwrap_or_default();
    if !["11.", "12."].iter().any(|v| minor.starts_with(v)) {
        warn.add("версия Live, на которой импорт не проверялся");
    }

    // Live 12 renamed the master track.
    let master = at(set, "MainTrack")
        .or_else(|| at(set, "MasterTrack"))
        .context("нет мастер-дорожки")?;
    let (tempo, meter) = song_timing(master, &mut warn)?;
    let mut tracks = read_tracks(set)?;
    let mut samples = Samples::new(dir);
    let mut rates = BTreeMap::<u32, usize>::new();
    let mut counts = Counts::default();
    let mut markers = Vec::new();

    let arranged: usize = tracks
        .iter()
        .map(|t| list(t.node, ARRANGED_AUDIO).len() + list(t.node, ARRANGED_MIDI).len())
        .sum();
    let slots: Vec<Vec<Option<Node<'_, '_>>>> = tracks.iter().map(|t| session(t.node)).collect();
    counts.session_clips = slots.iter().flatten().flatten().count();
    let from_session = arranged == 0 && counts.session_clips > 0;

    // (track, clip, place on the timeline)
    let mut placed: Vec<(usize, Node<'_, '_>, Span)> = Vec::new();
    if from_session {
        let scenes = list(set, "Scenes");
        let rows = slots.iter().map(Vec::len).max().unwrap_or(0);
        let bar = f64::from(meter.0) * 4.0 / f64::from(meter.1);
        let mut cursor = 0.0;
        for row in 0..rows {
            let clips: Vec<_> = slots
                .iter()
                .enumerate()
                .filter_map(|(i, s)| Some((i, (*s.get(row)?)?)))
                .collect();
            if clips.is_empty() {
                continue;
            }
            let mut lengths = Vec::new();
            for &(_, node) in &clips {
                let (length, looped) = clip::own_length(node)?;
                let warped = node.has_tag_name("MidiClip") || flag(node, "IsWarped") == Some(true);
                let beats = if warped {
                    length
                } else {
                    length * tempo.initial() / 60.0
                };
                lengths.push((beats, looped));
            }
            let longest = lengths.iter().map(|l| l.0).fold(0.0, f64::max);
            let scene = ((longest / bar - 1e-6).ceil() * bar).max(bar);
            let title = scenes
                .get(row)
                .and_then(|s| text(*s, "Name"))
                .filter(|n| !n.is_empty())
                .map_or_else(|| format!("Scene {}", row + 1), str::to_owned);
            markers.push((tempo.seconds(cursor), title));
            for ((index, node), (beats, looped)) in clips.into_iter().zip(lengths) {
                let length = if looped { scene } else { beats };
                let span = Span {
                    start: cursor,
                    end: cursor + length,
                };
                placed.push((index, node, span));
            }
            cursor += scene;
        }
    } else {
        for (index, track) in tracks.iter().enumerate() {
            for path in [ARRANGED_AUDIO, ARRANGED_MIDI] {
                for node in list(track.node, path) {
                    placed.push((index, node, clip::span(node)?));
                }
            }
        }
        for locator in list(set, "Locators/Locators") {
            markers.push((
                tempo.seconds(required(locator, "Time")?),
                text(locator, "Name").unwrap_or_default().to_owned(),
            ));
        }
        markers.sort_by(|a, b| a.0.total_cmp(&b.0));
    }

    for (index, node, span) in placed {
        let track = &mut tracks[index];
        let label = || {
            format!(
                "клип «{}» на дорожке «{}»",
                text(node, "Name").unwrap_or_default(),
                track.name
            )
        };
        if node.has_tag_name("AudioClip") {
            let Some(found) = samples.resolve(node) else {
                warn.add("аудиоклип без ссылки на файл (пропущен)");
                continue;
            };
            let rate = or(node, "SampleRef/DefaultSampleRate", 0.0)?;
            if (8000.0..=768_000.0).contains(&rate) {
                *rates.entry(rate as u32).or_default() += 1;
            }
            let items = clip::audio(node, span, &found.path, &tempo, &mut warn)
                .with_context(label)?;
            counts.audio_clips += 1;
            track.items.extend(items);
        } else if node.has_tag_name("MidiClip") {
            if at(node, "Envelopes/Envelopes").is_some_and(|e| e.children().any(|c| c.is_element())) {
                warn.add("огибающие внутри MIDI-клипов не перенесены");
            }
            if let Some(item) = clip::midi(node, span, &tempo).with_context(label)? {
                counts.midi_clips += 1;
                track.items.push(item);
            }
        }
    }
    for track in &mut tracks {
        track.items.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    }

    check_unsupported(&tracks, &mut warn);
    if from_session {
        warn.add("аранжировка пуста: сцены Session выложены по очереди, с маркерами");
    } else if counts.session_clips > 0 {
        warn.add("клипы Session View не перенесены (перенесена аранжировка)");
    }
    if samples.used.values().any(|f| f.by_name) {
        for _ in samples.used.values().filter(|f| f.by_name) {
            warn.add("сэмплы, найденные только по имени файла (проверьте)");
        }
    }

    let rate = rates
        .iter()
        .max_by_key(|(_, count)| **count)
        .map_or(44_100, |(rate, _)| *rate);
    let project = Project {
        rate,
        bpm: tempo.initial(),
        meter,
        tempo_map: tempo.envelope(),
        meters: Vec::new(),
        markers,
        cursor: None,
        tracks: Vec::new(),
    };
    let text = report(
        creator,
        &project,
        &tracks,
        &samples,
        &counts,
        &warn,
        report::heading(input, output),
    )?;
    let depths: Vec<_> = tracks.iter().skip(1).map(|t| t.depth).chain([0]).collect();
    let tracks = tracks
        .into_iter()
        .zip(depths)
        .map(|(t, next)| {
            let folder = if t.group && next > t.depth {
                Folder::Start
            } else if next < t.depth {
                Folder::End(t.depth - next)
            } else {
                Folder::None
            };
            rpp::Track {
                name: t.name,
                vol: Some(t.vol),
                pan: t.pan,
                state: Some(TrackState {
                    mute: t.mute,
                    folder,
                }),
                items: t.items,
            }
        })
        .collect();
    Ok((Project { tracks, ..project }, text))
}

fn song_timing(master: Node<'_, '_>, warn: &mut Warnings) -> Result<(TempoMap, (u16, u16))> {
    let tempo = at(master, "DeviceChain/Mixer/Tempo").context("нет темпа проекта")?;
    let signature = at(master, "DeviceChain/Mixer/TimeSignature");
    let envelope = |parameter: Option<Node<'_, '_>>| -> Result<Vec<(f64, f64)>> {
        let Some(id) = parameter
            .and_then(|p| at(p, "AutomationTarget"))
            .and_then(|t| t.attribute("Id"))
        else {
            return Ok(Vec::new());
        };
        list(master, "AutomationEnvelopes/Envelopes")
            .into_iter()
            .filter(|e| text(*e, "EnvelopeTarget/PointeeId") == Some(id))
            .flat_map(|e| list(e, "Automation/Events"))
            .map(|e| Ok((attr(e, "Time")?, attr(e, "Value")?)))
            .collect()
    };
    let events = envelope(Some(tempo))?;
    let map = TempoMap::new(required(tempo, "Manual")?, &events)?;
    if map.changes() > 0 {
        warn.add("темп меняется (плавные участки переданы ступенями по 1/16)");
    }
    let signatures = envelope(signature)?;
    let code = signatures
        .iter()
        .rev()
        .find(|e| e.0 <= 0.0)
        .map(|e| e.1)
        .or(signature.map(|s| required(s, "Manual")).transpose()?)
        .unwrap_or(201.0);
    if signatures.iter().any(|e| e.0 > 0.0 && e.1 != code) {
        warn.add("смены размера не перенесены (взят начальный)");
    }
    Ok((map, meter(code)))
}

/// Live encodes a signature as `numerator - 1 + 99 * log2(denominator)`.
fn meter(code: f64) -> (u16, u16) {
    let code = if (0.0..594.0).contains(&code) {
        code as u16
    } else {
        201
    };
    (code % 99 + 1, 1 << (code / 99))
}

fn read_tracks<'a, 'i>(set: Node<'a, 'i>) -> Result<Vec<Track<'a, 'i>>> {
    let mut depths = HashMap::<&str, usize>::new();
    list(set, "Tracks")
        .into_iter()
        .map(|node| {
            let depth = text(node, "TrackGroupId")
                .and_then(|id| depths.get(id))
                .map_or(0, |d| d + 1);
            let group = node.has_tag_name("GroupTrack");
            if group && let Some(id) = node.attribute("Id") {
                depths.insert(id, depth);
            }
            let mixer = at(node, "DeviceChain/Mixer").context("у дорожки нет микшера")?;
            Ok(Track {
                node,
                name: text(node, "Name/EffectiveName")
                    .unwrap_or_default()
                    .to_owned(),
                depth,
                group,
                mute: flag(mixer, "Speaker/Manual") == Some(false),
                vol: or(mixer, "Volume/Manual", 1.0)?,
                pan: or(mixer, "Pan/Manual", 0.0)?.clamp(-1.0, 1.0),
                items: Vec::new(),
            })
        })
        .collect()
}

/// Session clips by scene row. Group tracks only hold placeholders.
fn session<'a, 'i>(track: Node<'a, 'i>) -> Vec<Option<Node<'a, 'i>>> {
    list(track, SLOTS)
        .into_iter()
        .map(|slot| list(slot, "ClipSlot/Value").first().copied())
        .collect()
}

fn check_unsupported(tracks: &[Track<'_, '_>], warn: &mut Warnings) {
    for track in tracks {
        if flag(track.node, "Freeze") == Some(true) {
            warn.add("замороженные дорожки (перенесены исходные клипы, не заморозка)");
        }
        if list(track.node, "TakeLanes/TakeLanes").iter().any(|lane| {
            lane.descendants()
                .any(|n| n.has_tag_name("AudioClip") || n.has_tag_name("MidiClip"))
        }) {
            warn.add("дорожки с тейк-лейнами (перенесена только основная)");
        }
        if track.node.has_tag_name("ReturnTrack") {
            warn.add("возвраты перенесены пустыми дорожками, без посылов");
        }
        // Every parameter has a one-point default; more means real automation.
        if list(track.node, "AutomationEnvelopes/Envelopes")
            .iter()
            .any(|e| list(*e, "Automation/Events").len() > 1)
        {
            warn.add("дорожки с автоматизацией (не перенесена)");
        }
    }
}

fn devices(track: Node<'_, '_>) -> Vec<String> {
    list(track, "DeviceChain/DeviceChain/Devices")
        .into_iter()
        .map(|device| {
            list(device, "PluginDesc")
                .first()
                .and_then(|info| text(*info, "PlugName").or_else(|| text(*info, "Name")))
                .unwrap_or(device.tag_name().name())
                .to_owned()
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn report(
    creator: &str,
    project: &Project,
    tracks: &[Track<'_, '_>],
    samples: &Samples<'_>,
    counts: &Counts,
    warn: &Warnings,
    mut out: String,
) -> Result<String> {
    writeln!(out, "Создан в: {creator}")?;
    writeln!(
        out,
        "Темп {}, размер {}/{}, частота {} Гц",
        report::bpm(project.bpm),
        project.meter.0,
        project.meter.1,
        project.rate
    )?;
    writeln!(
        out,
        "Дорожек и групп: {}; аудиоклипов: {}; MIDI-клипов: {}; айтемов в REAPER: {}; клипов Session в оригинале: {}",
        tracks.len(),
        counts.audio_clips,
        counts.midi_clips,
        tracks.iter().map(|t| t.items.len()).sum::<usize>(),
        counts.session_clips
    )?;
    let missing: Vec<_> = samples.used.values().filter(|f| f.missing).collect();
    writeln!(
        out,
        "Используется аудиофайлов: {}; не найдено: {}",
        samples.used.len(),
        missing.len()
    )?;
    for found in missing {
        writeln!(out, "  НЕ НАЙДЕН: {}", found.path.display())?;
    }
    warn.write(&mut out)?;
    out.push_str("\nДорожки (плагины и устройства только перечислены):\n");
    for t in tracks {
        write!(
            out,
            "{}{}{} | айтемов {}",
            "  ".repeat(t.depth),
            t.name,
            if t.mute { " [mute]" } else { "" },
            t.items.len()
        )?;
        if t.vol > 0.0 {
            write!(out, " | фейдер {:+.1} дБ", 20.0 * t.vol.log10())?;
        } else {
            out.push_str(" | фейдер -inf");
        }
        let plugins = devices(t.node);
        if !plugins.is_empty() {
            write!(out, " | плагины: {}", plugins.join(", "))?;
        }
        out.push('\n');
    }
    Ok(out)
}
