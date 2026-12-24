//! The marker protocol: `FPVBENCH <event> key=value key=value ...`
//!
//! Any player that prints such lines can be measured by the harness. The tag
//! may appear anywhere in the line because mpv prefixes script output with
//! the script name.

pub const TAG: &str = "FPVBENCH ";

#[derive(Debug, PartialEq)]
pub struct Marker {
    pub event: String,
    pub fields: Vec<(String, String)>,
}

impl Marker {
    pub fn num(&self, key: &str) -> Option<f64> {
        self.fields
            .iter()
            .find(|(k, _)| k == key)
            .and_then(|(_, v)| v.parse().ok())
    }
}

pub fn parse(line: &str) -> Option<Marker> {
    let rest = &line[line.find(TAG)? + TAG.len()..];
    let mut words = rest.split_whitespace();
    let event = words.next()?.to_string();
    let fields = words
        .filter_map(|w| w.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    Some(Marker { event, fields })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_event_with_fields_behind_a_prefix() {
        let m = parse("[mpv_probe] FPVBENCH stats drop_vo=3 avsync=-0.012").unwrap();
        assert_eq!(m.event, "stats");
        assert_eq!(m.num("drop_vo"), Some(3.0));
        assert_eq!(m.num("avsync"), Some(-0.012));
        assert_eq!(m.num("missing"), None);
    }

    #[test]
    fn parses_bare_event() {
        assert_eq!(parse("FPVBENCH first_frame").unwrap().event, "first_frame");
    }

    #[test]
    fn ignores_other_lines() {
        assert_eq!(parse("AO: [pipewire] 48000Hz stereo"), None);
        assert_eq!(parse("FPVBENCH "), None);
    }
}
