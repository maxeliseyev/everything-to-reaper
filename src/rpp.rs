//! Format-neutral timeline, and the only REAPER project serializer.
use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
};

pub(crate) const MIDI_PPQ: u32 = 480;

#[derive(Debug)]
pub(crate) struct Project {
    pub rate: u32,
    pub bpm: f64,
    pub meter: (u16, u16),
    pub tempo_map: Vec<(f64, f64)>,
    /// Time signature changes after the first, as (seconds, meter).
    pub meters: Vec<(f64, (u16, u16))>,
    pub markers: Vec<(f64, String)>,
    pub cursor: Option<f64>,
    pub tracks: Vec<Track>,
}

#[derive(Debug)]
pub(crate) struct Track {
    pub name: String,
    pub vol: Option<f64>,
    pub pan: f64,
    pub state: Option<TrackState>,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Folder {
    None,
    Start,
    End(usize),
}

#[derive(Debug)]
pub(crate) struct TrackState {
    pub mute: bool,
    pub folder: Folder,
}

#[derive(Debug)]
pub(crate) struct Item {
    pub pos: f64,
    pub len: f64,
    pub name: String,
    pub mute: Option<bool>,
    pub source: Source,
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Fade {
    pub len: f64,
    pub shape: u8,
}

#[derive(Debug)]
pub(crate) enum Source {
    Audio(Audio),
    Midi { ticks: f64, events: Vec<MidiEvent> },
}

#[derive(Debug)]
pub(crate) struct Audio {
    pub path: PathBuf,
    pub offset: f64,
    pub vol: Option<f64>,
    pub fin: Fade,
    pub fout: Fade,
    pub chanmode: Option<usize>,
    pub playback: Option<Playback>,
}

/// Time stretching of an audio take; absent means the source plays unchanged.
#[derive(Debug)]
pub(crate) struct Playback {
    pub rate: f64,
    pub preserve_pitch: bool,
    pub semitones: f64,
    /// Stretch markers as (item time, source time); empty for a constant rate.
    pub markers: Vec<(f64, f64)>,
}

#[derive(Debug)]
pub(crate) struct MidiEvent {
    pub tick: f64,
    pub bytes: [u8; 3],
}

pub(crate) fn quote(text: &str) -> String {
    let text = text.replace(['\r', '\n'], " ");
    for delim in ['"', '\'', '`'] {
        if !text.contains(delim) {
            return format!("{delim}{text}{delim}");
        }
    }
    format!("\"{}\"", text.replace('"', "'"))
}

/// (seconds, BPM, time signature starting there).
type TempoPoint = (f64, f64, Option<(u16, u16)>);

impl Project {
    /// Tempo changes merged with meter changes; a meter change needs a tempo point.
    fn tempo_points(&self) -> Vec<TempoPoint> {
        let mut points: Vec<_> = self.tempo_map.iter().map(|&(t, b)| (t, b, None)).collect();
        if self.meters.is_empty() {
            return points;
        }
        if points.is_empty() {
            points.push((0.0, self.bpm, None));
        }
        points[0].2 = Some(self.meter);
        for &(time, meter) in &self.meters {
            let i = points.partition_point(|p| p.0 < time - 1e-9);
            match points.get_mut(i) {
                Some(p) if (p.0 - time).abs() <= 1e-9 => p.2 = Some(meter),
                _ => {
                    let bpm = points[i.max(1) - 1].1;
                    points.insert(i, (time, bpm, Some(meter)));
                }
            }
        }
        points
    }

    pub fn render(&self, output_dir: &Path) -> Result<String, std::fmt::Error> {
        let mut out = String::from("<REAPER_PROJECT 0.1 \"7.0\" 0\n");
        writeln!(out, "  SAMPLERATE {} 1 0", self.rate)?;
        writeln!(
            out,
            "  TEMPO {:.6} {} {}",
            self.bpm, self.meter.0, self.meter.1
        )?;
        let points = self.tempo_points();
        if !points.is_empty() {
            out.push_str("  <TEMPOENVEX\n    ACT 1 -1\n");
            for (time, bpm, meter) in points {
                write!(out, "    PT {time:.12} {bpm:.10} 1")?;
                if let Some((num, den)) = meter {
                    // REAPER packs a time signature as numerator + 65536 * denominator.
                    write!(out, " {}", u32::from(num) + 65536 * u32::from(den))?;
                }
                out.push('\n');
            }
            out.push_str("  >\n");
        }
        for (i, (time, name)) in self.markers.iter().enumerate() {
            writeln!(out, "  MARKER {} {time:.9} {} 0", i + 1, quote(name))?;
        }
        if let Some(cursor) = self.cursor {
            writeln!(out, "  CURSOR {cursor:.6}")?;
        }
        for track in &self.tracks {
            track.write(&mut out, output_dir)?;
        }
        out.push_str(">\n");
        Ok(out)
    }
}

impl Track {
    fn write(&self, out: &mut String, output_dir: &Path) -> std::fmt::Result {
        writeln!(out, "  <TRACK\n    NAME {}", quote(&self.name))?;
        match self.vol {
            Some(vol) => writeln!(out, "    VOLPAN {vol:.9} {:.6} -1 -1 1", self.pan)?,
            None => writeln!(out, "    VOLPAN 1 {:.6} -1 -1 1", self.pan)?,
        }
        if let Some(state) = &self.state {
            writeln!(out, "    MUTESOLO {} 0 0", u8::from(state.mute))?;
            match state.folder {
                Folder::None => out.push_str("    ISBUS 0 0\n"),
                Folder::Start => out.push_str("    ISBUS 1 1\n"),
                Folder::End(depths) => writeln!(out, "    ISBUS 2 -{depths}")?,
            }
        }
        for item in &self.items {
            item.write(out, output_dir)?;
        }
        out.push_str("  >\n");
        Ok(())
    }
}

impl Item {
    fn write(&self, out: &mut String, output_dir: &Path) -> std::fmt::Result {
        writeln!(
            out,
            "    <ITEM\n      POSITION {:.10}\n      LENGTH {:.10}\n      LOOP 0",
            self.pos, self.len
        )?;
        if let Some(mute) = self.mute {
            writeln!(out, "      MUTE {} 0", u8::from(mute))?;
        }
        writeln!(out, "      NAME {}", quote(&self.name))?;
        match &self.source {
            Source::Audio(audio) => audio.write(out, output_dir)?,
            Source::Midi { ticks, events } => {
                writeln!(out, "      <SOURCE MIDI\n        HASDATA 1 {MIDI_PPQ} QN")?;
                let mut last = 0_i64;
                for event in events {
                    let tick = event.tick.round_ties_even() as i64;
                    let [status, d1, d2] = event.bytes;
                    writeln!(
                        out,
                        "        E {} {status:02x} {d1:02x} {d2:02x}",
                        tick.saturating_sub(last)
                    )?;
                    last = tick;
                }
                writeln!(
                    out,
                    "        E {} b0 7b 00\n      >",
                    (ticks.round_ties_even() as i64).saturating_sub(last).max(0)
                )?;
            }
        }
        out.push_str("    >\n");
        Ok(())
    }
}

impl Audio {
    fn write(&self, out: &mut String, output_dir: &Path) -> std::fmt::Result {
        for (name, fade) in [("FADEIN", self.fin), ("FADEOUT", self.fout)] {
            writeln!(
                out,
                "      {name} {} {:.10} 0 {} 0 0 0",
                fade.shape, fade.len, fade.shape
            )?;
        }
        if let Some(vol) = self.vol {
            writeln!(out, "      VOLPAN {vol:.9} 0 1 -1")?;
        }
        writeln!(out, "      SOFFS {:.10}", self.offset)?;
        if let Some(mode) = self.chanmode {
            writeln!(out, "      CHANMODE {mode}")?;
        }
        let file = self
            .path
            .strip_prefix(output_dir)
            .ok()
            .filter(|rel| !rel.to_string_lossy().starts_with(".."))
            .unwrap_or(&self.path);
        if let Some(play) = &self.playback {
            writeln!(
                out,
                "      PLAYRATE {:.12} {} {:.6} -1 0 0.0025",
                play.rate,
                u8::from(play.preserve_pitch),
                play.semitones
            )?;
            if !play.markers.is_empty() {
                out.push_str("      SM");
                for (i, (time, source)) in play.markers.iter().enumerate() {
                    let sep = if i == 0 { "" } else { " +" };
                    write!(out, "{sep} {time:.10} {source:.10}")?;
                }
                out.push('\n');
            }
        }
        let extension = file.extension().map(|e| e.to_ascii_lowercase());
        let kind = match extension.as_ref().and_then(|e| e.to_str()) {
            Some("mp3") => "MP3",
            Some("flac") => "FLAC",
            Some("ogg") => "VORBIS",
            _ => "WAVE",
        };
        writeln!(
            out,
            "      <SOURCE {kind}\n        FILE {}\n      >",
            quote(&file.to_string_lossy())
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meter_changes_join_the_tempo_envelope() {
        let project = Project {
            rate: 48_000,
            bpm: 105.0,
            meter: (6, 4),
            tempo_map: Vec::new(),
            meters: vec![(99.5, (11, 8)), (102.5, (6, 4))],
            markers: Vec::new(),
            cursor: None,
            tracks: Vec::new(),
        };
        let rpp = project.render(Path::new("/")).expect("render");
        assert!(rpp.contains("    PT 0.000000000000 105.0000000000 1 262150\n"));
        assert!(rpp.contains("    PT 99.500000000000 105.0000000000 1 524299\n"));
        assert!(rpp.contains("    PT 102.500000000000 105.0000000000 1 262150\n"));
    }
}
