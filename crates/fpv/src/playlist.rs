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

pub struct Playlist {
    pub files: Vec<PathBuf>,
    /// Where to start.
    pub index: usize,
    /// Move on to the next file when one ends? Yes for folders and lists
    /// the user spelled out; no when a single file was opened (its folder
    /// is then only there for the next / previous keys).
    pub auto_advance: bool,
}

pub fn build(named: &[String]) -> Playlist {
    let named: Vec<PathBuf> = named.iter().map(PathBuf::from).collect();
    if let [only] = named.as_slice() {
        if !only.is_dir() {
            let folder = match only.parent() {
                Some(p) if !p.as_os_str().is_empty() => p,
                _ => Path::new("."),
            };
            let (files, index) = arrange(only, videos_in(folder));
            return Playlist {
                files,
                index,
                auto_advance: false,
            };
        }
    }
    // Folders are replaced by the videos inside them, in name order.
    let mut files = Vec::new();
    for path in named {
        if path.is_dir() {
            let mut inside = videos_in(&path);
            inside.sort_by(|a, b| natural_cmp(&name_of(a), &name_of(b)));
            files.extend(inside);
        } else {
            files.push(path);
        }
    }
    Playlist {
        files,
        index: 0,
        auto_advance: true,
    }
}

fn videos_in(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && is_video(p))
        .collect()
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Compare names the way people expect: ignoring letter case, and with
/// numbers compared by value, so "part 2" comes before "part 10".
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, _) => return std::cmp::Ordering::Less,
            (_, None) => return std::cmp::Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let number = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut digits = String::new();
                    while let Some(d) = it.next_if(|c| c.is_ascii_digit()) {
                        digits.push(d);
                    }
                    // Leading zeros do not change the value.
                    digits.trim_start_matches('0').to_string()
                };
                let (na, nb) = (number(&mut a), number(&mut b));
                // More digits = bigger number; same length = compare as text.
                let order = na.len().cmp(&nb.len()).then(na.cmp(&nb));
                if order.is_ne() {
                    return order;
                }
            }
            (Some(x), Some(y)) => {
                let order = x.to_lowercase().cmp(y.to_lowercase());
                if order.is_ne() {
                    return order;
                }
                a.next();
                b.next();
            }
        }
    }
}

/// Sort the folder's videos by name and find the opened file among them.
/// If it is not there (odd extension), it plays alone.
fn arrange(opened: &Path, mut siblings: Vec<PathBuf>) -> (Vec<PathBuf>, usize) {
    siblings.sort_by(|a, b| natural_cmp(&name_of(a), &name_of(b)));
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
    fn several_named_files_play_in_the_order_given_and_advance() {
        let list = build(&["b.mkv".into(), "a.mkv".into()]);
        assert_eq!(list.files, [PathBuf::from("b.mkv"), PathBuf::from("a.mkv")]);
        assert_eq!(list.index, 0);
        assert!(list.auto_advance);
    }

    #[test]
    fn a_folder_plays_its_videos_in_natural_name_order() {
        let dir = std::env::temp_dir().join(format!("fpv-playlist-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["ep 10.mkv", "ep 2.mkv", "Ep 1.webm", "notes.txt"] {
            std::fs::write(dir.join(name), b"").unwrap();
        }
        let list = build(&[dir.to_string_lossy().into_owned()]);
        let names: Vec<String> = list.files.iter().map(|p| name_of(p)).collect();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(names, ["Ep 1.webm", "ep 2.mkv", "ep 10.mkv"]);
        assert!(list.auto_advance);
    }

    #[test]
    fn one_opened_file_does_not_auto_advance() {
        assert!(!build(&["/no/such/dir/a.mkv".into()]).auto_advance);
    }

    #[test]
    fn natural_order_compares_numbers_by_value() {
        use std::cmp::Ordering::*;
        assert_eq!(natural_cmp("part 2", "part 10"), Less);
        assert_eq!(natural_cmp("a007", "a7"), Equal);
        assert_eq!(natural_cmp("B", "a"), Greater);
        assert_eq!(natural_cmp("clip", "clip2"), Less);
        assert_eq!(natural_cmp("x9y", "x10"), Less);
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
