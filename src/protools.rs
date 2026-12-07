//! Import Pro Tools audio playlists, tempo, and memory locations.
mod model;

use std::{
    collections::BTreeSet,
    fmt::Write as _,
    path::{Path, PathBuf},
};

use anyhow::Result;

use crate::{
    media::{self, MediaIndex},
    report::{self, Warnings},
    rpp::{self, Audio, Item, Project, Source},
};
use model::{Piece, SessionInfo, Timeline};

#[derive(Debug)]
struct Lane<'a> {
    name: String,
    pan: f64,
    side: Option<usize>,
    items: Vec<Piece<'a>>,
}

#[derive(Debug)]
struct Media<'a> {
    name: &'a str,
    found: Option<PathBuf>,
    stereo: bool,
}

pub(crate) fn convert(
    raw: Vec<u8>,
    input: &Path,
    dir: &Path,
    output: &Path,
) -> Result<(Project, String)> {
    let mut warn = Warnings::default();
    let model = model::read(raw, &mut warn)?;
    let Timeline {
        info,
        media_names,
        tracks,
        overlaps_trimmed,
    } = model.render(&mut warn);
    let track_count = tracks.len();
    let index = MediaIndex::new(dir);
    let mut files: Vec<_> = media_names
        .into_iter()
        .map(|name| Media {
            name,
            found: index.protools(name).map(Path::to_owned),
            stereo: false,
        })
        .collect();
    let mut checked = BTreeSet::new();
    let mut lanes = Vec::new();
    for track in tracks {
        let playlists = track.playlists;
        for it in playlists.iter().flatten() {
            if checked.insert(it.file) {
                let file = &mut files[it.file];
                if let Some(path) = &file.found {
                    file.stereo = media::channels(path)? == 2;
                }
            }
        }
        let merged = match playlists.as_slice() {
            [l, r] => {
                l.len() == r.len()
                    && l.iter()
                        .zip(r)
                        .all(|(l, r)| l.same_edit(r) && files[l.file].stereo)
            }
            [_] => true,
            _ => false,
        };
        if merged {
            if let Some(items) = playlists.into_iter().next() {
                lanes.push(Lane {
                    name: track.name.to_owned(),
                    pan: 0.0,
                    side: None,
                    items,
                });
            }
        } else {
            let pair = playlists.len() == 2;
            for (i, items) in playlists.into_iter().enumerate() {
                let suffix = if pair {
                    String::from(if i == 0 { "L" } else { "R" })
                } else {
                    (i + 1).to_string()
                };
                let pan = if pair {
                    if i == 0 { -1.0 } else { 1.0 }
                } else {
                    0.0
                };
                lanes.push(Lane {
                    name: format!("{} {suffix}", track.name),
                    pan,
                    side: (i < 2).then_some(i),
                    items,
                });
            }
        }
    }

    let text = report(
        &info,
        track_count,
        &lanes,
        &files,
        overlaps_trimmed,
        &warn,
        report::heading(input, output),
    )?;
    let rate = f64::from(info.rate);
    let cursor = lanes
        .iter()
        .flat_map(|t| t.items.iter().map(|i| i.pos))
        .min()
        .map(|i| i as f64 / rate);
    let tracks = lanes
        .into_iter()
        .map(|lane| rpp::Track {
            name: lane.name,
            vol: None,
            pan: lane.pan,
            state: None,
            items: lane
                .items
                .into_iter()
                .map(|i| {
                    let file = &files[i.file];
                    let path = file
                        .found
                        .clone()
                        .unwrap_or_else(|| dir.join("Audio Files").join(file.name));
                    let name = i.name;
                    Item {
                        pos: i.pos as f64 / rate,
                        len: i.len as f64 / rate,
                        name: if i.flag {
                            format!("{name} [флаг]")
                        } else {
                            name.to_owned()
                        },
                        mute: None,
                        source: Source::Audio(Audio {
                            path,
                            offset: i.offset as f64 / rate,
                            vol: None,
                            fin: rpp::Fade {
                                len: i.fin as f64 / rate,
                                shape: i.finshape,
                            },
                            fout: rpp::Fade {
                                len: i.fout as f64 / rate,
                                shape: i.foutshape,
                            },
                            chanmode: lane.side.filter(|_| file.stereo).map(|n| 3 + n),
                            playback: None,
                        }),
                    }
                })
                .collect(),
        })
        .collect();
    let bpm = info.tempo[0].1;
    let tempo_map = if info.tempo.len() > 1 {
        info.tempo
    } else {
        Vec::new()
    };
    Ok((
        Project {
            rate: info.rate,
            bpm,
            meter: (4, 4),
            tempo_map,
            meters: Vec::new(),
            markers: info.markers.to_vec(),
            cursor,
            tracks,
        },
        text,
    ))
}

fn clock(samples: i64, rate: u32) -> String {
    let time = samples / i64::from(rate);
    format!("{}:{:02}", time.div_euclid(60), time.rem_euclid(60))
}

fn report(
    info: &SessionInfo<'_>,
    track_count: usize,
    lanes: &[Lane<'_>],
    files: &[Media<'_>],
    cuts: usize,
    warn: &Warnings,
    mut text: String,
) -> Result<String> {
    let items = lanes.iter().flat_map(|t| &t.items);
    let used: BTreeSet<_> = items
        .clone()
        .map(|i| (files[i.file].name, &files[i.file].found))
        .collect();
    let missing: Vec<_> = used
        .iter()
        .filter_map(|(name, path)| path.is_none().then_some(*name))
        .collect();
    let tempo = info
        .tempo
        .iter()
        .map(|&(_, b)| report::bpm(b))
        .collect::<Vec<_>>()
        .join(", затем ");
    writeln!(
        text,
        "Частота {} Гц; темп {tempo}; маркеров: {}",
        info.rate,
        info.markers.len()
    )?;
    writeln!(
        text,
        "Дорожек Pro Tools: {}, дорожек в REAPER: {}; аудиоайтемов: {}",
        track_count,
        lanes.len(),
        items.count()
    )?;
    writeln!(
        text,
        "Используется аудиофайлов: {}; не найдено: {}",
        used.len(),
        missing.len()
    )?;
    writeln!(text, "Наложений внутри плейлиста обрезано: {cuts}")?;
    for name in missing {
        writeln!(text, "  НЕ НАЙДЕН: {name}")?;
    }
    let flags: Vec<_> = lanes
        .iter()
        .filter_map(|t| {
            let count = t.items.iter().filter(|i| i.flag).count();
            (count > 0).then(|| format!("{}: {count}", t.name))
        })
        .collect();
    if !flags.is_empty() {
        text.push_str("Клипы с неразгаданным признаком (возможно, мьют клипа; оставлены звучащими, в имени \"[флаг]\"):\n");
        writeln!(text, "  {}", flags.join(", "))?;
    }
    warn.write(&mut text)?;
    text.push_str("\nНе переносится: фейдеры, панорама монодорожек, мьюты и соло, плагины, посылы,\nавтоматизация, MIDI. Размер принят 4/4. Форма фейдов приближённая.\n\nДорожки (айтемов; диапазон на таймлайне):\n");
    for lane in lanes {
        write!(text, "{} | {}", lane.name, lane.items.len())?;
        if let Some((start, end)) = lane
            .items
            .iter()
            .map(|i| i.pos)
            .min()
            .zip(lane.items.iter().map(Piece::end).max())
        {
            write!(
                text,
                "; {} - {}",
                clock(start, info.rate),
                clock(end, info.rate)
            )?;
        }
        text.push('\n');
    }
    if !info.other_tracks.is_empty() {
        writeln!(
            text,
            "\nНе аудиодорожки (не перенесены): {}",
            info.other_tracks.join(", ")
        )?;
    }
    if !info.alternates.is_empty() {
        writeln!(
            text,
            "\nНеактивные плейлисты (не перенесены):\n  {}",
            info.alternates.join(", ")
        )?;
    }
    Ok(text)
}
