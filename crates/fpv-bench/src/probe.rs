//! Ask `ffprobe` what a clip contains (codec, size, frame rate, length).

use std::path::Path;
use std::process::Command;

#[derive(Debug, PartialEq, Clone)]
pub struct ClipInfo {
    pub codec: String,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub duration_s: f64,
}

/// Parse `key=value` lines as printed by `ffprobe -of default=nw=1`.
pub fn parse(text: &str) -> Option<ClipInfo> {
    let get = |key: &str| {
        text.lines()
            .filter_map(|l| l.split_once('='))
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.trim())
    };
    // Frame rate comes as a fraction, e.g. "24000/1001".
    let (num, den) = get("avg_frame_rate")?.split_once('/')?;
    let (num, den): (f64, f64) = (num.parse().ok()?, den.parse().ok()?);
    if den == 0.0 {
        return None;
    }
    Some(ClipInfo {
        codec: get("codec_name")?.to_string(),
        width: get("width")?.parse().ok()?,
        height: get("height")?.parse().ok()?,
        fps: num / den,
        duration_s: get("duration")?.parse().ok()?,
    })
}

pub fn probe(path: &Path) -> Result<ClipInfo, String> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries"])
        .arg("stream=codec_name,width,height,avg_frame_rate:format=duration")
        .args(["-of", "default=nw=1"])
        .arg(path)
        .output()
        .map_err(|e| format!("cannot run ffprobe: {e}"))?;
    parse(&String::from_utf8_lossy(&out.stdout))
        .ok_or_else(|| format!("ffprobe gave no usable video info for {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ffprobe_output() {
        let text =
            "codec_name=av1\nwidth=3840\nheight=2160\navg_frame_rate=24000/1001\nduration=1965.468000\n";
        let info = parse(text).unwrap();
        assert_eq!(info.codec, "av1");
        assert_eq!((info.width, info.height), (3840, 2160));
        assert!((info.fps - 23.976).abs() < 0.001);
        assert_eq!(info.duration_s, 1965.468);
    }

    #[test]
    fn missing_or_broken_fields_give_none() {
        assert_eq!(parse("codec_name=av1\n"), None);
        assert_eq!(
            parse("codec_name=a\nwidth=1\nheight=1\navg_frame_rate=0/0\nduration=1\n"),
            None
        );
    }
}
