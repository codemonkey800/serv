use serv::cli::Cli;
use serv::config::Config;
use tracing_subscriber::EnvFilter;

#[cfg(target_env = "musl")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    if let Some(scheme) = cli.hash_password {
        if let Err(e) = serv::hash_password::run(scheme) {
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
    if let Err(e) = serv::run(Config::from_args(cli)).await {
        eprintln!("serv: {e:#}");
        std::process::exit(1);
    }
}
