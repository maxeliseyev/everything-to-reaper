//! Source media lookup shared by both formats.
use std::{
    collections::HashMap,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use anyhow::Result;
use unicode_normalization::UnicodeNormalization;
use walkdir::WalkDir;

#[derive(Debug)]
pub(crate) struct MediaIndex(HashMap<String, Vec<PathBuf>>);

impl MediaIndex {
    pub fn new(root: &Path) -> Self {
        let mut paths = HashMap::<String, Vec<PathBuf>>::new();
        for entry in WalkDir::new(root)
            .sort_by_file_name()
            .into_iter()
            .filter_map(Result::ok)
        {
            if !entry.file_type().is_dir() && !(entry.path_is_symlink() && entry.path().is_dir()) {
                paths
                    .entry(key(&entry.file_name().to_string_lossy()))
                    .or_default()
                    .push(entry.into_path());
            }
        }
        Self(paths)
    }

    pub fn protools(&self, name: &str) -> Option<&Path> {
        let paths = self.0.get(&key(name))?;
        paths
            .iter()
            .rev()
            .find(|p| parent_name(p) == "Audio Files")
            .or_else(|| paths.first())
            .map(PathBuf::as_path)
    }

    pub fn steinberg(&self, name: &str, folder: &str) -> Option<&Path> {
        let paths = self.0.get(&key(name))?;
        paths
            .iter()
            .min_by_key(|p| {
                (
                    parent_name(p).to_lowercase() != folder,
                    p.to_string_lossy().chars().count(),
                )
            })
            .map(PathBuf::as_path)
    }
}

fn key(name: &str) -> String {
    name.nfc().collect::<String>().to_lowercase()
}

fn parent_name(path: &Path) -> &str {
    path.parent()
        .and_then(Path::file_name)
        .and_then(|s| s.to_str())
        .unwrap_or_default()
}

/// The original treats files without a recognized channel chunk as mono.
pub(crate) fn channels(path: &Path) -> Result<u16> {
    let mut file = File::open(path)?;
    let mut header = [0; 12];
    if file.read_exact(&mut header).is_err() {
        return Ok(1);
    }
    let big = &header[..4] == b"FORM";
    let wanted = if big { b"COMM" } else { b"fmt " };
    let mut chunk = [0; 8];
    while file.read_exact(&mut chunk).is_ok() {
        let len = if big {
            u32::from_be_bytes(chunk[4..].try_into()?)
        } else {
            u32::from_le_bytes(chunk[4..].try_into()?)
        };
        if &chunk[..4] == wanted {
            let mut data = [0; 4];
            file.read_exact(&mut data)?;
            return Ok(if big {
                u16::from_be_bytes([data[0], data[1]])
            } else {
                u16::from_le_bytes([data[2], data[3]])
            });
        }
        file.seek(SeekFrom::Current(i64::from(len) + i64::from(len & 1)))?;
    }
    Ok(1)
}
