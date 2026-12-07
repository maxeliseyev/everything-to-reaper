//! Resolve offline edit segments and convert audio events into timeline pieces.
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use anyhow::{Result, ensure};

use super::{
    file::{Node, Tree},
    tempo::{Base, Clock},
    unit,
};
use crate::{binary::find, media::MediaIndex, report::Warnings, rpp::Fade};

#[derive(Debug)]
struct File {
    name: String,
    path: Option<PathBuf>,
    rate: f32,
    frames: u64,
}

#[derive(Debug, Default)]
struct Clip {
    name: String,
    segments: Vec<Segment>,
    rate: f64,
}

#[derive(Debug)]
struct Segment {
    pos: u64,
    len: u64,
    file_pos: u64,
    file: usize,
}

#[derive(Debug, Clone)]
pub(super) struct Piece {
    pub file: usize,
    pub name: String,
    pub pos: f64,
    pub len: f64,
    pub offset: f64,
    pub volume: f64,
    pub mute: bool,
    pub fin: Fade,
    pub fout: Fade,
}

impl Piece {
    fn end(&self) -> f64 {
        self.pos + self.len
    }
}

#[derive(Debug, Default)]
pub(super) struct Overlaps {
    pub crossfade: usize,
    pub covered: usize,
}

#[derive(Debug, Default)]
struct Files {
    records: Vec<File>,
    refs: HashMap<usize, usize>,
}

#[derive(Debug)]
pub(super) struct AudioPool<'a> {
    tree: &'a Tree,
    dir: &'a Path,
    refs: HashMap<usize, &'a Node>,
    clips: HashMap<usize, Clip>,
    files: Option<Files>,
}

impl<'a> AudioPool<'a> {
    pub fn new(tree: &'a Tree, dir: &'a Path) -> Self {
        let refs = tree
            .nodes
            .iter()
            .filter(|n| n.class == "PAudioClip")
            .map(|n| (n.start - 4 - tree.start, n))
            .collect();
        Self {
            tree,
            dir,
            refs,
            clips: HashMap::new(),
            files: None,
        }
    }

    pub fn project_rate(&self) -> u32 {
        let mut frequencies: Vec<(f32, usize)> = Vec::new();
        for f in self
            .files
            .iter()
            .flat_map(|files| &files.records)
            .filter(|f| f.rate > 0.0 && f.rate.is_finite())
        {
            if let Some((_, count)) = frequencies.iter_mut().find(|(rate, _)| *rate == f.rate) {
                *count += 1;
            } else {
                frequencies.push((f.rate, 1));
            }
        }
        frequencies
            .into_iter()
            .rev()
            .max_by_key(|&(_, count)| count)
            .map_or(48_000, |(rate, _)| rate as u32)
    }

    pub fn file(&self, id: usize) -> (&str, Option<&Path>) {
        let f = &self
            .files
            .as_ref()
            .expect("a segment always references a loaded file table")
            .records[id];
        (&f.name, f.path.as_deref())
    }

    fn read_files(&self) -> Result<Files> {
        let index = MediaIndex::new(self.dir);
        let mut files = Files::default();
        for n in self.tree.nodes.iter().filter(|n| n.class == "AudioFile") {
            let Some(path_node) = self.tree.child(n, "FNPath").or_else(|| {
                let clip = self.tree.owner(n, &["PAudioClip"])?;
                self.tree.child(&self.tree.nodes[clip], "FNPath")
            }) else {
                continue;
            };
            files
                .refs
                .insert(n.start - 4 - self.tree.start, files.records.len());
            files.records.push(self.file_info(n, path_node, &index)?);
        }
        Ok(files)
    }

    fn file_info(&self, n: &Node, file: &Node, index: &MediaIndex) -> Result<File> {
        let name = self.tree.string(file.start)?;
        let d = &self.tree.bin;
        let folder = d.data[file.start..file.end]
            .split(|&b| b == 0)
            .find_map(|piece| {
                let i = find(piece, b":\\")?;
                (i > 0).then(|| String::from_utf8_lossy(&piece[i - 1..]).into_owned())
            });
        let folder = folder
            .as_deref()
            .and_then(|win| win.rsplit(['\\', '/']).find(|p| !p.is_empty()))
            .unwrap_or("audio")
            .to_lowercase();
        Ok(File {
            path: index.steinberg(&name, &folder).map(Path::to_owned),
            name,
            rate: d.f32(n.start + 14)?,
            frames: d.u64(n.start)?,
        })
    }

    fn read_clip(&mut self, clip: &Node, warn: &mut Warnings) -> Result<()> {
        if self.clips.contains_key(&clip.start) {
            return Ok(());
        }
        let mut info = Clip {
            name: self.tree.string(clip.start)?,
            ..Clip::default()
        };
        if let Some(cluster) = self.tree.child(clip, "AudioCluster") {
            let d = &self.tree.bin;
            for seg in self.tree.children(cluster, "AClusterSegment") {
                if self.files.is_none() {
                    self.files = Some(self.read_files()?);
                }
                let ref_ = d.size(seg.start)?;
                let Some((files, &id)) = self
                    .files
                    .as_ref()
                    .and_then(|files| Some((files, files.refs.get(&ref_)?)))
                else {
                    warn.add("кусок клипа ссылается на неизвестный файл");
                    continue;
                };
                if info.rate == 0.0 {
                    info.rate = f64::from(files.records[id].rate);
                }
                info.segments.push(Segment {
                    file: id,
                    file_pos: d.u64(seg.start + 4)?,
                    len: d.u64(seg.start + 12)?,
                    pos: d.u64(seg.start + 20)?,
                });
            }
        }
        info.segments.sort_by(|a, b| {
            (a.pos, a.len, a.file_pos)
                .cmp(&(b.pos, b.len, b.file_pos))
                .then_with(|| self.file(a.file).cmp(&self.file(b.file)))
        });
        self.clips.insert(clip.start, info);
        Ok(())
    }

    pub fn event(
        &mut self,
        event: &Node,
        part: Option<&Node>,
        track_unit: Base,
        clock: &Clock,
        warn: &mut Warnings,
    ) -> Result<Vec<Piece>> {
        let bin = &self.tree.bin;
        let clip = match self
            .tree
            .children(event, "PAudioClip")
            .find(|n| n.tag - event.start < 80)
        {
            Some(clip) => Some(clip),
            None => self.refs.get(&bin.size(event.start + 26)?).copied(),
        };
        let Some(clip) = clip else {
            warn.add("событие без распознанного аудиоклипа (пропущено)");
            return Ok(Vec::new());
        };
        self.read_clip(clip, warn)?;
        let info = &self.clips[&clip.start];
        let rate = info.rate;
        if !(rate > 0.0 && rate.is_finite()) {
            warn.add("клип без данных о файле (пропущен)");
            return Ok(Vec::new());
        }
        let (start, length, offset) = super::event_times(bin, event)?;
        let mut volume = f64::from(
            bin.f32(
                event
                    .end
                    .checked_sub(8)
                    .ok_or_else(|| anyhow::anyhow!("неполное аудиособытие"))?,
            )?,
        );
        if !(0.0..=16.0).contains(&volume) {
            warn.add("не удалось прочитать громкость события");
            volume = 1.0;
        }
        let mut item = Piece {
            pos: clock.time(track_unit, start),
            len: length / rate,
            offset: offset / rate,
            mute: bin.u16(event.start)? & 1 != 0,
            volume,
            name: info.name.clone(),
            file: 0,
            fin: self.fade(event, "MFadeIn", rate, warn)?,
            fout: self.fade(event, "MFadeOut", rate, warn)?,
        };
        if let Some(part) = part {
            let (pstart, plen, poff) = super::event_times(bin, part)?;
            let inner = unit(self.tree, self.tree.child(part, "MAudioPart"), warn)?;
            let lo = clock.time(track_unit, pstart);
            let hi = clock.time(track_unit, pstart + plen);
            let origin = clock.convert(track_unit, inner, pstart);
            item.pos = clock.time(inner, origin + (start - poff));
            if item.pos < lo {
                let cut = lo - item.pos;
                item.pos = lo;
                item.offset += cut;
                item.len -= cut;
                item.fin.len = 0.0;
            }
            if item.end() > hi {
                item.len = hi - item.pos;
                item.fout.len = 0.0;
            }
            if item.len <= 1e-6 {
                return Ok(Vec::new());
            }
            item.mute |= bin.u16(part.start)? & 1 != 0;
        }
        ensure!(
            [item.pos, item.len, item.offset]
                .iter()
                .all(|x| x.is_finite()),
            "некорректное время аудиособытия"
        );
        Ok(self.split(item, info, warn))
    }

    fn fade(&self, event: &Node, class: &str, rate: f64, warn: &mut Warnings) -> Result<Fade> {
        let bin = &self.tree.bin;
        for f in self.tree.children(event, class) {
            for ip in f.children.iter().map(|&id| &self.tree.nodes[id]) {
                if !ip.class.contains("Interpolator") && !ip.class.contains("Spline") {
                    continue;
                }
                let n = bin.size(ip.start)?;
                if !(2..=64).contains(&n) || 4 + 16 * n > ip.end - ip.start {
                    continue;
                }
                let mut lo = f64::INFINITY;
                let mut hi = f64::NEG_INFINITY;
                for i in 0..n {
                    let x = bin.f64(ip.start + 4 + 16 * i)?;
                    ensure!(x.is_finite(), "некорректная позиция точки фейда");
                    lo = lo.min(x);
                    hi = hi.max(x);
                }
                let shape = if ip.class == "MEqualPowerInterpolator" {
                    1
                } else if ip.class == "MLinearInterpolator" && n == 2 {
                    0
                } else {
                    warn.add("фейд с произвольной кривой (длина точная, форма приближена)");
                    1
                };
                return Ok(Fade {
                    len: (hi - lo) / rate,
                    shape,
                });
            }
        }
        Ok(Fade::default())
    }

    fn split(&self, item: Piece, info: &Clip, warn: &mut Warnings) -> Vec<Piece> {
        let rate = info.rate;
        let s = item.offset;
        let e = s + item.len;
        let mut covered = 0.0;
        let mut out = Vec::new();
        for seg in &info.segments {
            let pos = seg.pos as f64 / rate;
            let a = s.max(pos);
            let b = e.min((u128::from(seg.pos) + u128::from(seg.len)) as f64 / rate);
            if b - a <= 2e-4 {
                continue;
            }
            let mut piece = Piece {
                pos: item.pos + a - s,
                len: b - a,
                offset: seg.file_pos as f64 / rate + a - pos,
                file: seg.file,
                ..item.clone()
            };
            if a > s + 2e-4 {
                piece.fin.len = 0.0;
            }
            if b < e - 2e-4 {
                piece.fout.len = 0.0;
            }
            if let Some(file) = self
                .files
                .as_ref()
                .and_then(|files| files.records.get(seg.file))
                && piece.offset + piece.len > file.frames as f64 / rate + 0.002
            {
                warn.add("событие длиннее своего файла");
            }
            covered += b - a;
            out.push(piece);
        }
        if e - s - covered > 0.002 {
            warn.add("событие выходит за пределы своего клипа");
        }
        out
    }
}

pub(super) fn resolve(items: Vec<Piece>) -> (Vec<Piece>, Overlaps) {
    let mut done: Vec<Piece> = Vec::new();
    let mut stats = Overlaps::default();
    const EPSILON: f64 = 1e-4;
    for top in items {
        if top.mute {
            done.push(top);
            continue;
        }
        let (s, e) = (top.pos, top.end());
        let mut kept = Vec::new();
        for mut low in done {
            let (a, b) = (low.pos, low.end());
            let ov = b.min(e) - a.max(s);
            if low.mute || ov <= EPSILON {
                kept.push(low);
                continue;
            }
            let xf = ov * 0.9;
            if (a < s && s < b && b <= e && low.fout.len >= xf && top.fin.len >= xf)
                || (s < a && a < e && e <= b && top.fout.len >= xf && low.fin.len >= xf)
            {
                stats.crossfade += 1;
                kept.push(low);
                continue;
            }
            stats.covered += 1;
            if a < s - EPSILON {
                let mut left = Piece {
                    len: s - a,
                    ..low.clone()
                };
                left.fout.len = 0.0;
                kept.push(left);
            }
            if b > e + EPSILON {
                low.pos = e;
                low.offset += e - a;
                low.len = b - e;
                low.fin.len = 0.0;
                kept.push(low);
            }
        }
        kept.push(top);
        done = kept;
    }
    done.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    (done, stats)
}
