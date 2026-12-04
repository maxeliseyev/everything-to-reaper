//! Parsed edit records and the rendered timeline exported to REAPER.
mod file;
mod timeline;

pub(super) use file::read;
pub(super) use timeline::Piece;

#[derive(Debug)]
struct File {
    name: String,
    frames: i64,
}

#[derive(Debug)]
struct Clip {
    name: String,
    offset: i64,
    len: i64,
    file: usize,
}

#[derive(Debug)]
struct Fade {
    pre: i64,
    total: i64,
    kind: u8,
}

#[derive(Debug)]
struct Group {
    offset: i64,
    len: i64,
    playlist: Option<usize>,
}

#[derive(Debug)]
enum Target {
    Clip(usize),
    Fade(usize),
    Group(usize),
}

#[derive(Debug)]
struct Entry {
    flag: bool,
    target: Target,
    pos: i64,
}

#[derive(Debug)]
struct Track {
    name: String,
    playlists: Vec<Vec<Entry>>,
}

#[derive(Debug, Default)]
struct Tracks {
    active: Vec<Track>,
    alternates: Vec<String>,
    other: Vec<String>,
}

#[derive(Debug)]
pub(super) struct Model {
    rate: u32,
    files: Vec<File>,
    clips: Vec<Clip>,
    fades: Vec<Fade>,
    groups: Vec<Group>,
    inner: Vec<Vec<Entry>>,
    tracks: Tracks,
    tempo: Vec<(f64, f64)>,
    markers: Vec<(f64, String)>,
}

#[derive(Debug)]
pub(super) struct Timeline<'a> {
    pub info: SessionInfo<'a>,
    pub media_names: Vec<&'a str>,
    pub tracks: Vec<RenderedTrack<'a>>,
    pub overlaps_trimmed: usize,
}

#[derive(Debug)]
pub(super) struct SessionInfo<'a> {
    pub rate: u32,
    pub tempo: Vec<(f64, f64)>,
    pub markers: &'a [(f64, String)],
    pub other_tracks: &'a [String],
    pub alternates: &'a [String],
}

#[derive(Debug)]
pub(super) struct RenderedTrack<'a> {
    pub name: &'a str,
    pub playlists: Vec<Vec<Piece<'a>>>,
}

fn seconds(beat: f64, tempo: &[(f64, f64)]) -> f64 {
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
