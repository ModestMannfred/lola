//! lola — a headless karaoke machine for the Raspberry Pi.

mod idle;
mod library;
mod mpv;
mod net;
mod player;
mod web;

use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use anyhow::{Context, Result};
use clap::Parser;
use tracing::info;

/// mpv output settings that work on the Pi 4 (see docs/milestone1.md).
const PI_OUTPUT: &str = "--vo=gpu --gpu-context=drm --hwdec=v4l2m2m --profile=fast \
                         --ao=alsa --audio-device=alsa/plughw:CARD=Headphones,DEV=0";

#[derive(Parser)]
#[command(version, about)]
struct Args {
    /// Directory with the songs.
    #[arg(long, default_value = "/srv/songs")]
    songs: PathBuf,
    /// Address to listen on.
    #[arg(long, default_value = "0.0.0.0")]
    bind: String,
    /// HTTP port.
    #[arg(long, default_value_t = 8080)]
    port: u16,
    /// Address shown in the QR code (default: http://<LAN IP>:<port>/).
    #[arg(long)]
    public_url: Option<String>,
    /// Software volume at start, 0–100 %.
    #[arg(long, default_value_t = 100.0)]
    volume: f64,
    /// mpv binary.
    #[arg(long, default_value = "mpv")]
    mpv: String,
    /// mpv IPC socket path.
    #[arg(long, default_value = "/tmp/lola-mpv.sock")]
    mpv_socket: PathBuf,
    /// mpv output arguments, space-separated. Default: the Pi 4 settings.
    /// For a laptop without screen and sound: "--vo=null --ao=null".
    #[arg(long, default_value = PI_OUTPUT, allow_hyphen_values = true)]
    mpv_output: String,
}

#[tokio::main]
async fn main() -> Result<()> {
    // No colour codes when logging to journald instead of a terminal.
    let ansi = std::io::IsTerminal::is_terminal(&std::io::stdout());
    tracing_subscriber::fmt().with_target(false).with_ansi(ansi).init();
    let args = Args::parse();

    let lib = library::Library::scan(&args.songs)
        .with_context(|| format!("reading songs from {}", args.songs.display()))?;
    info!("{} songs in {}", lib.len(), args.songs.display());
    let library = Arc::new(RwLock::new(lib));

    let (public_url, port) = (args.public_url.clone(), args.port);
    let url: Arc<dyn Fn() -> String + Send + Sync> =
        Arc::new(move || net::public_url(public_url.as_deref(), port));

    let player = player::start(player::Config {
        mpv_binary: args.mpv.clone(),
        socket: args.mpv_socket.clone(),
        output_args: args.mpv_output.split_whitespace().map(String::from).collect(),
        library: library.clone(),
        url: url.clone(),
        volume: args.volume.clamp(0.0, 100.0),
    });

    let app = web::router(web::AppState { library, songs_dir: args.songs.clone(), player, url: url.clone() });
    let listener = tokio::net::TcpListener::bind((args.bind.as_str(), args.port))
        .await
        .with_context(|| format!("listening on {}:{}", args.bind, args.port))?;
    info!("web UI at {}", url());
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("SIGTERM handler");
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            info!("shutting down");
        })
        .await?;
    Ok(())
}
