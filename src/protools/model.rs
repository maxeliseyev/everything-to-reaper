//! Block fields and active playlists. All edit positions are signed sample counts.
use std::collections::HashSet;

use anyhow::{Result, ensure};

use super::file::{Block, Session};
use crate::{binary::find, report::Warnings};

const ZERO: i64 = 0xe8d4a51000;
const TICKS: f64 = 960_000.0;

#[derive(Debug)]
pub(super) struct File {
    pub name: String,
    pub frames: i64,
}

#[derive(Debug)]
pub(super) struct Clip {
    pub name: String,
    pub offset: i64,
    pub len: i64,
    pub file: usize,
}

#[derive(Debug)]
pub(super) struct Fade {
    pub pre: i64,
    pub total: i64,
    pub kind: u8,
}

#[derive(Debug)]
struct GroupRef {
    offset: i64,
    len: i64,
    set: usize,
    channel: usize,
}

#[derive(Debug)]
pub(super) struct Group {
    pub offset: i64,
    pub len: i64,
    pub playlist: Option<usize>,
}

#[derive(Debug)]
pub(super) enum Target {
    Clip(usize),
    Fade(usize),
    Group(usize),
}

#[derive(Debug)]
pub(super) struct Entry {
    pub flag: bool,
    pub target: Target,
    pub pos: i64,
}

#[derive(Debug)]
pub(super) struct Track {
    pub name: String,
    pub playlists: Vec<Vec<Entry>>,
}

#[derive(Debug)]
pub(super) struct Model {
    pub rate: u32,
    pub files: Vec<File>,
    pub clips: Vec<Clip>,
    pub fades: Vec<Fade>,
    pub groups: Vec<Group>,
    pub inner: Vec<Vec<Entry>>,
    pub tracks: Vec<Track>,
    pub alternates: Vec<String>,
    pub other_tracks: Vec<String>,
    pub tempo: Vec<(f64, f64)>,
    pub markers: Vec<(f64, String)>,
}

impl Model {
    pub fn read(raw: Vec<u8>, warn: &mut Warnings) -> Result<Self> {
        let s = Session::read(raw)?;
        let rate = s.bin.u32(s.first(0x1028)?.body + 4)?;
        ensure!(rate > 0, "некорректная частота дискретизации: {rate}");
        let files = s.audio_files(warn)?;
        let clips = s.clips()?;
        let fades = s.fades()?;
        let (groups, inner) = s.groups()?;
        let tracks = s.tracks()?;
        let tempo = s.tempo()?;
        let markers = s.markers(&tempo)?;
        Ok(Self {
            rate,
            files,
            clips,
            fades,
            groups,
            inner,
            tracks: tracks.active,
            alternates: tracks.alternates,
            other_tracks: tracks.other,
            tempo,
            markers,
        })
    }
}

#[derive(Debug, Default)]
struct Tracks {
    active: Vec<Track>,
    alternates: Vec<String>,
    other: Vec<String>,
}

impl Session {
    fn audio_files(&self, warn: &mut Warnings) -> Result<Vec<File>> {
        let Some(wl) = self.children(&self.blocks[0], 0x1004).next() else {
            return Ok(Vec::new());
        };
        let count = self.bin.size(wl.body + 2)?;
        let names = self.child(wl, 0x103a)?;
        let mut at = names.body + 11;
        let mut found = Vec::new();
        while at + 4 < names.end && found.len() < count {
            let (name, end) = self.string(at)?;
            let kind = self.bin.bytes(end, 4)?;
            at = end + 9;
            if kind != [0; 4] || name.contains('.') {
                found.push(name);
            }
        }
        let frames = self
            .blocks
            .iter()
            .filter(|b| b.kind == 0x1001)
            .map(|b| {
                self.bin
                    .u64(b.body + 8)
                    .map(|n| i64::try_from(n).unwrap_or(i64::MAX))
            })
            .collect::<Result<Vec<_>>>()?;
        if frames.len() != found.len() {
            warn.add("список аудиофайлов прочитан неполностью");
        }
        Ok(found
            .into_iter()
            .enumerate()
            .map(|(i, name)| File {
                name,
                frames: frames.get(i).copied().unwrap_or_default(),
            })
            .collect())
    }

    fn offset_length(&self, at: usize) -> Result<(i64, i64)> {
        let off = usize::from(self.bin.byte(at + 1)? >> 4);
        let len = usize::from(self.bin.byte(at + 2)? >> 4);
        Ok((
            self.bin.sample(at + 5, off)?,
            self.bin.sample(at + 5 + off, len)?,
        ))
    }

    fn clips(&self) -> Result<Vec<Clip>> {
        self.list(0x262a, 0x2629)
            .map(|r| {
                let k = self.child(r, 0x2628)?;
                let (name, at) = self.string(k.body + 2)?;
                let (offset, len) = self.offset_length(at)?;
                Ok(Clip {
                    name,
                    offset,
                    len,
                    file: self.bin.size(k.end)?,
                })
            })
            .collect()
    }

    fn fades(&self) -> Result<Vec<Fade>> {
        self.list(0x2630, 0x262f)
            .map(|b| {
                let at = b.body + 7;
                let widths = self.bin.byte(at)?;
                let first = usize::from(widths & 15);
                let second = usize::from(widths >> 4);
                Ok(Fade {
                    pre: self.bin.sample(at + 3, first)?,
                    total: self.bin.sample(at + 3 + first, second)?,
                    kind: self.bin.byte(at + 3 + first + second)?,
                })
            })
            .collect()
    }

    fn playlist(&self, p: &Block, origin: i64) -> Result<Vec<Entry>> {
        self.children(p, 0x1050)
            .map(|e| {
                let k = self.child(e, 0x104f)?;
                let id = self.bin.size(k.body + 4)?;
                let target = if self.bin.byte(e.end - 1)? == 1 {
                    Target::Fade(id)
                } else if self.bin.byte(k.body + 20)? == 1 {
                    Target::Group(id)
                } else {
                    Target::Clip(id)
                };
                Ok(Entry {
                    flag: self.bin.u16(k.body + 2)? != 0,
                    target,
                    pos: self.bin.sample(k.body + 9, 5)? - origin,
                })
            })
            .collect()
    }

    fn groups(&self) -> Result<(Vec<Group>, Vec<Vec<Entry>>)> {
        let refs = self
            .list(0x262c, 0x262b)
            .map(|g| {
                let k = self.child(g, 0x2628)?;
                let (_, at) = self.string(k.body + 2)?;
                let (off, len) = self.offset_length(at)?;
                let small = |at| -> Result<usize> {
                    Ok(usize::from(u16::from_le_bytes(
                        self.bin.bytes(at, 2)?.try_into()?,
                    )))
                };
                Ok(GroupRef {
                    offset: off - ZERO,
                    len,
                    set: small(k.end + 1)?,
                    channel: small(k.end + 5)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        if refs.is_empty() {
            return Ok((Vec::new(), Vec::new()));
        }
        let sets = self
            .children(self.first(0x2424)?, 0x2423)
            .map(|b| self.bin.size(b.body + 2))
            .collect::<Result<Vec<_>>>()?;
        let layouts = self
            .children(self.first(0x2426)?, 0x2425)
            .map(|b| {
                let n = self.bin.size(b.body + 2)?;
                (0..n)
                    .map(|i| self.bin.size(b.body + 7 + 5 * i))
                    .collect::<Result<Vec<_>>>()
            })
            .collect::<Result<Vec<_>>>()?;
        let holder = self.child(self.first(0x2428)?, 0x1054)?;
        let inner = self
            .children(holder, 0x1052)
            .map(|b| self.playlist(b, ZERO))
            .collect::<Result<Vec<_>>>()?;
        let groups = refs
            .into_iter()
            .map(|g| {
                let playlist = sets
                    .get(g.set)
                    .and_then(|&i| layouts.get(i))
                    .and_then(|layout| layout.get(g.channel))
                    .copied()
                    .filter(|&i| i < inner.len());
                Group {
                    offset: g.offset,
                    len: g.len,
                    playlist,
                }
            })
            .collect();
        Ok((groups, inner))
    }

    fn tracks(&self) -> Result<Tracks> {
        let mut tracks = Tracks::default();
        let mut listed = Vec::new();
        let mut seen = HashSet::new();
        for t in self.list(0x2519, 0x251a) {
            if !seen.insert(&self.bin.data[t.start..t.end]) {
                break;
            }
            let (name, _) = self.string(t.body + 4)?;
            if self.bin.u16(t.body + 2)? == 0 {
                listed.push(name);
            } else {
                tracks.other.push(name);
            }
        }
        let defs = self
            .list(0x1015, 0x1014)
            .map(|t| {
                let (name, at) = self.string(t.body + 2)?;
                Ok((name, self.bin.size(at + 1)?))
            })
            .collect::<Result<Vec<_>>>()?;
        ensure!(
            listed
                .iter()
                .eq(defs.iter().take(listed.len()).map(|(n, _)| n)),
            "список дорожек сессии устроен иначе, чем ожидалось"
        );
        let mut lists = self.list(0x1054, 0x1052);
        // 'take' would move the iterator; by_ref preserves position for the next track.
        for (i, (name, channels)) in defs.into_iter().enumerate() {
            let lanes = lists.by_ref().take(channels);
            if i < listed.len() {
                tracks.active.push(Track {
                    name,
                    playlists: lanes.map(|p| self.playlist(p, 0)).collect::<Result<_>>()?,
                });
            } else if lanes
                .map(|p| self.children(p, 0x1050).count())
                .sum::<usize>()
                != 0
                && !tracks.alternates.contains(&name)
            {
                tracks.alternates.push(name);
            }
        }
        Ok(tracks)
    }

    fn tempo(&self) -> Result<Vec<(f64, f64)>> {
        let mut out = Vec::new();
        if let Ok(b) = self.first(0x2028) {
            let mut i = b.start;
            while let Some(at) = find(&self.bin.data[i..b.end], b"TMS") {
                let p = i + at + 19;
                let ticks = self.bin.sample(p, 5)? - ZERO;
                let bpm = self.bin.f64_le(p + 10)?;
                let beat = f64::from(self.bin.u32(p + 18)?);
                if ticks >= 0 && (20.0..=400.0).contains(&bpm) && beat > 0.0 && beat <= 4.0 * TICKS
                {
                    out.push((ticks as f64 / TICKS, bpm * beat / TICKS));
                }
                i += at + 3;
            }
        }
        out.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        if out.is_empty() {
            out.push((0.0, 120.0));
        }
        Ok(out)
    }

    fn markers(&self, tempo: &[(f64, f64)]) -> Result<Vec<(f64, String)>> {
        let mut out = Vec::new();
        if let Ok(holder) = self.first(0x2030) {
            for c in self.children(holder, 0x2077) {
                let j = c.start + 15;
                let n = self.bin.size(j)?;
                if n >= 256 {
                    continue;
                }
                let ticks = self.bin.sample(j + 4 + n, 5)? - ZERO;
                if (0..100_000_000_000).contains(&ticks) {
                    out.push((seconds(ticks as f64 / TICKS, tempo), self.string(j)?.0));
                }
            }
        }
        out.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        Ok(out)
    }
}

pub(super) fn seconds(beat: f64, tempo: &[(f64, f64)]) -> f64 {
    let Some((&(mut base, mut bpm), rest)) = tempo.split_first() else {
        return 0.0;
    };
    let mut time = 0.0;
    for &(next, next_bpm) in rest {
        if beat <= next {
            break;
        }
        time += (next - base) * 60.0 / bpm;
        (base, bpm) = (next, next_bpm);
    }
    time + (beat - base) * 60.0 / bpm
}
