//! Expand groups and resolve playlist fades and overlaps in sample units.
use super::{Entry, Fade, Model, RenderedTrack, SessionInfo, Target, Timeline, seconds};
use crate::report::Warnings;

#[derive(Debug, Clone)]
pub(in crate::protools) struct Piece<'a> {
    pub pos: i64,
    pub len: i64,
    pub offset: i64,
    pub file: usize,
    pub name: &'a str,
    pub flag: bool,
    pub fin: i64,
    pub fout: i64,
    pub finshape: u8,
    pub foutshape: u8,
}

impl Piece<'_> {
    pub fn end(&self) -> i64 {
        self.pos + self.len
    }

    pub fn same_edit(&self, other: &Self) -> bool {
        (
            self.pos,
            self.len,
            self.offset,
            self.file,
            self.flag,
            self.fin,
            self.fout,
        ) == (
            other.pos,
            other.len,
            other.offset,
            other.file,
            other.flag,
            other.fin,
            other.fout,
        )
    }
}

impl Model {
    pub(in crate::protools) fn render(&self, warn: &mut Warnings) -> Timeline<'_> {
        let mut overlaps_trimmed = 0;
        let tracks = self
            .tracks
            .active
            .iter()
            .map(|track| {
                let playlists = track
                    .playlists
                    .iter()
                    .map(|playlist| {
                        let (pieces, trimmed) =
                            resolve_overlaps(self.expand(playlist, 0, false, 0, warn));
                        overlaps_trimmed += trimmed;
                        pieces
                    })
                    .collect();
                RenderedTrack {
                    name: &track.name,
                    playlists,
                }
            })
            .collect();
        let tempo = self
            .tempo
            .iter()
            .map(|&(beat, bpm)| (seconds(beat, &self.tempo), bpm))
            .collect();
        Timeline {
            info: SessionInfo {
                rate: self.rate,
                tempo,
                markers: &self.markers,
                other_tracks: &self.tracks.other,
                alternates: &self.tracks.alternates,
            },
            media_names: self.files.iter().map(|file| file.name.as_str()).collect(),
            tracks,
            overlaps_trimmed,
        }
    }

    fn expand(
        &self,
        entries: &[Entry],
        origin: i64,
        flagged: bool,
        depth: usize,
        warn: &mut Warnings,
    ) -> Vec<Piece<'_>> {
        let mut items = Vec::new();
        let mut fades = Vec::new();
        for e in entries {
            let pos = origin + e.pos;
            let flag = flagged || e.flag;
            match e.target {
                Target::Fade(id) => {
                    if let Some(fade) = self.fades.get(id) {
                        fades.push((pos, fade));
                    }
                }
                Target::Group(id) => {
                    let Some((g, list)) = self
                        .groups
                        .get(id)
                        .and_then(|g| Some((g, g.playlist?)))
                        .filter(|_| depth <= 12)
                    else {
                        warn.add("не удалось развернуть группу клипов");
                        continue;
                    };
                    for mut item in
                        self.expand(&self.inner[list], pos - g.offset, flag, depth + 1, warn)
                    {
                        let a = item.pos.max(pos);
                        let b = item.end().min(pos + g.len);
                        if b <= a {
                            continue;
                        }
                        let cut = a - item.pos;
                        item.fout = (item.fout - (item.end() - b)).max(0);
                        item.fin = (item.fin - cut).max(0);
                        item.offset += cut;
                        item.pos = a;
                        item.len = b - a;
                        items.push(item);
                    }
                }
                Target::Clip(id) => {
                    let Some(clip) = self.clips.get(id) else {
                        warn.add("событие ссылается на неизвестный клип");
                        continue;
                    };
                    if clip.file >= self.files.len() {
                        warn.add("клип ссылается на неизвестный файл");
                        continue;
                    }
                    items.push(Piece {
                        pos,
                        len: clip.len,
                        offset: clip.offset,
                        file: clip.file,
                        name: &clip.name,
                        flag,
                        fin: 0,
                        fout: 0,
                        finshape: 0,
                        foutshape: 0,
                    });
                }
            }
        }
        for (pos, fade) in fades {
            self.apply_fade(&mut items, pos, fade, warn);
        }
        items
    }

    fn apply_fade(&self, items: &mut [Piece<'_>], point: i64, fade: &Fade, warn: &mut Warnings) {
        let start = point - fade.pre;
        let end = start + fade.total;
        let shape = u8::from(fade.kind == 1);
        let mut matched = false;
        for item in items {
            let left = fade.kind != 3 && (item.end() - point).abs() <= 1;
            let right = fade.kind != 2 && (item.pos - point).abs() <= 1;
            if left {
                item.len = (end - item.pos)
                    .min(self.files[item.file].frames - item.offset)
                    .max(0);
                item.fout = item.len.min(fade.total);
                item.foutshape = shape;
            }
            if right {
                let shift = (item.pos - start).min(item.offset);
                item.pos -= shift;
                item.offset -= shift;
                item.len += shift;
                item.fin = item.len.min(end - item.pos);
                item.finshape = shape;
            }
            matched |= left || right;
        }
        if !matched {
            warn.add("фейд без соседнего клипа (пропущен)");
        }
    }
}

fn resolve_overlaps(items: Vec<Piece<'_>>) -> (Vec<Piece<'_>>, usize) {
    let mut cut = 0;
    let mut done: Vec<Piece<'_>> = Vec::new();
    for top in items {
        let mut kept = Vec::new();
        let (s, e) = (top.pos, top.end());
        for mut low in done {
            let (a, b) = (low.pos, low.end());
            let ov = b.min(e) - a.max(s);
            let xf = ov as f64 * 0.9;
            if ov <= 1
                || (a < s && s < b && b <= e && low.fout as f64 >= xf && top.fin as f64 >= xf)
                || (s < a && a < e && e <= b && top.fout as f64 >= xf && low.fin as f64 >= xf)
            {
                kept.push(low);
                continue;
            }
            cut += 1;
            if a < s {
                kept.push(Piece {
                    len: s - a,
                    fout: 0,
                    ..low.clone()
                });
            }
            if b > e {
                low.pos = e;
                low.offset += e - a;
                low.len = b - e;
                low.fin = 0;
                kept.push(low);
            }
        }
        kept.push(top);
        done = kept;
    }
    done.sort_by_key(|i| i.pos);
    (done, cut)
}
