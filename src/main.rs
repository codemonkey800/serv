use serv::cli::Cli;
use serv::config::Config;
use tracing_subscriber::EnvFilter;

#[cfg(target_env = "musl")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    let cli = Cli::parse();
    if let Some(scheme) = cli.hash_password {
        if let Err(e) = serv::hash_password::run(scheme) {
            eprintln!("serv: {e:#}");
            std::process::exit(1);
        }
        return;
    }
    if let Some(shell) = cli.completions {
        if let Err(e) = serv::generate::completions(shell) {
            eprintln!("serv: {e:#}");
            std::process::exit(1);
        }
        return;
    }
    if cli.manpage {
        if let Err(e) = serv::generate::manpage() {
            eprintln!("serv: {e:#}");
            std::process::exit(1);
        }
        return;
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("serv=info")),
        )
        .with_writer(std::io::stderr)
        .init();
    // Not `#[tokio::main]`: dropping its runtime waits for blocking tasks without limit, which
    // would hold serv past the shutdown grace period and let `docker stop` escalate to SIGKILL.
    match serv::block_on(serv::run(Config::from_args(cli))) {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            eprintln!("serv: {e:#}");
            std::process::exit(1);
        }
        Err(e) => {
            eprintln!("serv: could not start the async runtime: {e}");
            std::process::exit(1);
        }
    }
}
