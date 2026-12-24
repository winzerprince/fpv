//! Results file (CSV: `clip,player,metric,value`) and the Markdown report
//! made from it. One number per row ("long format") so new metrics and
//! players need no schema change.

use std::fmt::Write;

#[derive(Debug, PartialEq, Clone)]
pub struct Row {
    pub clip: String,
    pub player: String,
    pub metric: String,
    pub value: String,
}

/// Pseudo-player under which facts about the clip itself are stored.
pub const CLIP_INFO: &str = "_clip";

pub const HEADER: &str = "clip,player,metric,value";

pub fn to_csv_line(r: &Row) -> String {
    format!("{},{},{},{}", r.clip, r.player, r.metric, r.value)
}

pub fn parse_csv(text: &str) -> Vec<Row> {
    text.lines()
        .filter(|l| *l != HEADER && !l.trim().is_empty())
        .filter_map(|l| {
            let mut p = l.splitn(4, ',');
            Some(Row {
                clip: p.next()?.to_string(),
                player: p.next()?.to_string(),
                metric: p.next()?.to_string(),
                value: p.next()?.to_string(),
            })
        })
        .collect()
}

/// Keep first-seen order without pulling in a map crate.
fn unique<'a>(items: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut seen = Vec::new();
    for i in items {
        if !seen.contains(&i) {
            seen.push(i);
        }
    }
    seen
}

fn pretty(value: &str) -> String {
    match value.parse::<f64>() {
        Ok(v) if v.fract() == 0.0 => format!("{v:.0}"),
        Ok(v) if v.abs() < 10.0 => format!("{v:.2}"),
        Ok(v) => format!("{v:.0}"),
        Err(_) => value.to_string(),
    }
}

/// One section per clip: a table with a row per metric, a column per player.
pub fn markdown(rows: &[Row]) -> String {
    let mut md = String::new();
    for clip in unique(rows.iter().map(|r| r.clip.as_str())) {
        let of_clip: Vec<&Row> = rows.iter().filter(|r| r.clip == clip).collect();
        let find = |player: &str, metric: &str| {
            of_clip
                .iter()
                .find(|r| r.player == player && r.metric == metric)
                .map(|r| pretty(&r.value))
        };
        let info = |m: &str| find(CLIP_INFO, m).unwrap_or_else(|| "?".into());
        let _ = writeln!(
            md,
            "### {clip}\n\n{} {}x{} at {} fps, {} s long. System load before the run: {}\n",
            info("codec"),
            info("width"),
            info("height"),
            info("fps"),
            info("duration_s"),
            info("load_1m")
        );
        let measured = || of_clip.iter().filter(|r| r.player != CLIP_INFO);
        let players = unique(measured().map(|r| r.player.as_str()));
        let metrics = unique(measured().map(|r| r.metric.as_str()));
        let _ = writeln!(md, "| metric | {} |", players.join(" | "));
        let _ = writeln!(md, "|---|{}", "---:|".repeat(players.len()));
        for metric in metrics {
            let cells: Vec<String> = players
                .iter()
                .map(|p| find(p, metric).unwrap_or_else(|| "–".into()))
                .collect();
            let _ = writeln!(md, "| {metric} | {} |", cells.join(" | "));
        }
        md.push('\n');
    }
    md
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(c: &str, p: &str, m: &str, v: &str) -> Row {
        Row {
            clip: c.into(),
            player: p.into(),
            metric: m.into(),
            value: v.into(),
        }
    }

    #[test]
    fn csv_round_trip() {
        let r = row("a", "mpv", "first_frame_ms", "412.5");
        let text = format!("{HEADER}\n{}\n", to_csv_line(&r));
        assert_eq!(parse_csv(&text), vec![r]);
    }

    #[test]
    fn markdown_pivots_players_into_columns_and_marks_gaps() {
        let rows = vec![
            row("a", CLIP_INFO, "codec", "av1"),
            row("a", CLIP_INFO, "width", "3840"),
            row("a", "mpv", "first_frame_ms", "412.52"),
            row("a", "vlc", "first_frame_ms", "900"),
            row("a", "mpv", "seek_median_ms", "5.5"),
        ];
        let md = markdown(&rows);
        assert!(md.contains("### a"));
        assert!(md.contains("av1 3840x?"));
        assert!(md.contains("| metric | mpv | vlc |"));
        assert!(md.contains("| first_frame_ms | 413 | 900 |"));
        assert!(md.contains("| seek_median_ms | 5.50 | – |"));
    }
}
