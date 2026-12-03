//! Media helpers: EXIF and probe metadata, subtitle sidecars, SRT to VTT.
//!
//! Everything here except [`probe_video`] is synchronous; async callers wrap it in
//! `spawn_blocking`.

use std::io::BufReader;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use exif::{In, Tag, Value};
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use serde::Serialize;
use serde_json::{Map, Value as Json};
use tokio::io::AsyncReadExt;

/// How long ffprobe may run before it is killed.
pub const FFPROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Input options for every ffmpeg and ffprobe run on a served file. Only plain local file
/// reads and the demuxers of serv's video kinds are allowed, so a crafted "video" (an HLS or
/// ffconcat playlist, for one) can't pull in files outside the root or reach the network.
pub const FFMPEG_INPUT_GUARD: [&str; 4] = [
    "-protocol_whitelist",
    "file",
    "-format_whitelist",
    "mov,matroska,ogg,avi",
];

/// Characters escaped in one path segment of a URL path or a query value.
const SEGMENT: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'&')
    .add(b'+')
    .add(b'=')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}')
    .add(b'\\')
    .add(b'^')
    .add(b'|')
    .add(b'[')
    .add(b']')
    .add(b'/');

/// Percent-encodes a decoded root-relative path segment by segment, keeping the `/`s.
pub fn encode_path(rel: &str) -> String {
    rel.split('/')
        .map(|s| utf8_percent_encode(s, SEGMENT).to_string())
        .collect::<Vec<_>>()
        .join("/")
}

// ---------------------------------------------------------------------------------------------
// Image metadata
// ---------------------------------------------------------------------------------------------

/// `{width?, height?, exif: {label: value}|null, orientation?}` for an image file.
pub fn image_meta(path: &Path) -> Map<String, Json> {
    let mut out = Map::new();
    if let Ok((w, h)) = image::image_dimensions(path) {
        out.insert("width".into(), w.into());
        out.insert("height".into(), h.into());
    }
    let exif = std::fs::File::open(path).ok().and_then(|f| {
        exif::Reader::new()
            .read_from_container(&mut BufReader::new(f))
            .ok()
    });
    match exif {
        Some(exif) => {
            let (fields, orientation) = exif_fields(&exif);
            out.insert(
                "exif".into(),
                if fields.is_empty() {
                    Json::Null
                } else {
                    Json::Object(fields)
                },
            );
            if let Some(o) = orientation {
                out.insert("orientation".into(), o.into());
            }
        }
        None => {
            out.insert("exif".into(), Json::Null);
        }
    }
    out
}

/// The display fields and the raw orientation number.
fn exif_fields(exif: &exif::Exif) -> (Map<String, Json>, Option<u32>) {
    let mut m = Map::new();
    let mut put = |k: &str, v: Option<String>| {
        if let Some(v) = v.filter(|v| !v.is_empty()) {
            m.insert(k.into(), Json::String(v));
        }
    };

    let make = ascii(exif, Tag::Make);
    let model = ascii(exif, Tag::Model);
    put("Camera", camera_name(make.as_deref(), model.as_deref()));
    let lens = ascii(exif, Tag::LensModel).or_else(|| ascii(exif, Tag::LensMake));
    put("Lens", lens);
    let date = ascii(exif, Tag::DateTimeOriginal).or_else(|| ascii(exif, Tag::DateTime));
    put("Date taken", date.map(|d| format_exif_date(&d)));
    put(
        "Exposure",
        rational(exif, Tag::ExposureTime).map(format_exposure),
    );
    put(
        "Aperture",
        rational(exif, Tag::FNumber).map(|f| format!("f/{}", trim_float(f, 1))),
    );
    let iso = uint(exif, Tag::PhotographicSensitivity);
    put("ISO", iso.map(|n| n.to_string()));
    put(
        "Focal length",
        rational(exif, Tag::FocalLength).map(|f| format!("{} mm", trim_float(f, 1))),
    );
    put(
        "GPS",
        gps(exif).map(|(lat, lon)| format!("{lat:.6}, {lon:.6}")),
    );

    (m, uint(exif, Tag::Orientation))
}

fn field(exif: &exif::Exif, tag: Tag) -> Option<&exif::Field> {
    exif.get_field(tag, In::PRIMARY)
}

fn ascii(exif: &exif::Exif, tag: Tag) -> Option<String> {
    match &field(exif, tag)?.value {
        Value::Ascii(parts) => {
            let s = parts
                .iter()
                .map(|p| {
                    String::from_utf8_lossy(p)
                        .trim_matches(['\0', ' '])
                        .to_string()
                })
                .filter(|p| !p.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            (!s.is_empty()).then_some(s)
        }
        _ => None,
    }
}

fn rational(exif: &exif::Exif, tag: Tag) -> Option<f64> {
    match &field(exif, tag)?.value {
        Value::Rational(v) => v.first().filter(|r| r.denom != 0).map(|r| r.to_f64()),
        Value::SRational(v) => v.first().filter(|r| r.denom != 0).map(|r| r.to_f64()),
        _ => None,
    }
}

fn uint(exif: &exif::Exif, tag: Tag) -> Option<u32> {
    field(exif, tag)?.value.get_uint(0)
}

fn camera_name(make: Option<&str>, model: Option<&str>) -> Option<String> {
    match (make, model) {
        (Some(make), Some(model)) => {
            // Many cameras repeat the make in the model ("Canon" + "Canon EOS R5").
            if model.to_lowercase().starts_with(&make.to_lowercase()) {
                Some(model.to_string())
            } else {
                Some(format!("{make} {model}"))
            }
        }
        (Some(one), None) | (None, Some(one)) => Some(one.to_string()),
        (None, None) => None,
    }
}

/// `2024:01:02 03:04:05` -> `2024-01-02 03:04:05`.
fn format_exif_date(d: &str) -> String {
    match d.split_once(' ') {
        Some((date, time)) if date.len() == 10 => format!("{} {time}", date.replace(':', "-")),
        _ => d.to_string(),
    }
}

fn format_exposure(secs: f64) -> String {
    if secs <= 0.0 {
        return format!("{secs} s");
    }
    if secs < 1.0 {
        format!("1/{} s", (1.0 / secs).round())
    } else {
        format!("{} s", trim_float(secs, 1))
    }
}

/// Formats with at most `places` decimals and no trailing zeros.
fn trim_float(v: f64, places: usize) -> String {
    let s = format!("{v:.places$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

fn gps(exif: &exif::Exif) -> Option<(f64, f64)> {
    let coord = |tag: Tag, ref_tag: Tag, neg: &str| -> Option<f64> {
        let Value::Rational(v) = &field(exif, tag)?.value else {
            return None;
        };
        if v.len() < 3 || v.iter().any(|r| r.denom == 0) {
            return None;
        }
        let deg = v[0].to_f64() + v[1].to_f64() / 60.0 + v[2].to_f64() / 3600.0;
        let sign = match ascii(exif, ref_tag) {
            Some(r) if r.eq_ignore_ascii_case(neg) => -1.0,
            _ => 1.0,
        };
        Some(sign * deg)
    };
    let lat = coord(Tag::GPSLatitude, Tag::GPSLatitudeRef, "S")?;
    let lon = coord(Tag::GPSLongitude, Tag::GPSLongitudeRef, "W")?;
    Some((lat, lon))
}

// ---------------------------------------------------------------------------------------------
// Video metadata
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoMeta {
    pub codec: Option<String>,
    pub width: Option<u64>,
    pub height: Option<u64>,
    pub duration_ms: Option<u64>,
}

/// Runs ffprobe on `path` and returns the first video stream's codec and size, plus the
/// container duration. `None` when ffprobe fails, times out, or finds no video stream.
pub async fn probe_video(ffprobe: &Path, path: &Path) -> Option<VideoMeta> {
    let mut cmd = tokio::process::Command::new(ffprobe);
    cmd.args([
        "-v",
        "quiet",
        "-print_format",
        "json",
        "-show_streams",
        "-show_format",
    ])
    .args(FFMPEG_INPUT_GUARD)
    .arg(path)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null())
    .kill_on_drop(true);
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let work = async {
        let mut out = Vec::new();
        let (read, status) = tokio::join!(stdout.read_to_end(&mut out), child.wait());
        read.ok()?;
        status.ok()?.success().then_some(out)
    };
    let out = match tokio::time::timeout(FFPROBE_TIMEOUT, work).await {
        Ok(out) => out?,
        Err(_) => {
            tracing::warn!("ffprobe timed out on {}", path.display());
            let _ = child.start_kill();
            return None;
        }
    };
    parse_probe(&out)
}

/// Parses ffprobe's `-print_format json -show_streams -show_format` output.
pub fn parse_probe(json: &[u8]) -> Option<VideoMeta> {
    let v: Json = serde_json::from_slice(json).ok()?;
    let stream = v
        .get("streams")?
        .as_array()?
        .iter()
        .find(|s| s.get("codec_type").and_then(Json::as_str) == Some("video"))?;
    let secs = |o: Option<&Json>| -> Option<f64> {
        o?.as_str()?
            .parse::<f64>()
            .ok()
            .filter(|s| s.is_finite() && *s >= 0.0)
    };
    let duration = secs(v.get("format").and_then(|f| f.get("duration")))
        .or_else(|| secs(stream.get("duration")));
    Some(VideoMeta {
        codec: stream
            .get("codec_name")
            .and_then(Json::as_str)
            .map(str::to_owned),
        width: stream.get("width").and_then(Json::as_u64),
        height: stream.get("height").and_then(Json::as_u64),
        duration_ms: duration.map(|s| (s * 1000.0).round() as u64),
    })
}

// ---------------------------------------------------------------------------------------------
// Subtitle sidecars
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SubFormat {
    Vtt,
    Srt,
}

/// What a sidecar file name says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sidecar {
    pub lang: Option<String>,
    /// `forced` or `sdh`.
    pub flag: Option<String>,
    pub format: SubFormat,
}

impl Sidecar {
    /// "English", "English (Forced)", "Subtitles", or the code for unknown languages.
    pub fn label(&self) -> String {
        let base = match &self.lang {
            Some(code) => language_name(code)
                .map(str::to_owned)
                .unwrap_or_else(|| code.clone()),
            None => "Subtitles".to_string(),
        };
        match self.flag.as_deref() {
            Some("forced") => format!("{base} (Forced)"),
            Some("sdh") => format!("{base} (SDH)"),
            _ => base,
        }
    }
}

/// Matches `candidate` as a sidecar of the video named `video`, case-insensitively:
/// `<stem>.srt|vtt`, `<stem>.<lang>.srt|vtt`, `<stem>.<lang>.<forced|sdh>.srt|vtt`.
pub fn match_sidecar(video: &str, candidate: &str) -> Option<Sidecar> {
    let stem = video.rsplit_once('.').map_or(video, |(s, _)| s);
    if stem.is_empty() || candidate.len() <= stem.len() {
        return None;
    }
    let (head, rest) = candidate.split_at_checked(stem.len())?;
    if head.to_lowercase() != stem.to_lowercase() {
        return None;
    }
    let rest = rest.strip_prefix('.')?;
    let (middle, ext) = match rest.rsplit_once('.') {
        Some((m, e)) => (Some(m), e),
        None => (None, rest),
    };
    let format = match ext.to_ascii_lowercase().as_str() {
        "vtt" => SubFormat::Vtt,
        "srt" => SubFormat::Srt,
        _ => return None,
    };
    let Some(middle) = middle else {
        return Some(Sidecar {
            lang: None,
            flag: None,
            format,
        });
    };
    let (lang, flag) = match middle.rsplit_once('.') {
        Some((lang, flag)) => {
            let flag = flag.to_ascii_lowercase();
            if flag != "forced" && flag != "sdh" {
                return None;
            }
            (lang, Some(flag))
        }
        None => (middle, None),
    };
    if !is_lang_code(lang) {
        return None;
    }
    Some(Sidecar {
        lang: Some(lang.to_string()),
        flag,
        format,
    })
}

/// A BCP 47-ish tag: a 2 or 3 letter primary code, then optional `-`/`_` subtags.
fn is_lang_code(s: &str) -> bool {
    let mut parts = s.split(['-', '_']);
    let primary = parts.next().unwrap_or("");
    (2..=3).contains(&primary.len())
        && primary.bytes().all(|b| b.is_ascii_alphabetic())
        && parts.all(|p| (1..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// The English name of a common ISO 639-1 or 639-2 code, ignoring any region subtag.
pub fn language_name(code: &str) -> Option<&'static str> {
    let primary = code.split(['-', '_']).next()?.to_ascii_lowercase();
    let name = match primary.as_str() {
        "en" | "eng" => "English",
        "es" | "spa" => "Spanish",
        "fr" | "fre" | "fra" => "French",
        "de" | "ger" | "deu" => "German",
        "it" | "ita" => "Italian",
        "pt" | "por" => "Portuguese",
        "nl" | "dut" | "nld" => "Dutch",
        "sv" | "swe" => "Swedish",
        "no" | "nor" | "nb" | "nob" | "nn" | "nno" => "Norwegian",
        "da" | "dan" => "Danish",
        "fi" | "fin" => "Finnish",
        "is" | "ice" | "isl" => "Icelandic",
        "pl" | "pol" => "Polish",
        "cs" | "cze" | "ces" => "Czech",
        "sk" | "slo" | "slk" => "Slovak",
        "sl" | "slv" => "Slovenian",
        "hu" | "hun" => "Hungarian",
        "ro" | "rum" | "ron" => "Romanian",
        "bg" | "bul" => "Bulgarian",
        "hr" | "hrv" => "Croatian",
        "sr" | "srp" => "Serbian",
        "uk" | "ukr" => "Ukrainian",
        "ru" | "rus" => "Russian",
        "el" | "gre" | "ell" => "Greek",
        "tr" | "tur" => "Turkish",
        "ar" | "ara" => "Arabic",
        "he" | "heb" => "Hebrew",
        "fa" | "per" | "fas" => "Persian",
        "hi" | "hin" => "Hindi",
        "bn" | "ben" => "Bengali",
        "ta" | "tam" => "Tamil",
        "te" | "tel" => "Telugu",
        "ur" | "urd" => "Urdu",
        "th" | "tha" => "Thai",
        "vi" | "vie" => "Vietnamese",
        "id" | "ind" => "Indonesian",
        "ms" | "may" | "msa" => "Malay",
        "tl" | "tgl" | "fil" => "Filipino",
        "zh" | "chi" | "zho" => "Chinese",
        "ja" | "jpn" => "Japanese",
        "ko" | "kor" => "Korean",
        "ca" | "cat" => "Catalan",
        "eu" | "baq" | "eus" => "Basque",
        "gl" | "glg" => "Galician",
        "et" | "est" => "Estonian",
        "lv" | "lav" => "Latvian",
        "lt" | "lit" => "Lithuanian",
        "ga" | "gle" => "Irish",
        "cy" | "wel" | "cym" => "Welsh",
        "af" | "afr" => "Afrikaans",
        "sw" | "swa" => "Swahili",
        "la" | "lat" => "Latin",
        _ => return None,
    };
    Some(name)
}

// ---------------------------------------------------------------------------------------------
// SRT to VTT
// ---------------------------------------------------------------------------------------------

/// Decodes subtitle bytes: a BOM wins, then UTF-8, then Windows-1252.
pub fn decode_text(bytes: &[u8]) -> String {
    if let Some((enc, bom_len)) = encoding_rs::Encoding::for_bom(bytes) {
        let (text, _) = enc.decode_without_bom_handling(&bytes[bom_len..]);
        return text.into_owned();
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_owned(),
        Err(_) => {
            let (text, _) = encoding_rs::WINDOWS_1252.decode_without_bom_handling(bytes);
            text.into_owned()
        }
    }
}

/// Converts SRT bytes to a WebVTT document.
pub fn srt_to_vtt(bytes: &[u8]) -> String {
    let text = decode_text(bytes).replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::from("WEBVTT\n\n");
    let mut blank_run = true;
    for line in text.split('\n') {
        let trimmed = line.trim_end();
        if trimmed.trim().is_empty() {
            if !blank_run {
                out.push('\n');
                blank_run = true;
            }
            continue;
        }
        let converted = if let Some(ts) = timing_line(trimmed) {
            ts
        } else {
            let cleaned = clean_cue_text(trimmed);
            if cleaned.trim().is_empty() {
                // A line holding only override tags would otherwise end the cue early.
                continue;
            }
            cleaned
        };
        out.push_str(&converted);
        out.push('\n');
        blank_run = false;
    }
    if !out.ends_with("\n\n") && out.len() > "WEBVTT\n\n".len() {
        out.push('\n');
    }
    out
}

/// `00:00:01,000 --> 00:00:02,500 X1:...` -> `00:00:01.000 --> 00:00:02.500`.
fn timing_line(line: &str) -> Option<String> {
    let (start, end) = line.split_once("-->")?;
    let start = normalize_timestamp(start.trim())?;
    let end = normalize_timestamp(end.split_whitespace().next()?)?;
    Some(format!("{start} --> {end}"))
}

/// `H:MM:SS,mmm` -> `HH:MM:SS.mmm`, also accepting `.` and short fractions.
fn normalize_timestamp(ts: &str) -> Option<String> {
    let ts = ts.replace(',', ".");
    let (clock, frac) = ts.split_once('.').unwrap_or((&ts, "0"));
    if frac.is_empty() || frac.len() > 3 || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let parts: Vec<&str> = clock.split(':').collect();
    let nums: Option<Vec<u32>> = parts
        .iter()
        .map(|p| {
            (!p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
                .then(|| p.parse().ok())
                .flatten()
        })
        .collect();
    let (h, m, s) = match nums?.as_slice() {
        [h, m, s] => (*h, *m, *s),
        [m, s] => (0, *m, *s),
        _ => return None,
    };
    let ms: u32 = format!("{frac:0<3}").parse().ok()?;
    Some(format!("{h:02}:{m:02}:{s:02}.{ms:03}"))
}

/// Keeps `<i>`, `<b>`, `<u>`, strips other tags and ASS `{\...}` overrides, and escapes
/// what WebVTT would misread.
fn clean_cue_text(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(c) = rest.chars().next() {
        if c == '{'
            && rest[1..].starts_with('\\')
            && let Some(end) = rest.find('}')
        {
            rest = &rest[end + 1..];
            continue;
        }
        if c == '<' {
            if let Some(end) = rest.find('>') {
                let inner = &rest[1..end];
                let name = inner.strip_prefix('/').unwrap_or(inner);
                let is_tag = name
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_ascii_alphabetic());
                if is_tag {
                    let lower = name.to_ascii_lowercase();
                    if matches!(lower.as_str(), "i" | "b" | "u") {
                        out.push('<');
                        if inner.starts_with('/') {
                            out.push('/');
                        }
                        out.push_str(&lower);
                        out.push('>');
                    }
                    rest = &rest[end + 1..];
                    continue;
                }
            }
            out.push_str("&lt;");
            rest = &rest[1..];
            continue;
        }
        if c == '>' {
            out.push_str("&gt;");
            rest = &rest[1..];
            continue;
        }
        if c == '&' && !starts_with_entity(rest) {
            out.push_str("&amp;");
            rest = &rest[1..];
            continue;
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// Whether `s` (starting at `&`) begins an HTML character reference like `&amp;` or `&#233;`.
fn starts_with_entity(s: &str) -> bool {
    let body = &s[1..];
    let Some(end) = body.find(';') else {
        return false;
    };
    let name = &body[..end];
    (1..=10).contains(&name.len())
        && (name.bytes().all(|b| b.is_ascii_alphanumeric())
            || name
                .strip_prefix('#')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps() {
        assert_eq!(
            normalize_timestamp("00:00:01,000").as_deref(),
            Some("00:00:01.000")
        );
        assert_eq!(
            normalize_timestamp("1:02:03,5").as_deref(),
            Some("01:02:03.500")
        );
        assert_eq!(
            normalize_timestamp("02:03.250").as_deref(),
            Some("00:02:03.250")
        );
        assert_eq!(normalize_timestamp("abc"), None);
    }

    #[test]
    fn cue_text() {
        assert_eq!(
            clean_cue_text("{\\an8}<I>Hi</I> & <font color=red>x</font>"),
            "<i>Hi</i> &amp; x"
        );
        assert_eq!(clean_cue_text("a < b &amp; c"), "a &lt; b &amp; c");
        assert_eq!(clean_cue_text("go --> there"), "go --&gt; there");
        assert_eq!(clean_cue_text("a < b > c <3"), "a &lt; b &gt; c &lt;3");
    }

    #[test]
    fn exposure() {
        assert_eq!(format_exposure(1.0 / 250.0), "1/250 s");
        assert_eq!(format_exposure(2.0), "2 s");
        assert_eq!(trim_float(2.80, 1), "2.8");
        assert_eq!(trim_float(50.0, 1), "50");
    }
}
