//! Finding the sample referenced by a clip.
use std::{
    cell::OnceCell,
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use roxmltree::Node;

use super::xml::{at, text};
use crate::media::MediaIndex;

#[derive(Debug, Clone)]
pub(super) struct Found {
    pub path: PathBuf,
    pub missing: bool,
    pub by_name: bool,
}

#[derive(Debug)]
pub(super) struct Samples<'a> {
    dir: &'a Path,
    index: OnceCell<MediaIndex>,
    /// Keyed by the stored absolute and relative paths and the file name.
    pub used: BTreeMap<(String, String, String), Found>,
}

impl<'a> Samples<'a> {
    pub fn new(dir: &'a Path) -> Self {
        Self {
            dir,
            index: OnceCell::new(),
            used: BTreeMap::new(),
        }
    }

    pub fn resolve(&mut self, clip: Node<'_, '_>) -> Option<Found> {
        let file = at(clip, "SampleRef/FileRef")?;
        let absolute = text(file, "Path").unwrap_or_default();
        let relative = text(file, "RelativePath").unwrap_or_default();
        // Live 10 and older store the name separately.
        let name = text(file, "Name")
            .or_else(|| {
                [absolute, relative]
                    .into_iter()
                    .find_map(|p| p.rsplit(['/', '\\']).next().filter(|n| !n.is_empty()))
            })?
            .to_owned();
        let key = (absolute.to_owned(), relative.to_owned(), name);
        if let Some(found) = self.used.get(&key) {
            return Some(found.clone());
        }
        let in_project = text(file, "RelativePathType") == Some("3");
        let found = self.search(&key, in_project);
        self.used.insert(key, found.clone());
        Some(found)
    }

    fn search(&self, (absolute, relative, name): &(String, String, String), local: bool) -> Found {
        let found = |path| Found {
            path,
            missing: false,
            by_name: false,
        };
        // The set may live in a subfolder of its project.
        let beside = || {
            (!relative.is_empty()).then_some(())?;
            self.dir
                .ancestors()
                .take(if local { 3 } else { 1 })
                .map(|base| base.join(relative))
                .find(|p| p.is_file())
        };
        let stored = || {
            let path = Path::new(absolute);
            (path.is_absolute() && path.is_file()).then(|| path.to_owned())
        };
        let direct = if local {
            beside().or_else(stored)
        } else {
            stored().or_else(beside)
        };
        if let Some(path) = direct.or_else(|| self.moved(absolute)) {
            return found(path);
        }
        let folder = Path::new(absolute)
            .parent()
            .and_then(Path::file_name)
            .map(|f| f.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if let Some(path) = self
            .index
            .get_or_init(|| MediaIndex::new(self.dir))
            .steinberg(name, &folder)
        {
            return Found {
                path: path.to_owned(),
                missing: false,
                by_name: true,
            };
        }
        let path = if absolute.is_empty() {
            self.dir.join(name)
        } else {
            PathBuf::from(absolute)
        };
        Found {
            path,
            missing: true,
            by_name: false,
        }
    }

    /// A whole library moved: try the tail of the old path under the set's parents.
    fn moved(&self, absolute: &str) -> Option<PathBuf> {
        let parts: Vec<_> = absolute.split('/').filter(|p| !p.is_empty()).collect();
        self.dir.ancestors().find_map(|base| {
            (0..parts.len().saturating_sub(2)).find_map(|skip| {
                let path = base.join(parts[skip..].iter().collect::<PathBuf>());
                path.is_file().then_some(path)
            })
        })
    }
}
