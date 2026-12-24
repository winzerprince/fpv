//! Which file comes next: either the files named on the command line, or,
//! when just one was named, every video in its folder (so `n` and `p` flip
//! through a folder for quick review).

use std::path::{Path, PathBuf};

/// File endings we treat as video when listing a folder.
const VIDEO_EXTENSIONS: &[&str] = &[
    "mkv", "mp4", "webm", "mov", "avi", "m4v", "ts", "m2ts", "flv", "wmv", "mpg", "mpeg", "ogv",
];

pub fn is_video(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| VIDEO_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// Returns the list to play and the index to start at.
pub fn build(named: &[String]) -> (Vec<PathBuf>, usize) {
    let named: Vec<PathBuf> = named.iter().map(PathBuf::from).collect();
    let [only] = named.as_slice() else {
        return (named, 0);
    };
    let folder = match only.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let Ok(entries) = std::fs::read_dir(folder) else {
        return (named, 0);
    };
    let siblings: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && is_video(p))
        .collect();
    arrange(only, siblings)
}

/// Sort the folder's videos by name and find the opened file among them.
/// If it is not there (odd extension), it plays alone.
fn arrange(opened: &Path, mut siblings: Vec<PathBuf>) -> (Vec<PathBuf>, usize) {
    siblings.sort();
    match siblings
        .iter()
        .position(|p| p.file_name() == opened.file_name())
    {
        Some(index) => (siblings, index),
        None => (vec![opened.to_path_buf()], 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_video_files_whatever_the_letter_case() {
        assert!(is_video(Path::new("/a/b.MKV")));
        assert!(is_video(Path::new("clip.webm")));
        assert!(!is_video(Path::new("notes.txt")));
        assert!(!is_video(Path::new("no_extension")));
    }

    #[test]
    fn several_named_files_play_in_the_order_given() {
        let (list, at) = build(&["b.mkv".into(), "a.mkv".into()]);
        assert_eq!(list, [PathBuf::from("b.mkv"), PathBuf::from("a.mkv")]);
        assert_eq!(at, 0);
    }

    #[test]
    fn one_file_brings_its_sorted_folder_and_starts_on_itself() {
        let siblings = vec!["/v/c.mp4".into(), "/v/a.mkv".into(), "/v/b.webm".into()];
        let (list, at) = arrange(Path::new("/v/b.webm"), siblings);
        assert_eq!(
            list,
            ["/v/a.mkv", "/v/b.webm", "/v/c.mp4"].map(PathBuf::from)
        );
        assert_eq!(at, 1);
    }

    #[test]
    fn file_not_found_among_siblings_plays_alone() {
        let (list, at) = arrange(Path::new("/v/x.bin"), vec!["/v/a.mkv".into()]);
        assert_eq!(list, [PathBuf::from("/v/x.bin")]);
        assert_eq!(at, 0);
    }
}
