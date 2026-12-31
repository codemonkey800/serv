//! Media helpers: EXIF and probe metadata, subtitle sidecars, SRT to VTT.
//!
//! A served file is read through the handle that was opened for it, never reopened by name:
//! image metadata takes that handle, and ffmpeg and ffprobe take it as a [`ToolInput`].
//!
//! Everything here except [`probe_video`] is synchronous; async callers wrap it in
//! `spawn_blocking`.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use exif::{In, Tag, Value};
use image::{ImageFormat, ImageReader};
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use serde::Serialize;
use serde_json::{Map, Value as Json};
use tokio::io::AsyncReadExt;
use tokio::sync::Semaphore;

/// Maximum number of concurrent blocking subtitle conversions.
const SRT_CONCURRENCY: usize = 2;
/// Maximum number of concurrent blocking image metadata reads.
const EXIF_CONCURRENCY: usize = 2;

/// Shared limits for blocking media work.
#[derive(Clone)]
pub struct Media {
    pub(crate) srt: Arc<Semaphore>,
    pub(crate) exif: Arc<Semaphore>,
}

impl Default for Media {
    fn default() -> Self {
        Self {
            srt: Arc::new(Semaphore::new(SRT_CONCURRENCY)),
            exif: Arc::new(Semaphore::new(EXIF_CONCURRENCY)),
        }
    }
}

/// How long ffprobe may run before it is killed.
pub const FFPROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Input options for every ffmpeg and ffprobe run on a served video file. Only plain local
/// file reads and the demuxers of serv's video kinds are allowed, so a crafted "video" (an HLS
/// or ffconcat playlist, for one) can't pull in files outside the root or reach the network.
pub const FFMPEG_INPUT_GUARD: [&str; 4] = [
    "-protocol_whitelist",
    "file",
    "-format_whitelist",
    "mov,matroska,ogg,avi",
];

/// Input options for ffmpeg runs on a served audio file. Only plain local file reads and the
/// demuxers of serv's audio kinds are allowed, so a playlist under an audio name can't pull in
/// other files.
pub const FFMPEG_AUDIO_INPUT_GUARD: [&str; 4] = [
    "-protocol_whitelist",
    "file",
    "-format_whitelist",
    "mp3,mov,flac,ogg,wav,aac,matroska",
];

/// A served file handed to ffmpeg or ffprobe: the file that was opened, not its name.
///
/// On Unix the tool reads it as its stdin. Elsewhere the tool gets the path, while this value
/// keeps the checked handle open.
#[derive(Debug)]
pub struct ToolInput {
    file: File,
    path: PathBuf,
}

impl ToolInput {
    /// `file` is the opened file, `path` the canonical path it was opened at.
    pub fn new(file: File, path: PathBuf) -> ToolInput {
        ToolInput { file, path }
    }

    /// The argument that names the input. Unix: `/dev/stdin`. Elsewhere: the path.
    pub fn arg(&self) -> &OsStr {
        if cfg!(unix) {
            OsStr::new("/dev/stdin")
        } else {
            self.path.as_os_str()
        }
    }

    /// The tool's stdin. Unix: the file, rewound to its start. Elsewhere: nothing.
    ///
    /// The tool may share the file's read position, so only one tool at a time may run on a
    /// `ToolInput`.
    pub fn stdin(&self) -> io::Result<Stdio> {
        if cfg!(unix) {
            (&self.file).seek(SeekFrom::Start(0))?;
            Ok(Stdio::from(self.file.try_clone()?))
        } else {
            Ok(Stdio::null())
        }
    }

    /// The canonical path the file was opened at, for log lines and for what its extension
    /// says. It is not what the tool opens on Unix.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether the file starts with an ID3v2 tag. Call it while no tool runs on this input.
    pub fn starts_with_id3(&self) -> bool {
        let mut magic = [0; 3];
        let mut file = &self.file;
        file.seek(SeekFrom::Start(0))
            .and_then(|_| file.read_exact(&mut magic))
            .is_ok()
            && &magic == b"ID3"
    }
}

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

/// Maximum source size for EXIF extraction. Dimensions are still reported when available.
const MAX_EXIF_BYTES: u64 = 16 * 1024 * 1024;

/// `{width?, height?, exif: {label: value}|null, orientation?}` for an opened image file.
/// `name` only picks the image format, by its extension.
pub fn image_meta(file: &File, name: &Path) -> Map<String, Json> {
    let mut out = Map::new();
    let mut reader = ImageReader::new(BufReader::new(file));
    if let Ok(format) = ImageFormat::from_path(name) {
        reader.set_format(format);
    }
    if let Ok((w, h)) = reader.into_dimensions() {
        out.insert("width".into(), w.into());
        out.insert("height".into(), h.into());
    }
    let exif = read_exif(file);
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

/// The EXIF block of `file`, read from its start. `None` when absent, unreadable or over the
/// size limit.
fn read_exif(mut file: &File) -> Option<exif::Exif> {
    file.seek(SeekFrom::Start(0)).ok()?;
    if file.metadata().ok()?.len() > MAX_EXIF_BYTES {
        return None;
    }
    // Bound the actual read even if the opened file grows after the size check.
    let mut bytes = Vec::new();
    Read::take(file, MAX_EXIF_BYTES)
        .read_to_end(&mut bytes)
        .ok()?;
    exif::Reader::new()
        .read_from_container(&mut Cursor::new(bytes))
        .ok()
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

/// Maximum stdout size accepted from a metadata probe.
const MAX_PROBE_BYTES: usize = 1024 * 1024;

/// Runs ffprobe on `input` and returns the first video stream's codec and size, plus the
/// container duration. `None` when ffprobe fails, times out, exceeds the output limit, or
/// finds no video stream.
pub async fn probe_video(ffprobe: &Path, input: &ToolInput) -> Option<VideoMeta> {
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
    .arg(input.arg())
    .stdin(input.stdin().ok()?)
    .stdout(Stdio::piped())
    .stderr(Stdio::null())
    .kill_on_drop(true);
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?.take(MAX_PROBE_BYTES as u64 + 1);
    let work = async {
        let mut out = Vec::new();
        stdout.read_to_end(&mut out).await.ok()?;
        if out.len() > MAX_PROBE_BYTES {
            // Returning drops and kills the child, even if it is still writing.
            return None;
        }
        child.wait().await.ok()?.success().then_some(out)
    };
    let out = match tokio::time::timeout(FFPROBE_TIMEOUT, work).await {
        Ok(out) => out?,
        Err(_) => {
            tracing::warn!("ffprobe timed out on {}", input.path().display());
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

/// Maximum UTF-8 input bytes kept per SRT line, before WebVTT escaping.
const MAX_SRT_LINE_BYTES: usize = 8 * 1024;

/// Converts SRT bytes to a WebVTT document.
pub fn srt_to_vtt(bytes: &[u8]) -> String {
    let text = decode_text(bytes).replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::from("WEBVTT\n\n");
    let mut blank_run = true;
    for line in text.split('\n') {
        let line = &line[..line.floor_char_boundary(MAX_SRT_LINE_BYTES)];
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
    // A successful search consumes its delimiter. A failed one rules out that delimiter
    // for the rest of the line.
    let mut can_close_override = true;
    let mut can_close_tag = true;
    while let Some(c) = rest.chars().next() {
        if c == '{' && can_close_override && rest[1..].starts_with('\\') {
            if let Some(end) = rest.find('}') {
                rest = &rest[end + 1..];
                continue;
            }
            can_close_override = false;
        }
        if c == '<' {
            let inner = &rest[1..];
            let name = inner.strip_prefix('/').unwrap_or(inner);
            if can_close_tag && name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) {
                if let Some((name, suffix)) = name.split_once('>') {
                    let lower = name.to_ascii_lowercase();
                    if matches!(lower.as_str(), "i" | "b" | "u") {
                        out.push('<');
                        if inner.starts_with('/') {
                            out.push('/');
                        }
                        out.push_str(&lower);
                        out.push('>');
                    }
                    rest = suffix;
                    continue;
                }
                can_close_tag = false;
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
    /// Maximum bytes between the ampersand and semicolon of a recognized reference.
    const MAX_ENTITY_NAME_BYTES: usize = 10;

    let body = &s[1..];
    let Some(end) = body
        .bytes()
        .take(MAX_ENTITY_NAME_BYTES + 1)
        .position(|byte| byte == b';')
    else {
        return false;
    };
    let name = &body[..end];
    !name.is_empty()
        && (name.bytes().all(|b| b.is_ascii_alphanumeric())
            || name
                .strip_prefix('#')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_video_rejects_oversized_stdout() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let probe = dir.path().join("probe");
        std::fs::write(&probe, "#!/bin/sh\nfor path do :; done\ncat \"$path\"\n").unwrap();
        std::fs::set_permissions(&probe, std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.path().join("report.json");
        let mut report = br#"{"streams":[{"codec_type":"video","width":64}]}"#.to_vec();
        std::fs::write(&path, &report).unwrap();
        let open = || ToolInput::new(File::open(&path).unwrap(), path.clone());
        assert_eq!(probe_video(&probe, &open()).await.unwrap().width, Some(64));

        // Trailing JSON whitespace keeps the report valid at either size.
        report.resize(1024 * 1024 + 1, b' ');
        std::fs::write(&path, report).unwrap();
        assert_eq!(probe_video(&probe, &open()).await, None);
    }

    #[test]
    fn image_meta_reads_the_opened_file() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/exif.jpg");
        let meta = image_meta(&File::open(&path).unwrap(), &path);
        let (width, height) = image::image_dimensions(&path).unwrap();
        assert_eq!(meta["width"], width);
        assert_eq!(meta["height"], height);
        let exif = &meta["exif"];
        assert_eq!(exif["Camera"], "Canon EOS R5");
        assert_eq!(exif["Lens"], "EF50mm f/1.8 STM");
        assert_eq!(exif["Date taken"], "2024-05-06 07:08:09");
        assert_eq!(exif["GPS"], "37.775000, -122.416667");
    }

    #[test]
    fn image_meta_of_a_non_image_has_only_empty_exif() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.png");
        std::fs::write(&path, b"not an image").unwrap();
        let meta = image_meta(&File::open(&path).unwrap(), &path);
        assert_eq!(Json::Object(meta), serde_json::json!({ "exif": null }));
    }

    #[test]
    fn srt_caps_long_cue_lines() {
        let srt = format!(
            "1\n00:00:01,000 --> 00:00:02,000\n{}\n",
            "<{".repeat(512 * 1024)
        );
        let start = std::time::Instant::now();
        let vtt = srt_to_vtt(srt.as_bytes());
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "conversion took {:?}",
            start.elapsed()
        );
        assert_eq!(vtt.lines().nth(4).unwrap().len(), 5 * 4096);
    }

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
