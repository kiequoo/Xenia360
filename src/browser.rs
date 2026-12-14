//! The controller-friendly browser behind every "pick a file or folder"
//! action. The desktop's file dialog needs a mouse, which a handheld in a
//! gamescope session doesn't have.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    /// Choose the folder being shown.
    Use,
    Open { label: String, path: PathBuf },
    File { label: String, path: PathBuf },
}

impl Entry {
    pub fn label(&self) -> &str {
        match self {
            Entry::Use => "Use this folder",
            Entry::Open { label, .. } | Entry::File { label, .. } => label,
        }
    }
}

/// What activating a row did.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Moved,
    Chosen(PathBuf),
}

/// What is being picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Want {
    Folder,
    /// A file with one of these extensions (lower case); any file if empty.
    File(&'static [&'static str]),
}

pub struct Browser {
    want: Want,
    places: Vec<Entry>,
    /// None: the list of starting places.
    dir: Option<PathBuf>,
    /// The folders opened to get here, so Back retraces them.
    trail: Vec<(Option<PathBuf>, usize)>,
    entries: Vec<Entry>,
}

impl Browser {
    pub fn new(want: Want, places: Vec<Entry>) -> Self {
        Browser { want, entries: places.clone(), places, dir: None, trail: Vec::new() }
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    pub fn activate(&mut self, index: usize) -> Option<Step> {
        match self.entries.get(index)? {
            Entry::Use => self.dir.clone().map(Step::Chosen),
            Entry::File { path, .. } => Some(Step::Chosen(path.clone())),
            Entry::Open { path, .. } => {
                let path = path.clone();
                self.trail.push((self.dir.take(), index));
                self.show(Some(path));
                Some(Step::Moved)
            }
        }
    }

    /// Go back one step. Returns the row to focus, or None at the start.
    pub fn back(&mut self) -> Option<usize> {
        let (dir, index) = self.trail.pop()?;
        self.show(dir);
        Some(index)
    }

    fn show(&mut self, dir: Option<PathBuf>) {
        self.entries = match &dir {
            None => self.places.clone(),
            Some(dir) => match self.want {
                Want::Folder => std::iter::once(Entry::Use).chain(subfolders(dir)).collect(),
                Want::File(extensions) => subfolders(dir).into_iter().chain(files(dir, extensions)).collect(),
            },
        };
        self.dir = dir;
    }
}

/// Visible folders inside `dir`, by name. An unreadable folder lists as empty.
fn subfolders(dir: &Path) -> Vec<Entry> {
    visible(dir, Path::is_dir).map(|(label, path)| Entry::Open { label, path }).collect()
}

fn files(dir: &Path, extensions: &[&str]) -> Vec<Entry> {
    let wanted = |path: &Path| {
        path.is_file()
            && (extensions.is_empty()
                || path.extension().and_then(|e| e.to_str()).is_some_and(|e| extensions.contains(&e.to_lowercase().as_str())))
    };
    visible(dir, wanted).map(|(label, path)| Entry::File { label, path }).collect()
}

/// The entries of `dir` that aren't hidden and pass `keep`, sorted by name.
fn visible(dir: &Path, keep: impl Fn(&Path) -> bool) -> std::vec::IntoIter<(String, PathBuf)> {
    let mut found: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let label = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            (!label.starts_with('.') && keep(&path)).then_some((label, path))
        })
        .collect();
    found.sort_by_key(|(label, _)| label.to_lowercase());
    found.into_iter()
}

/// Where browsing starts: folders used before, home, then drives.
pub fn places(used: &[PathBuf]) -> Vec<Entry> {
    let mut places: Vec<Entry> = Vec::new();
    let mut add = |label: String, path: PathBuf| {
        let known = places.iter().any(|entry| matches!(entry, Entry::Open { path: p, .. } if *p == path));
        if !known && path.is_dir() {
            places.push(Entry::Open { label, path });
        }
    };
    for dir in used {
        add(dir.display().to_string(), dir.clone());
    }
    if let Some(home) = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }) {
        let home = PathBuf::from(home);
        add("Home".into(), home.clone());
        add("Downloads".into(), home.join("Downloads"));
    }
    if cfg!(windows) {
        for letter in 'A'..='Z' {
            add(format!("Drive {letter}:"), format!("{letter}:\\").into());
        }
    } else {
        // SD cards and USB drives mount under /run/media/<user> or /media.
        let user = std::env::var("USER").unwrap_or_default();
        let roots = [Path::new("/run/media").join(user), "/media".into(), "/mnt".into()];
        for root in roots {
            for entry in subfolders(&root) {
                if let Entry::Open { label, path } = entry {
                    add(format!("Drive: {label}"), path);
                }
            }
        }
        add("Computer".into(), "/".into());
    }
    places
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(label: &str, path: &Path) -> Entry {
        Entry::Open { label: label.into(), path: path.into() }
    }

    #[test]
    fn browses_folders_and_retraces_on_back() {
        let root = tempfile::tempdir().unwrap();
        for name in ["beta", "Alpha", ".hidden"] {
            std::fs::create_dir(root.path().join(name)).unwrap();
        }
        std::fs::write(root.path().join("game.iso"), b"").unwrap();

        let mut browser = Browser::new(Want::Folder, vec![open("Root", root.path())]);
        assert_eq!(browser.back(), None);
        assert_eq!(browser.activate(0), Some(Step::Moved));
        let labels: Vec<_> = browser.entries().iter().map(Entry::label).collect();
        assert_eq!(labels, ["Use this folder", "Alpha", "beta"]);

        assert_eq!(browser.activate(2), Some(Step::Moved));
        assert_eq!(browser.activate(0), Some(Step::Chosen(root.path().join("beta"))));
        assert_eq!(browser.back(), Some(2));
        assert_eq!(browser.dir(), Some(root.path()));
        assert_eq!(browser.back(), Some(0));
        assert_eq!(browser.dir(), None);
    }

    #[test]
    fn picks_a_file_of_the_wanted_kind() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("sub")).unwrap();
        for name in ["b.ZIP", "a.txt", ".c.zip"] {
            std::fs::write(root.path().join(name), b"").unwrap();
        }
        let mut browser = Browser::new(Want::File(&["zip"]), vec![open("Root", root.path())]);
        browser.activate(0);
        let labels: Vec<_> = browser.entries().iter().map(Entry::label).collect();
        assert_eq!(labels, ["sub", "b.ZIP"]);
        assert_eq!(browser.activate(1), Some(Step::Chosen(root.path().join("b.ZIP"))));
    }

    #[test]
    fn places_skip_missing_and_repeated_folders() {
        let root = tempfile::tempdir().unwrap();
        let used = [root.path().to_path_buf(), root.path().to_path_buf(), root.path().join("gone")];
        let matching = places(&used)
            .into_iter()
            .filter(|entry| matches!(entry, Entry::Open { path, .. } if path.starts_with(root.path())))
            .count();
        assert_eq!(matching, 1);
    }
}
