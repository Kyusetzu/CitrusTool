//! What every front end of CitrusTool-Video shows the same way: the words for screens and eyes,
//! times as typed, and where the videos of a project go.

use std::path::{Path, PathBuf};

use citrustool_video::film::{Eye, Film, Look};

/// The name of screen `i` of `count`: the console has one above the other.
pub fn screen_word(i: usize, count: usize) -> String {
    match (i, count) {
        (0, 2) => "Upper screen".into(),
        (1, 2) => "Lower screen".into(),
        _ => format!("Screen {}", i + 1),
    }
}

/// "Left eye", "Right eye", "Both eyes".
pub fn eye_word(eye: Eye) -> &'static str {
    match eye {
        Eye::Left => "Left eye",
        Eye::Right => "Right eye",
        Eye::Both => "Both eyes",
    }
}

pub fn parse_eye(text: &str) -> Option<Eye> {
    match text {
        "left" => Some(Eye::Left),
        "right" => Some(Eye::Right),
        "both" => Some(Eye::Both),
        _ => None,
    }
}

/// A time as typed, in seconds: "12.5" or "1:02.250".
pub fn parse_seconds(text: &str) -> Option<f64> {
    let (minutes, seconds) = match text.trim().split_once(':') {
        Some((m, s)) => (m.parse::<u32>().ok()?, s),
        None => (0, text.trim()),
    };
    let seconds: f64 = seconds.parse().ok()?;
    (seconds.is_finite() && seconds >= 0.0).then_some(f64::from(minutes) * 60.0 + seconds)
}

/// "0:12.250" for a time in seconds.
pub fn clock(seconds: f64) -> String {
    let ms = (seconds.max(0.0) * 1000.0).round() as u64;
    format!("{}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
}

/// Where the video at `path` of a project goes in the folder `out`, as an AVI.
pub fn avi_path(out: &Path, path: &str) -> PathBuf {
    let plain = path.replace("::", "/");
    let stem = match plain.rsplit_once('/') {
        Some((dir, name)) => {
            let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
            format!("{dir}/{stem}")
        }
        None => plain.rsplit_once('.').map_or(&*plain, |(s, _)| s).into(),
    };
    out.join(format!("{stem}.avi"))
}

/// "400 x 240, 1:02.033" and what is shown of a video with more to choose from.
pub fn saved(film: &Film, look: Look) -> String {
    let (width, height) = film.size(look);
    let mut line = format!("{width} x {height}, {}", clock(film.length()));
    if film.screens().len() > 1 {
        line.push_str(&match look.screen {
            Some(i) => format!(", {}", screen_word(i, film.screens().len()).to_lowercase()),
            None => ", all screens".into(),
        });
    }
    if film.two_eyes() {
        line.push_str(&format!(", {}", eye_word(look.eye).to_lowercase()));
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_places() {
        assert_eq!(parse_seconds("12.5"), Some(12.5));
        assert_eq!(parse_seconds(" 1:02.250"), Some(62.25));
        for wrong in ["", "-1", "x", "1:x", "inf", "1:2:3"] {
            assert_eq!(parse_seconds(wrong), None, "{wrong}");
        }
        assert_eq!(clock(62.25), "1:02.250");
        let out = Path::new("out");
        let at = |path| avi_path(out, path);
        assert_eq!(
            at("0000/romfs/Movie/fs1.dat"),
            out.join("0000/romfs/Movie/fs1.avi")
        );
        assert_eq!(
            at("0000/romfs/a.garc::3::x"),
            out.join("0000/romfs/a.garc/3/x.avi")
        );
    }
}
