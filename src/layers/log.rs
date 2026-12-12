//! The request log: formats, variables, rendering and the layer.
//!
//! A [`LogFormat`] is parsed once from `--log-format`. It is one of the `default` line (what serv
//! has always written), `off`, `json`, or a template of literal text and `$variables` (the
//! `common` and `combined` presets are templates). A finished request is described by a
//! [`Record`], and [`LogFormat::render`] turns it into one line, with no I/O.
//!
//! Nothing here reads `Authorization`. The user name is the verified one in the
//! [`CallerSlot`](super::CallerSlot), and the `--random-route` secret is hidden by a [`Mask`]
//! before any client-supplied value is formatted.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use axum::Router;
use axum::body::Body;
use axum::extract::{ConnectInfo, Request};
use axum::http::{HeaderMap, HeaderName, Method, Version, header};
use axum::middleware::{self, Next};
use axum::response::Response;
use chrono::{DateTime, FixedOffset, Local, TimeZone, Utc};
use hyper::body::{Bytes, Frame, SizeHint};
use serde::Serialize;

use super::CallerSlot;
use crate::config::Config;

/// The `common` preset, as a template.
const COMMON: &str =
    "$remote_addr - $remote_user [$time_local] \"$request\" $status $body_bytes_sent";

/// The `combined` preset: `common` plus the referrer and user agent.
const COMBINED: &str = concat!(
    "$remote_addr - $remote_user [$time_local] \"$request\" $status $body_bytes_sent",
    " \"$http_referer\" \"$http_user_agent\""
);

/// The preset names, for error messages.
pub const PRESETS: [&str; 5] = ["default", "common", "combined", "json", "off"];

/// The variable names, for error messages. `http_<name>` stands for any request header.
pub const VARIABLES: [&str; 14] = [
    "remote_addr",
    "remote_user",
    "time_local",
    "time_iso8601",
    "request",
    "request_method",
    "request_uri",
    "uri",
    "args",
    "server_protocol",
    "status",
    "body_bytes_sent",
    "request_time",
    "http_<name>",
];

/// Request headers that carry credentials, as variable suffixes. Never logged.
const CREDENTIAL_HEADERS: [&str; 3] = ["authorization", "proxy_authorization", "cookie"];

/// What the log layer prints in place of the `--random-route` secret.
const MASKED: &str = "***";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FormatError {
    #[error(
        "unknown log variable `${name}`; the variables are: {}",
        variable_list()
    )]
    Unknown { name: String },
    #[error("`${name}` is not allowed in a log format: the {header} header carries credentials")]
    Credential { name: String, header: String },
    #[error("a log format has `${{` without a closing `}}`")]
    Unclosed,
    #[error(
        "`{format}` is not a preset and names no `$variable`; the presets are: {}, or write a \
         template such as `$remote_addr $request_method $uri $status`",
        PRESETS.join(", ")
    )]
    NoVariable { format: String },
}

fn variable_list() -> String {
    VARIABLES.map(|v| format!("${v}")).join(", ")
}

/// A parsed `--log-format`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogFormat {
    /// serv's own line: `[date] <ip> <user> "METHOD /path?query" "ua"`.
    Default,
    /// No request log.
    Off,
    /// One JSON object per line.
    Json,
    /// Literal text and variables, from a template or the `common` and `combined` presets.
    Template(Vec<Part>),
}

/// A piece of a template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    Lit(String),
    Var(Var),
}

/// A log variable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Var {
    RemoteAddr,
    RemoteUser,
    TimeLocal,
    TimeIso8601,
    Request,
    RequestMethod,
    RequestUri,
    Uri,
    Args,
    ServerProtocol,
    Status,
    BodyBytesSent,
    RequestTime,
    /// A request header, by its lower-case name with dashes: `user-agent`.
    Http(String),
}

impl Var {
    fn from_name(name: &str) -> Result<Var, FormatError> {
        let var = match name {
            "remote_addr" => Var::RemoteAddr,
            "remote_user" => Var::RemoteUser,
            "time_local" => Var::TimeLocal,
            "time_iso8601" => Var::TimeIso8601,
            "request" => Var::Request,
            "request_method" => Var::RequestMethod,
            "request_uri" => Var::RequestUri,
            "uri" => Var::Uri,
            "args" => Var::Args,
            "server_protocol" => Var::ServerProtocol,
            "status" => Var::Status,
            "body_bytes_sent" => Var::BodyBytesSent,
            "request_time" => Var::RequestTime,
            _ => match name.strip_prefix("http_") {
                Some(rest) if CREDENTIAL_HEADERS.contains(&rest) => {
                    return Err(FormatError::Credential {
                        name: name.to_owned(),
                        header: rest.replace('_', "-"),
                    });
                }
                Some(rest)
                    if !rest.is_empty()
                        && rest
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') =>
                {
                    Var::Http(rest.replace('_', "-"))
                }
                _ => {
                    return Err(FormatError::Unknown {
                        name: name.to_owned(),
                    });
                }
            },
        };
        Ok(var)
    }
}

impl LogFormat {
    /// Parses a `--log-format` value. An absent flag is [`LogFormat::Default`]; the caller
    /// handles `None`. An empty value and `off` turn the log off. A value that is not a preset
    /// is a template, and must name at least one `$variable`.
    pub fn parse(s: &str) -> Result<LogFormat, FormatError> {
        match s {
            "" | "off" => Ok(LogFormat::Off),
            "default" => Ok(LogFormat::Default),
            "json" => Ok(LogFormat::Json),
            "common" => parse_template(COMMON).map(LogFormat::Template),
            "combined" => parse_template(COMBINED).map(LogFormat::Template),
            template => {
                let parts = parse_template(template)?;
                if !parts.iter().any(|p| matches!(p, Part::Var(_))) {
                    return Err(FormatError::NoVariable {
                        format: template.to_owned(),
                    });
                }
                Ok(LogFormat::Template(parts))
            }
        }
    }

    /// The request headers this format reads, so the layer keeps only those per request.
    fn header_names(&self) -> Vec<HeaderName> {
        let names: Vec<&str> = match self {
            LogFormat::Off => Vec::new(),
            LogFormat::Default => vec!["user-agent"],
            LogFormat::Json => vec!["referer", "user-agent"],
            LogFormat::Template(parts) => parts
                .iter()
                .filter_map(|p| match p {
                    Part::Var(Var::Http(name)) => Some(name.as_str()),
                    _ => None,
                })
                .collect(),
        };
        names
            .into_iter()
            .filter_map(|n| HeaderName::from_bytes(n.as_bytes()).ok())
            .collect()
    }

    /// One log line for a finished request, without a newline. `None` when the log is off.
    pub fn render(&self, rec: &Record) -> Option<String> {
        match self {
            LogFormat::Off => None,
            LogFormat::Default => Some(rec.default_line()),
            LogFormat::Json => Some(rec.json_line()),
            LogFormat::Template(parts) => Some(rec.template_line(parts)),
        }
    }
}

/// Splits `s` into literal text and variables: `$name` or `${name}`. A `$` followed by neither
/// a letter nor `{` is a literal `$`.
fn parse_template(s: &str) -> Result<Vec<Part>, FormatError> {
    let mut parts = Vec::new();
    let mut lit = String::new();
    let mut rest = s;
    while let Some(at) = rest.find('$') {
        lit.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let (name, tail) = if let Some(braced) = after.strip_prefix('{') {
            let end = braced.find('}').ok_or(FormatError::Unclosed)?;
            (&braced[..end], &braced[end + 1..])
        } else if after.starts_with(|c: char| c.is_ascii_alphabetic()) {
            let len = after
                .find(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'))
                .unwrap_or(after.len());
            (&after[..len], &after[len..])
        } else {
            lit.push('$');
            rest = after;
            continue;
        };
        let var = Var::from_name(name)?;
        if !lit.is_empty() {
            parts.push(Part::Lit(std::mem::take(&mut lit)));
        }
        parts.push(Part::Var(var));
        rest = tail;
    }
    lit.push_str(rest);
    if !lit.is_empty() {
        parts.push(Part::Lit(lit));
    }
    Ok(parts)
}

/// Hides the `--random-route` secret in client-supplied text.
///
/// Matching is ASCII case-insensitive. A percent-encoded spelling of the secret is not
/// matched: such a request is a 404, and only someone who already holds the secret can send it.
#[derive(Debug, Clone, Default)]
pub struct Mask(Option<String>);

impl Mask {
    /// `None` (or an empty secret) masks nothing.
    pub fn new(secret: Option<&str>) -> Mask {
        Mask(
            secret
                .filter(|s| !s.is_empty())
                .map(str::to_ascii_lowercase),
        )
    }

    /// [`Mask::apply`] for raw bytes, which need not be UTF-8.
    pub fn apply_bytes<'a>(&self, bytes: &'a [u8]) -> Cow<'a, [u8]> {
        let Some(secret) = &self.0 else {
            return Cow::Borrowed(bytes);
        };
        let secret = secret.as_bytes();
        if bytes.len() < secret.len() {
            return Cow::Borrowed(bytes);
        }
        let mut out = Vec::new();
        let mut done = 0;
        let mut at = 0;
        while at + secret.len() <= bytes.len() {
            if bytes[at..at + secret.len()].eq_ignore_ascii_case(secret) {
                out.extend_from_slice(&bytes[done..at]);
                out.extend_from_slice(MASKED.as_bytes());
                at += secret.len();
                done = at;
            } else {
                at += 1;
            }
        }
        if done == 0 {
            return Cow::Borrowed(bytes);
        }
        out.extend_from_slice(&bytes[done..]);
        Cow::Owned(out)
    }

    /// `text` with every spelling of the secret replaced by `***`.
    pub fn apply<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let Some(secret) = &self.0 else {
            return Cow::Borrowed(text);
        };
        if text.len() < secret.len() {
            return Cow::Borrowed(text);
        }
        // ASCII lower-casing keeps every byte offset, so offsets found in `lower` are valid
        // (and on character boundaries, since the secret is ASCII) in `text`.
        let lower = text.to_ascii_lowercase();
        let mut hits = lower.match_indices(secret.as_str()).peekable();
        if hits.peek().is_none() {
            return Cow::Borrowed(text);
        }
        let mut out = String::with_capacity(text.len());
        let mut done = 0;
        for (at, _) in hits {
            out.push_str(&text[done..at]);
            out.push_str(MASKED);
            done = at + secret.len();
        }
        out.push_str(&text[done..]);
        Cow::Owned(out)
    }
}

/// One finished request, as a log line needs it.
pub struct Record<'a> {
    /// When the request arrived.
    pub time: DateTime<FixedOffset>,
    /// `-U`: both time variables, and the default line's date, are in UTC.
    pub utc: bool,
    /// The peer's address; `None` on a Unix socket.
    pub addr: Option<IpAddr>,
    /// `--log-ip`. Only the default format reads it; every other format logs the address
    /// wherever it names `$remote_addr`.
    pub log_ip: bool,
    /// The signed-in user's name.
    pub user: Option<&'a str>,
    pub method: &'a Method,
    /// The path as received, without the query.
    pub path: &'a str,
    /// The query string as received.
    pub query: Option<&'a str>,
    pub version: Version,
    pub status: u16,
    /// Body bytes sent, after compression.
    pub bytes: u64,
    pub elapsed: Duration,
    pub headers: &'a HeaderMap,
    pub mask: &'a Mask,
}

impl Record<'_> {
    /// The path and query as received, with the secret masked.
    fn request_uri(&self) -> String {
        let mut uri = self.mask.apply(self.path).into_owned();
        if let Some(query) = self.query {
            uri.push('?');
            uri.push_str(&self.mask.apply(query));
        }
        uri
    }

    /// A request header's raw bytes, values joined with `, `, masked. `None` when it is absent.
    fn header_bytes(&self, name: &str) -> Option<Vec<u8>> {
        let mut values = self.headers.get_all(name).iter();
        let mut bytes = values.next()?.as_bytes().to_vec();
        for v in values {
            bytes.extend_from_slice(b", ");
            bytes.extend_from_slice(v.as_bytes());
        }
        Some(self.mask.apply_bytes(&bytes).into_owned())
    }

    /// [`Record::header_bytes`] as text, for JSON, which can only hold valid UTF-8: bytes that
    /// are not UTF-8 become U+FFFD.
    fn header(&self, name: &str) -> Option<String> {
        let bytes = self.header_bytes(name)?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn time_local(&self) -> String {
        if self.utc {
            format_clf(&self.time.with_timezone(&Utc))
        } else {
            format_clf(&self.time)
        }
    }

    fn time_iso8601(&self) -> String {
        if self.utc {
            format_iso8601(&self.time.with_timezone(&Utc))
        } else {
            format_iso8601(&self.time)
        }
    }

    /// The seconds the request took, to the millisecond: `0.003`.
    fn request_time(&self) -> String {
        let ms = self.elapsed.as_millis();
        format!("{}.{:03}", ms / 1000, ms % 1000)
    }

    /// A variable's value, or `None` when it has none.
    fn value(&self, var: &Var) -> Option<String> {
        Some(match var {
            Var::RemoteAddr => self.addr?.to_string(),
            Var::RemoteUser => self.user?.to_owned(),
            Var::TimeLocal => self.time_local(),
            Var::TimeIso8601 => self.time_iso8601(),
            Var::Request => format!("{} {} {:?}", self.method, self.request_uri(), self.version),
            Var::RequestMethod => self.method.to_string(),
            Var::RequestUri => self.request_uri(),
            Var::Uri => self.mask.apply(self.path).into_owned(),
            Var::Args => self.mask.apply(self.query?).into_owned(),
            Var::ServerProtocol => format!("{:?}", self.version),
            Var::Status => self.status.to_string(),
            Var::BodyBytesSent => self.bytes.to_string(),
            Var::RequestTime => self.request_time(),
            // Headers are raw bytes, not text: `template_line` escapes them without a lossy
            // conversion. This is the JSON-safe form.
            Var::Http(name) => self.header(name)?,
        })
    }

    fn template_line(&self, parts: &[Part]) -> String {
        let mut line = String::new();
        for part in parts {
            match part {
                Part::Lit(text) => line.push_str(text),
                Part::Var(Var::Http(name)) => match self.header_bytes(name).as_deref() {
                    None | Some([]) => line.push('-'),
                    Some(bytes) => escape_bytes_into(&mut line, bytes),
                },
                Part::Var(var) => match self.value(var).as_deref() {
                    None | Some("") => line.push('-'),
                    Some(text) => escape_into(&mut line, text),
                },
            }
        }
        line
    }

    /// serv's own line, through [`log_line`]. It has no status or size, so it is the same
    /// whenever it is written.
    fn default_line(&self) -> String {
        let date = if self.utc {
            format_utc(&self.time.with_timezone(&Utc))
        } else {
            format_local(&self.time)
        };
        let mut path = self.mask.apply(self.path).into_owned();
        if let Some(query) = self.query {
            path.push('?');
            path.push_str(&self.mask.apply(query));
        }
        let user_agent = self
            .headers
            .get(header::USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        log_line(
            &date,
            self.log_ip.then_some(self.addr).flatten(),
            self.user,
            self.method,
            &path,
            &self.mask.apply(user_agent),
        )
    }

    fn json_line(&self) -> String {
        let line = JsonLine {
            time_iso8601: self.time_iso8601(),
            remote_addr: self.addr.map(|a| a.to_string()),
            remote_user: self.user,
            request_method: self.method.as_str(),
            request_uri: self.request_uri(),
            server_protocol: format!("{:?}", self.version),
            status: self.status,
            body_bytes_sent: self.bytes,
            request_time: self.elapsed.as_millis() as f64 / 1000.0,
            http_referer: self.header("referer"),
            http_user_agent: self.header("user-agent"),
        };
        serde_json::to_string(&line).expect("a log line always serializes")
    }
}

/// The `json` format. Field order is the key order of the line.
#[derive(Serialize)]
struct JsonLine<'a> {
    time_iso8601: String,
    remote_addr: Option<String>,
    remote_user: Option<&'a str>,
    request_method: &'a str,
    request_uri: String,
    server_protocol: String,
    status: u16,
    body_bytes_sent: u64,
    request_time: f64,
    http_referer: Option<String>,
    http_user_agent: Option<String>,
}

/// Appends `text` with nginx's default escaping: `"` and `\` and every byte below 0x20 or above
/// 0x7E become `\xXX`, so a client's value can't break a quoted field or start a new line.
fn escape_into(out: &mut String, text: &str) {
    escape_bytes_into(out, text.as_bytes());
}

/// [`escape_into`] for raw bytes, so a byte that is not UTF-8 shows as itself (`\x80`).
fn escape_bytes_into(out: &mut String, bytes: &[u8]) {
    for &b in bytes {
        if b == b'"' || b == b'\\' || !(0x20..=0x7E).contains(&b) {
            let _ = write!(out, "\\x{b:02X}");
        } else {
            out.push(b as char);
        }
    }
}

/// `$time_local`: `11/Dec/2026:10:00:00 -0800`, or `+0000` in UTC.
pub fn format_clf<Tz: TimeZone>(t: &DateTime<Tz>) -> String
where
    Tz::Offset: std::fmt::Display,
{
    t.format("%d/%b/%Y:%H:%M:%S %z").to_string()
}

/// `$time_iso8601`: `2026-12-11T10:00:00-08:00`, or `+00:00` in UTC.
pub fn format_iso8601<Tz: TimeZone>(t: &DateTime<Tz>) -> String
where
    Tz::Offset: std::fmt::Display,
{
    t.format("%Y-%m-%dT%H:%M:%S%:z").to_string()
}

/// Where lines go.
enum Sink {
    /// Standard output. Write errors are ignored: a closed stdout must not panic.
    Stdout,
    /// `--log-file`, opened once in append mode. Each line is one `write_all` under the lock, so
    /// lines never interleave and `tail -f` is live.
    File(Mutex<File>),
}

/// The request log: the format, its options and where lines go. Built once by
/// [`AccessLog::new`] and shared by every request.
pub struct AccessLog {
    format: LogFormat,
    utc: bool,
    log_ip: bool,
    mask: Mask,
    sink: Sink,
    /// The request headers the format reads. Only these are kept per request.
    headers: Vec<HeaderName>,
    /// Set after the first failed write to the file, so a full disk is reported once.
    failed: AtomicBool,
}

impl AccessLog {
    /// `None` when there is nothing to write: the format is `off` (the file is then never opened),
    /// or `--silent` is set and there is no `--log-file`. `--silent` silences the terminal only.
    pub fn new(config: &Config) -> Result<Option<AccessLog>> {
        let format = config.log_format()?;
        if matches!(format, LogFormat::Off) {
            return Ok(None);
        }
        let sink = match &config.log_file {
            Some(path) => Sink::File(Mutex::new(open(config, path)?)),
            None if config.silent => return Ok(None),
            None => Sink::Stdout,
        };
        // The secret is the last segment of the prefix when `--random-route` made one.
        let secret = config
            .random_route
            .then(|| config.path_prefix.last_segment())
            .flatten();
        Ok(Some(AccessLog {
            headers: format.header_names(),
            format,
            utc: config.utc,
            log_ip: config.log_ip,
            mask: Mask::new(secret),
            sink,
            failed: AtomicBool::new(false),
        }))
    }

    /// Whether the line is written when serv answers (the `default` format, which has no status
    /// or size) rather than when the response ends.
    fn at_answer(&self) -> bool {
        matches!(self.format, LogFormat::Default)
    }

    fn write(&self, line: &str) {
        let mut bytes = Vec::with_capacity(line.len() + 1);
        bytes.extend_from_slice(line.as_bytes());
        bytes.push(b'\n');
        match &self.sink {
            // `println!` panics on a closed stdout, and a panic while unwinding aborts.
            Sink::Stdout => {
                let _ = std::io::stdout().lock().write_all(&bytes);
            }
            Sink::File(file) => {
                let mut file = file.lock().unwrap_or_else(PoisonError::into_inner);
                if let Err(e) = file.write_all(&bytes)
                    && !self.failed.swap(true, Ordering::Relaxed)
                {
                    // Not `tracing::warn!`: a `RUST_LOG` filter could drop it, and this is
                    // the only notice that lines are being lost.
                    eprintln!("warning: cannot write to the log file, lines are lost: {e}");
                }
            }
        }
    }
}

/// Opens the log file for appending, creating it. Never truncates.
fn open(config: &Config, path: &Path) -> Result<File> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| {
            let flag = config.named("log_file", "--log-file (or SERV_LOG_FILE)");
            format!("{flag}: cannot open the log file {}", path.display())
        })
}

/// Opens and closes the log file once, so a bad path stops serv before the banner. Does nothing
/// when no line would be written to the file.
pub fn probe(config: &Config) -> Result<()> {
    if config.log_file.is_some() && !matches!(config.log_format()?, LogFormat::Off) {
        AccessLog::new(config)?;
    }
    Ok(())
}

/// A request's log line, written when it drops.
struct Entry {
    log: Arc<AccessLog>,
    started: Instant,
    /// When the request arrived.
    time: DateTime<FixedOffset>,
    ip: Option<IpAddr>,
    caller: CallerSlot,
    method: Method,
    path: String,
    query: Option<String>,
    version: Version,
    /// The headers the format reads.
    headers: HeaderMap,
    /// `499` until serv answers: the client went away first.
    status: u16,
    bytes: u64,
}

impl Entry {
    fn new(log: Arc<AccessLog>, req: &Request, caller: CallerSlot) -> Entry {
        let mut headers = HeaderMap::new();
        for name in &log.headers {
            for value in req.headers().get_all(name) {
                headers.append(name.clone(), value.clone());
            }
        }
        let path = req.uri().path();
        Entry {
            started: Instant::now(),
            time: Local::now().fixed_offset(),
            ip: req
                .extensions()
                .get::<ConnectInfo<SocketAddr>>()
                .map(|ConnectInfo(addr)| addr.ip()),
            caller,
            method: req.method().clone(),
            path: if path.is_empty() { "/" } else { path }.to_owned(),
            query: req.uri().query().map(str::to_owned),
            version: req.version(),
            headers,
            status: 499,
            bytes: 0,
            log,
        }
    }

    /// The line as it stands now: the name is whatever the auth layer has filled in so far.
    fn line(&self) -> Option<String> {
        self.log.format.render(&Record {
            time: self.time,
            utc: self.log.utc,
            addr: self.ip,
            log_ip: self.log.log_ip,
            user: self.caller.name(),
            method: &self.method,
            path: &self.path,
            query: self.query.as_deref(),
            version: self.version,
            status: self.status,
            bytes: self.bytes,
            elapsed: self.started.elapsed(),
            headers: &self.headers,
            mask: &self.log.mask,
        })
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        if let Some(line) = self.line() {
            self.log.write(&line);
        }
    }
}

/// A response body that counts the bytes sent and writes the request's line when it ends: at the
/// last frame, on an error, or when it is dropped (the client went away). `size_hint` and
/// `is_end_stream` pass through, so hyper's choice of `Content-Length` or chunked is unchanged.
struct Counted {
    inner: Body,
    entry: Option<Entry>,
}

impl hyper::body::Body for Counted {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        let this = &mut *self;
        let poll = Pin::new(&mut this.inner).poll_frame(cx);
        match &poll {
            Poll::Ready(Some(Ok(frame))) => {
                if let (Some(data), Some(entry)) = (frame.data_ref(), this.entry.as_mut()) {
                    entry.bytes += data.len() as u64;
                }
                // Hyper may not poll again after the last frame.
                if this.inner.is_end_stream() {
                    this.entry = None;
                }
            }
            Poll::Ready(Some(Err(_)) | None) => this.entry = None,
            Poll::Pending => {}
        }
        poll
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

/// The request log layer. Not installed when there is nothing to write.
///
/// The `default` format writes when serv answers, as it always has. Every other format writes
/// when the response ends, because the status, size and time are only known then.
pub fn layer(router: Router, log: &Option<Arc<AccessLog>>) -> Router {
    let Some(log) = log.clone() else {
        return router;
    };
    router.layer(middleware::from_fn(move |mut req: Request, next: Next| {
        let log = log.clone();
        async move {
            // The line is written when the entry drops: after serv answers, or when the request
            // is dropped before that (client gone, handler panic).
            let caller = CallerSlot::default();
            req.extensions_mut().insert(caller.clone());
            let mut entry = Entry::new(log, &req, caller);
            let res = next.run(req).await;
            if entry.log.at_answer() {
                drop(entry);
                return res;
            }
            entry.status = res.status().as_u16();
            let (parts, inner) = res.into_parts();
            let body = Counted {
                inner,
                entry: Some(entry),
            };
            Response::from_parts(parts, Body::new(body))
        }
    }))
}

/// One http-server-style request line: `[date] "GET /path" "ua"`, with the client IP after
/// the date when given, then the signed-in user's name.
pub fn log_line(
    date: &str,
    ip: Option<IpAddr>,
    user: Option<&str>,
    method: &Method,
    path: &str,
    user_agent: &str,
) -> String {
    let mut line = format!("[{date}] ");
    if let Some(ip) = ip {
        line.push_str(&format!("{ip} "));
    }
    if let Some(user) = user {
        line.push_str(user);
        line.push(' ');
    }
    line.push_str(&format!("\"{method} {path}\" \"{user_agent}\""));
    line
}

/// `-U` dates, like JavaScript's `toUTCString()`: `Tue, 01 Dec 2026 18:00:00 GMT`.
pub fn format_utc(t: &DateTime<Utc>) -> String {
    t.format("%a, %d %b %Y %H:%M:%S GMT").to_string()
}

/// Local dates, like JavaScript's `Date` string: `Tue Dec 01 2026 10:00:00 GMT-0800`.
/// Generic so tests can pass a fixed offset; the log passes `Local::now()`.
pub fn format_local<Tz: TimeZone>(t: &DateTime<Tz>) -> String
where
    Tz::Offset: std::fmt::Display,
{
    t.format("%a %b %d %Y %H:%M:%S GMT%z").to_string()
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;
    use crate::access::Caller;

    fn access_log(file: &Path) -> Arc<AccessLog> {
        let mut config = Config::for_root(Path::new("."));
        config.silent = false;
        config.log_file = Some(file.to_path_buf());
        Arc::new(AccessLog::new(&config).unwrap().unwrap())
    }

    fn entry(log: &Arc<AccessLog>, caller: CallerSlot) -> Entry {
        let req = Request::builder()
            .uri("/a")
            .header("user-agent", "ua")
            .body(Body::empty())
            .unwrap();
        let mut e = Entry::new(log.clone(), &req, caller);
        e.time = FixedOffset::west_opt(8 * 3600)
            .unwrap()
            .with_ymd_and_hms(2026, 12, 11, 10, 0, 0)
            .unwrap();
        e
    }

    const D: &str = "[Fri Dec 11 2026 10:00:00 GMT-0800]";

    /// The guard reads the slot when it writes, so a name filled in after the entry was made
    /// (the auth layer runs inside the log layer) still reaches the line.
    #[test]
    fn log_entry_reads_the_name_from_the_slot() {
        let dir = tempfile::tempdir().unwrap();
        let log = access_log(&dir.path().join("l"));
        let slot = CallerSlot::default();
        let e = entry(&log, slot.clone());
        assert_eq!(e.line().unwrap(), format!("{D} \"GET /a\" \"ua\""));
        slot.fill(Caller::User("alice".into()));
        assert_eq!(e.line().unwrap(), format!("{D} alice \"GET /a\" \"ua\""));
    }

    #[test]
    fn anonymous_caller_adds_no_name() {
        let dir = tempfile::tempdir().unwrap();
        let log = access_log(&dir.path().join("l"));
        let slot = CallerSlot::default();
        slot.fill(Caller::Anonymous);
        assert_eq!(
            entry(&log, slot).line().unwrap(),
            format!("{D} \"GET /a\" \"ua\"")
        );
    }

    #[test]
    fn an_entry_writes_one_line_when_it_drops() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("l");
        std::fs::write(&file, "seed\n").unwrap();
        let log = access_log(&file);
        drop(entry(&log, CallerSlot::default()));
        drop(entry(&log, CallerSlot::default()));
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            format!("seed\n{D} \"GET /a\" \"ua\"\n{D} \"GET /a\" \"ua\"\n")
        );
    }

    #[test]
    fn nothing_is_logged_when_off_or_silent_without_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("l");
        let mut config = Config::for_root(Path::new("."));
        assert!(AccessLog::new(&config).unwrap().is_none(), "silent");
        config.silent = false;
        assert!(AccessLog::new(&config).unwrap().is_some());
        config.log_file = Some(file.clone());
        config.log_format = Some(String::new());
        assert!(AccessLog::new(&config).unwrap().is_none(), "off");
        assert!(!file.exists(), "off never creates the file");
        config.log_format = None;
        config.silent = true;
        assert!(AccessLog::new(&config).unwrap().is_some(), "silent + file");
        assert!(file.exists());
    }

    #[test]
    fn probe_creates_the_file_and_reports_a_bad_path() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config::for_root(Path::new("."));
        config.log_file = Some(dir.path().join("nope").join("l"));
        let err = probe(&config).unwrap_err().to_string();
        assert!(err.contains("cannot open the log file"), "{err}");
        assert!(err.contains("--log-file"), "{err}");
        config.log_file = Some(dir.path().join("l"));
        probe(&config).unwrap();
        assert!(dir.path().join("l").exists());
    }

    #[test]
    fn formats_name_the_headers_they_read() {
        let names = |f: &str| -> Vec<String> {
            LogFormat::parse(f)
                .unwrap()
                .header_names()
                .iter()
                .map(|n| n.to_string())
                .collect()
        };
        assert_eq!(names("default"), ["user-agent"]);
        assert_eq!(names("json"), ["referer", "user-agent"]);
        assert_eq!(names("combined"), ["referer", "user-agent"]);
        assert_eq!(names("$http_x_forwarded_for $status"), ["x-forwarded-for"]);
        assert!(names("off").is_empty());
    }

    const SECRET: &str = "0123456789abcdef0123456789abcdef";

    /// Owns what a [`Record`] borrows.
    struct Fixture {
        headers: HeaderMap,
        mask: Mask,
        method: Method,
    }

    impl Fixture {
        fn new() -> Fixture {
            let mut headers = HeaderMap::new();
            headers.insert("referer", HeaderValue::from_static("http://h/r"));
            headers.insert("user-agent", HeaderValue::from_static("ua/1"));
            headers.insert("host", HeaderValue::from_static("example.com"));
            Fixture {
                headers,
                mask: Mask::new(None),
                method: Method::GET,
            }
        }

        fn rec(&self) -> Record<'_> {
            let pst = FixedOffset::west_opt(8 * 3600).unwrap();
            Record {
                time: pst.with_ymd_and_hms(2026, 12, 11, 10, 0, 0).unwrap(),
                utc: false,
                addr: Some("192.0.2.1".parse().unwrap()),
                log_ip: false,
                user: Some("alice"),
                method: &self.method,
                path: "/a",
                query: Some("x=1"),
                version: Version::HTTP_11,
                status: 200,
                bytes: 1234,
                elapsed: Duration::from_millis(3),
                headers: &self.headers,
                mask: &self.mask,
            }
        }
    }

    fn render(format: &str, rec: &Record) -> String {
        LogFormat::parse(format).unwrap().render(rec).unwrap()
    }

    fn template(parts: Vec<Part>) -> LogFormat {
        LogFormat::Template(parts)
    }

    fn lit(s: &str) -> Part {
        Part::Lit(s.into())
    }

    #[test]
    fn presets_parse_to_their_templates() {
        assert_eq!(LogFormat::parse("default"), Ok(LogFormat::Default));
        assert_eq!(LogFormat::parse("json"), Ok(LogFormat::Json));
        assert_eq!(
            LogFormat::parse("common"),
            Ok(template(vec![
                Part::Var(Var::RemoteAddr),
                lit(" - "),
                Part::Var(Var::RemoteUser),
                lit(" ["),
                Part::Var(Var::TimeLocal),
                lit("] \""),
                Part::Var(Var::Request),
                lit("\" "),
                Part::Var(Var::Status),
                lit(" "),
                Part::Var(Var::BodyBytesSent),
            ]))
        );
        let Ok(LogFormat::Template(common)) = LogFormat::parse("common") else {
            panic!("common is a template");
        };
        let Ok(LogFormat::Template(combined)) = LogFormat::parse("combined") else {
            panic!("combined is a template");
        };
        assert_eq!(combined[..common.len()], common[..]);
        assert_eq!(
            combined[common.len()..],
            [
                lit(" \""),
                Part::Var(Var::Http("referer".into())),
                lit("\" \""),
                Part::Var(Var::Http("user-agent".into())),
                lit("\""),
            ]
        );
    }

    #[test]
    fn empty_and_off_turn_the_log_off() {
        assert_eq!(LogFormat::parse(""), Ok(LogFormat::Off));
        assert_eq!(LogFormat::parse("off"), Ok(LogFormat::Off));
        assert_eq!(LogFormat::Off.render(&Fixture::new().rec()), None);
    }

    #[test]
    fn presets_are_matched_exactly() {
        // Not a preset, and no variable in it.
        assert!(matches!(
            LogFormat::parse("Common"),
            Err(FormatError::NoVariable { .. })
        ));
    }

    #[test]
    fn braces_and_literal_dollars() {
        assert_eq!(
            LogFormat::parse("${status}x $ $$ $5 a$"),
            Ok(template(vec![Part::Var(Var::Status), lit("x $ $$ $5 a$"),]))
        );
        // The name runs as far as it can, so a letter after it is part of it.
        assert!(matches!(
            LogFormat::parse("$statusx"),
            Err(FormatError::Unknown { name }) if name == "statusx"
        ));
        let fx = Fixture::new();
        assert_eq!(render("${status}x $", &fx.rec()), "200x $");
        assert_eq!(render("$$status", &fx.rec()), "$200");
    }

    #[test]
    fn bad_templates_say_what_is_wrong() {
        let unknown = LogFormat::parse("$remote_addr $nope").unwrap_err();
        assert_eq!(
            unknown,
            FormatError::Unknown {
                name: "nope".into()
            }
        );
        let text = unknown.to_string();
        assert!(text.contains("`$nope`"), "{text}");
        assert!(
            text.contains("$remote_addr") && text.contains("$http_<name>"),
            "{text}"
        );

        let none = LogFormat::parse("commn").unwrap_err().to_string();
        assert!(
            none.contains("`commn`") && none.contains("combined"),
            "{none}"
        );
        assert!(none.contains("names no `$variable`"), "{none}");

        assert_eq!(LogFormat::parse("${status"), Err(FormatError::Unclosed));
        assert!(matches!(
            LogFormat::parse("${}"),
            Err(FormatError::Unknown { .. })
        ));
        assert!(matches!(
            LogFormat::parse("$http_"),
            Err(FormatError::Unknown { .. })
        ));
        assert!(matches!(
            LogFormat::parse("$Status"),
            Err(FormatError::Unknown { .. })
        ));
    }

    #[test]
    fn credential_headers_are_refused() {
        for name in ["authorization", "proxy_authorization", "cookie"] {
            for template in [format!("$http_{name}"), format!("${{http_{name}}}")] {
                let err = LogFormat::parse(&template).unwrap_err();
                assert!(matches!(err, FormatError::Credential { .. }), "{template}");
                let text = err.to_string();
                assert!(text.contains("carries credentials"), "{text}");
                assert!(text.contains(&name.replace('_', "-")), "{text}");
            }
        }
        // Other headers are fine.
        assert!(LogFormat::parse("$http_x_forwarded_for $http_set_cookie").is_ok());
    }

    #[test]
    fn every_variable_renders() {
        let fx = Fixture::new();
        let rec = fx.rec();
        let cases = [
            ("remote_addr", "192.0.2.1"),
            ("remote_user", "alice"),
            ("time_local", "11/Dec/2026:10:00:00 -0800"),
            ("time_iso8601", "2026-12-11T10:00:00-08:00"),
            ("request", "GET /a?x=1 HTTP/1.1"),
            ("request_method", "GET"),
            ("request_uri", "/a?x=1"),
            ("uri", "/a"),
            ("args", "x=1"),
            ("server_protocol", "HTTP/1.1"),
            ("status", "200"),
            ("body_bytes_sent", "1234"),
            ("request_time", "0.003"),
            ("http_referer", "http://h/r"),
            ("http_user_agent", "ua/1"),
            ("http_host", "example.com"),
        ];
        for (name, want) in cases {
            assert_eq!(render(&format!("${name}"), &rec), want, "${name}");
        }
        assert_eq!(
            render("$remote_addr|$status|$uri", &rec),
            "192.0.2.1|200|/a"
        );
    }

    #[test]
    fn request_time_has_milliseconds() {
        let fx = Fixture::new();
        let mut rec = fx.rec();
        for (ms, want) in [(0, "0.000"), (1250, "1.250"), (61_005, "61.005")] {
            rec.elapsed = Duration::from_millis(ms);
            assert_eq!(render("$request_time", &rec), want);
        }
    }

    #[test]
    fn protocols() {
        let fx = Fixture::new();
        let mut rec = fx.rec();
        rec.version = Version::HTTP_2;
        assert_eq!(render("$server_protocol", &rec), "HTTP/2.0");
        assert_eq!(render("$request", &rec), "GET /a?x=1 HTTP/2.0");
    }

    #[test]
    fn missing_values_are_a_dash() {
        let mut fx = Fixture::new();
        fx.headers.clear();
        let mut rec = fx.rec();
        rec.addr = None;
        rec.user = None;
        rec.query = None;
        assert_eq!(
            render(
                "$remote_addr $remote_user $args $http_referer $http_x_nope",
                &rec
            ),
            "- - - - -"
        );
        assert_eq!(render("$request_uri", &rec), "/a");
        // An empty header counts as missing in text.
        fx.headers.insert("referer", HeaderValue::from_static(""));
        assert_eq!(render("[$http_referer]", &fx.rec()), "[-]");
    }

    #[test]
    fn repeated_headers_are_joined() {
        let mut fx = Fixture::new();
        fx.headers
            .append("x-forwarded-for", HeaderValue::from_static("1.1.1.1"));
        fx.headers
            .append("x-forwarded-for", HeaderValue::from_static("2.2.2.2"));
        assert_eq!(
            render("$http_x_forwarded_for", &fx.rec()),
            "1.1.1.1, 2.2.2.2"
        );
    }

    #[test]
    fn text_values_are_escaped() {
        let fx = Fixture::new();
        let mut rec = fx.rec();
        rec.user = Some("a\"b\\c\nd\u{e9}\u{7f}");
        assert_eq!(
            render("\"$remote_user\"", &rec),
            "\"a\\x22b\\x5Cc\\x0Ad\\xC3\\xA9\\x7F\""
        );
        // Literal text in the template is not escaped, and a plain value is untouched.
        assert_eq!(render("\"$status\" \\", &rec), "\"200\" \\");
    }

    #[test]
    fn a_header_cannot_forge_a_line() {
        let mut fx = Fixture::new();
        fx.headers.insert(
            "user-agent",
            HeaderValue::from_bytes(b"x\" 200 0\t\x809.9.9.9 evil").unwrap(),
        );
        let line = render("\"$http_user_agent\"", &fx.rec());
        assert!(!line.contains('\n') && !line.contains('\r'), "{line}");
        assert_eq!(line, "\"x\\x22 200 0\\x09\\x809.9.9.9 evil\"");
        // JSON can only hold UTF-8, so there the byte becomes U+FFFD.
        let json = render("json", &fx.rec());
        assert!(
            json.contains("\\ufffd") || json.contains('\u{fffd}'),
            "{json}"
        );
    }

    #[test]
    fn a_name_is_lower_case() {
        let fx = Fixture::new();
        assert_eq!(render("$statusOK", &fx.rec()), "200OK");
    }

    #[test]
    fn mask_hides_the_secret_in_raw_header_bytes() {
        let mask = Mask::new(Some(SECRET));
        let mut raw = b"\x80a".to_vec();
        raw.extend_from_slice(SECRET.to_ascii_uppercase().as_bytes());
        raw.extend_from_slice(b"\xffb");
        assert_eq!(mask.apply_bytes(&raw).as_ref(), b"\x80a***\xffb");
        assert!(matches!(mask.apply_bytes(b"\x80plain"), Cow::Borrowed(_)));
    }

    #[test]
    fn common_and_combined_lines() {
        let fx = Fixture::new();
        let rec = fx.rec();
        assert_eq!(
            render("common", &rec),
            "192.0.2.1 - alice [11/Dec/2026:10:00:00 -0800] \"GET /a?x=1 HTTP/1.1\" 200 1234"
        );
        assert_eq!(
            render("combined", &rec),
            "192.0.2.1 - alice [11/Dec/2026:10:00:00 -0800] \"GET /a?x=1 HTTP/1.1\" 200 1234 \
             \"http://h/r\" \"ua/1\""
        );
    }

    #[test]
    fn json_line_is_exact() {
        let mut fx = Fixture::new();
        fx.headers.remove("referer");
        fx.headers
            .insert("user-agent", HeaderValue::from_bytes(b"x\"\xffy").unwrap());
        let mut rec = fx.rec();
        rec.path = "/a\"b";
        assert_eq!(
            render("json", &rec),
            "{\"time_iso8601\":\"2026-12-11T10:00:00-08:00\",\"remote_addr\":\"192.0.2.1\",\
             \"remote_user\":\"alice\",\"request_method\":\"GET\",\
             \"request_uri\":\"/a\\\"b?x=1\",\"server_protocol\":\"HTTP/1.1\",\"status\":200,\
             \"body_bytes_sent\":1234,\"request_time\":0.003,\"http_referer\":null,\
             \"http_user_agent\":\"x\\\"\u{fffd}y\"}"
        );
        rec.addr = None;
        rec.user = None;
        let line = render("json", &rec);
        assert!(
            line.contains("\"remote_addr\":null,\"remote_user\":null"),
            "{line}"
        );
        serde_json::from_str::<serde_json::Value>(&line).unwrap();
    }

    #[test]
    fn default_format_is_the_old_line() {
        let fx = Fixture::new();
        let mut rec = fx.rec();
        assert_eq!(
            render("default", &rec),
            "[Fri Dec 11 2026 10:00:00 GMT-0800] alice \"GET /a?x=1\" \"ua/1\""
        );
        // `--log-ip` is the default format's switch for the address.
        rec.log_ip = true;
        assert_eq!(
            render("default", &rec),
            "[Fri Dec 11 2026 10:00:00 GMT-0800] 192.0.2.1 alice \"GET /a?x=1\" \"ua/1\""
        );
        rec.utc = true;
        assert_eq!(
            render("default", &rec),
            "[Fri, 11 Dec 2026 18:00:00 GMT] 192.0.2.1 alice \"GET /a?x=1\" \"ua/1\""
        );
        // The other formats name the address themselves, with or without `--log-ip`.
        rec.log_ip = false;
        assert_eq!(render("$remote_addr", &rec), "192.0.2.1");
    }

    #[test]
    fn time_formats_at_fixed_offsets() {
        let t = |secs: i32| {
            FixedOffset::east_opt(secs)
                .unwrap()
                .with_ymd_and_hms(2026, 12, 1, 10, 0, 0)
                .unwrap()
        };
        assert_eq!(format_clf(&t(-8 * 3600)), "01/Dec/2026:10:00:00 -0800");
        assert_eq!(
            format_clf(&t(5 * 3600 + 1800)),
            "01/Dec/2026:10:00:00 +0530"
        );
        assert_eq!(format_iso8601(&t(-8 * 3600)), "2026-12-01T10:00:00-08:00");
        assert_eq!(
            format_iso8601(&t(5 * 3600 + 1800)),
            "2026-12-01T10:00:00+05:30"
        );
        let utc = t(0).with_timezone(&Utc);
        assert_eq!(format_clf(&utc), "01/Dec/2026:10:00:00 +0000");
        assert_eq!(format_iso8601(&utc), "2026-12-01T10:00:00+00:00");
    }

    #[test]
    fn utc_puts_both_time_variables_in_utc() {
        let fx = Fixture::new();
        let mut rec = fx.rec();
        rec.utc = true;
        assert_eq!(
            render("$time_local $time_iso8601", &rec),
            "11/Dec/2026:18:00:00 +0000 2026-12-11T18:00:00+00:00"
        );
    }

    #[test]
    fn mask_hides_the_secret_in_any_case() {
        let mask = Mask::new(Some(SECRET));
        assert_eq!(mask.apply(&format!("/{SECRET}/a/{SECRET}")), "/***/a/***");
        assert_eq!(
            mask.apply(&format!("/{}/x", SECRET.to_ascii_uppercase())),
            "/***/x"
        );
        assert_eq!(
            mask.apply(&format!("login&next=%2F{SECRET}%2Fa")),
            "login&next=%2F***%2Fa"
        );
        assert_eq!(mask.apply(&format!("http://h/{SECRET}/")), "http://h/***/");
        // Non-ASCII text around it is kept.
        assert_eq!(
            mask.apply(&format!("\u{e9}{SECRET}\u{e9}")),
            "\u{e9}***\u{e9}"
        );
    }

    #[test]
    fn mask_leaves_other_text_alone() {
        let mask = Mask::new(Some(SECRET));
        assert!(matches!(mask.apply("/a/b?c=d"), Cow::Borrowed("/a/b?c=d")));
        assert!(matches!(mask.apply("0123456789abcdef"), Cow::Borrowed(_)));
        let none = Mask::new(None);
        assert!(matches!(none.apply(SECRET), Cow::Borrowed(_)));
        assert!(matches!(
            Mask::new(Some("")).apply(SECRET),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn every_format_masks_the_secret() {
        let mut fx = Fixture::new();
        fx.mask = Mask::new(Some(SECRET));
        fx.headers.insert(
            "referer",
            HeaderValue::from_str(&format!("http://h/{SECRET}/dir/")).unwrap(),
        );
        fx.headers.insert(
            "x-custom",
            HeaderValue::from_str(&format!("a{SECRET}b")).unwrap(),
        );
        let path = format!("/{SECRET}/dir/f");
        let query = format!("login&next=%2F{SECRET}%2F");
        let mut rec = fx.rec();
        rec.path = &path;
        rec.query = Some(&query);
        for format in [
            "default",
            "common",
            "combined",
            "json",
            "$http_x_custom $args $uri",
        ] {
            let line = render(format, &rec);
            assert!(
                !line.to_ascii_lowercase().contains(SECRET),
                "{format}: {line}"
            );
        }
        assert!(render("default", &rec).contains("/***/dir/f?login&next=%2F***%2F"));
        assert!(render("combined", &rec).contains("\"http://h/***/dir/\""));
        assert!(render("json", &rec).contains("\"http_referer\":\"http://h/***/dir/\""));
        assert_eq!(render("$http_x_custom", &rec), "a***b");
    }
}
