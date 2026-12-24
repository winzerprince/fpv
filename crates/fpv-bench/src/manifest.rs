//! Clip manifest: a text file with one `alias<TAB>path` per line.
//!
//! Aliases (not file names) appear in reports, so private file names never
//! leave the machine.

use std::path::PathBuf;

#[derive(Debug, PartialEq)]
pub struct Clip {
    pub alias: String,
    pub path: PathBuf,
}

pub fn parse(text: &str) -> Result<Vec<Clip>, String> {
    let mut clips = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let (alias, path) = line
            .split_once('\t')
            .ok_or_else(|| format!("line {}: expected alias<TAB>path", i + 1))?;
        let alias = alias.trim();
        // Aliases go into CSV unquoted, so keep them simple.
        if alias.is_empty() || alias.contains([',', '"', ' ']) {
            return Err(format!("line {}: bad alias {alias:?}", i + 1));
        }
        clips.push(Clip {
            alias: alias.to_string(),
            path: PathBuf::from(path.trim()),
        });
    }
    Ok(clips)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lines_and_skips_comments() {
        let clips = parse("# c\n\na\t/x/y z.webm\nb\t/q.mp4\n").unwrap();
        assert_eq!(clips.len(), 2);
        assert_eq!(clips[0].alias, "a");
        assert_eq!(clips[0].path, PathBuf::from("/x/y z.webm"));
    }

    #[test]
    fn rejects_missing_tab_with_line_number() {
        assert!(parse("ok\t/a\nbroken line\n")
            .unwrap_err()
            .contains("line 2"));
    }

    #[test]
    fn rejects_alias_that_would_break_csv() {
        assert!(parse("a,b\t/x\n").is_err());
    }
}
