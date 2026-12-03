//! A tiny HTTP load generator for serv.
//!
//! ```text
//! cargo run --release --example bench -- [-c CONNS] [-d SECS] [-H 'name: value']... URL
//! ```
//!
//! Runs `CONNS` concurrent request loops (default 16) for `SECS` seconds (default 5), each
//! reading the whole body, then prints requests per second, throughput and p50/p99/max
//! latency. Non-2xx responses and transport errors are counted, not timed.

use std::process::ExitCode;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};

struct Args {
    url: String,
    conns: usize,
    secs: f64,
    headers: HeaderMap,
}

const USAGE: &str = "usage: bench [-c CONNS] [-d SECS] [-H 'name: value']... URL";

fn parse_args() -> Result<Args, String> {
    let mut url = None;
    let mut conns = 16;
    let mut secs = 5.0;
    let mut headers = HeaderMap::new();
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-c" => {
                conns = it
                    .next()
                    .and_then(|v| v.parse().ok())
                    .filter(|&n| n > 0)
                    .ok_or("-c needs a positive number")?;
            }
            "-d" => {
                secs = it
                    .next()
                    .and_then(|v| v.parse().ok())
                    .filter(|&s: &f64| s > 0.0)
                    .ok_or("-d needs a positive number of seconds")?;
            }
            "-H" => {
                let raw = it.next().ok_or("-H needs 'name: value'")?;
                let (k, v) = raw.split_once(':').ok_or("-H needs 'name: value'")?;
                let name = HeaderName::try_from(k.trim()).map_err(|e| e.to_string())?;
                let value = HeaderValue::try_from(v.trim()).map_err(|e| e.to_string())?;
                headers.append(name, value);
            }
            "-h" | "--help" => return Err(USAGE.into()),
            _ if url.is_none() => url = Some(arg),
            _ => return Err(format!("unexpected argument {arg:?}\n{USAGE}")),
        }
    }
    Ok(Args {
        url: url.ok_or(USAGE)?,
        conns,
        secs,
        headers,
    })
}

#[derive(Default)]
struct Tally {
    latencies_us: Vec<u64>,
    bytes: u64,
    failures: u64,
}

async fn worker(client: reqwest::Client, url: String, until: Instant) -> Tally {
    let mut t = Tally::default();
    while Instant::now() < until {
        let start = Instant::now();
        let res = match client.get(&url).send().await {
            Ok(r) if r.status().is_success() => r,
            _ => {
                t.failures += 1;
                continue;
            }
        };
        let mut body = res.bytes_stream();
        let mut ok = true;
        while let Some(chunk) = body.next().await {
            match chunk {
                Ok(c) => t.bytes += c.len() as u64,
                Err(_) => {
                    ok = false;
                    break;
                }
            }
        }
        if ok {
            t.latencies_us.push(start.elapsed().as_micros() as u64);
        } else {
            t.failures += 1;
        }
    }
    t
}

fn percentile(sorted: &[u64], p: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let i = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[i.min(sorted.len() - 1)]
}

fn ms(us: u64) -> String {
    format!("{:.2} ms", us as f64 / 1000.0)
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let client = match reqwest::Client::builder()
        .default_headers(args.headers)
        .pool_max_idle_per_host(args.conns)
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("cannot build the HTTP client: {e}");
            return ExitCode::FAILURE;
        }
    };
    let start = Instant::now();
    let until = start + Duration::from_secs_f64(args.secs);
    let tasks: Vec<_> = (0..args.conns)
        .map(|_| tokio::spawn(worker(client.clone(), args.url.clone(), until)))
        .collect();
    let mut all = Tally::default();
    for task in tasks {
        if let Ok(t) = task.await {
            all.latencies_us.extend(t.latencies_us);
            all.bytes += t.bytes;
            all.failures += t.failures;
        }
    }
    let elapsed = start.elapsed().as_secs_f64();
    all.latencies_us.sort_unstable();
    let n = all.latencies_us.len();
    println!("url          {}", args.url);
    println!("connections  {}  duration {:.1} s", args.conns, elapsed);
    println!("requests     {n}  failures {}", all.failures);
    println!("req/s        {:.1}", n as f64 / elapsed);
    println!(
        "throughput   {:.1} MB/s",
        all.bytes as f64 / elapsed / 1_000_000.0
    );
    println!(
        "latency      p50 {}  p99 {}  max {}",
        ms(percentile(&all.latencies_us, 0.50)),
        ms(percentile(&all.latencies_us, 0.99)),
        ms(all.latencies_us.last().copied().unwrap_or(0)),
    );
    if n == 0 {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
