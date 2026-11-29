//! lola — a headless karaoke machine for the Raspberry Pi.

mod auth;
mod idle;
mod library;
mod mpv;
mod net;
mod player;
mod score;
mod web;
mod wifi;
mod youtube;

use std::path::PathBuf;
use std::sync::{Arc, OnceLock, RwLock};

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
    /// Show a random score after each song sung to the end.
    #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
    score: bool,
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
    /// yt-dlp binary (the standalone `yt-dlp_linux_aarch64`; must be writable for `-U`).
    #[arg(long, default_value = "/opt/lola/yt-dlp")]
    ytdlp: PathBuf,
    /// Deno binary, yt-dlp's JS runtime (must be writable for `deno upgrade`).
    #[arg(long, default_value = "/opt/lola/deno")]
    deno: PathBuf,
    /// Video downloaded by the YouTube health check ("Me at the zoo", 19 s).
    #[arg(long, default_value = "jNQXAC9IVRw")]
    health_video: String,
    /// Update yt-dlp and Deno every N hours (0 = only from the web page).
    #[arg(long, default_value_t = 0)]
    update_hours: u64,
    /// Wi-Fi interface managed by lola (management is off if it doesn't exist).
    #[arg(long, default_value = "wlan0")]
    wifi_iface: String,
    /// Name of lola's setup hotspot.
    #[arg(long, default_value = "lola")]
    hotspot_ssid: String,
    /// Start the hotspot after this many seconds without a known Wi-Fi.
    #[arg(long, default_value_t = 60)]
    hotspot_after: u64,
    /// Directory for lola's own state (hotspot password, admin PIN). Default: ~/.local/state/lola
    #[arg(long)]
    state_dir: Option<PathBuf>,
    /// Treat requests from the Pi itself (localhost) as admin.
    #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
    localhost_admin: bool,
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

    let state_dir = args.state_dir.clone().unwrap_or_else(|| {
        PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(".local/state/lola")
    });

    // Wi-Fi and YouTube are created after the player but shown on its idle screen.
    let wifi_cell: Arc<OnceLock<wifi::Wifi>> = Arc::default();
    let cell = wifi_cell.clone();
    let join: Arc<dyn Fn() -> Option<(String, String)> + Send + Sync> =
        Arc::new(move || cell.get().and_then(|w| w.hotspot_join()));
    let youtube_cell: Arc<OnceLock<youtube::YouTube>> = Arc::default();
    let cell = youtube_cell.clone();
    let status: Arc<dyn Fn() -> String + Send + Sync> = Arc::new(move || {
        cell.get().map(|y| y.health_label()).unwrap_or(youtube::Health::Unknown.label()).to_string()
    });

    let player = player::start(player::Config {
        mpv_binary: args.mpv.clone(),
        socket: args.mpv_socket.clone(),
        output_args: args.mpv_output.split_whitespace().map(String::from).collect(),
        library: library.clone(),
        url: url.clone(),
        status,
        join,
        volume: args.volume.clamp(0.0, 100.0),
        score: args.score,
        sounds: score::install_sounds(&std::env::temp_dir().join("lola-sounds"))
            .map_err(|e| tracing::warn!("cheer sounds unavailable: {e}"))
            .ok(),
    });

    let wifi = wifi::Wifi::start(
        wifi::Config {
            iface: args.wifi_iface.clone(),
            hotspot_ssid: args.hotspot_ssid.clone(),
            hotspot_password: wifi::hotspot_password(&state_dir.join("hotspot-password"))
                .context("hotspot password")?,
            fallback: std::time::Duration::from_secs(args.hotspot_after),
        },
        {
            let player = player.clone();
            Arc::new(move || player.send(player::Cmd::RefreshIdle))
        },
    );
    let _ = wifi_cell.set(wifi.clone());

    // After a download: rescan the library, then queue the new song if asked to.
    let on_downloaded: youtube::OnDownloaded = {
        let (library, player, dir) = (library.clone(), player.clone(), args.songs.clone());
        Arc::new(move |path, singer, owner, enqueue| {
            let (library, player, dir) = (library.clone(), player.clone(), dir.clone());
            tokio::spawn(async move {
                match tokio::task::spawn_blocking(move || library::Library::scan(&dir)).await {
                    Ok(Ok(lib)) => {
                        let song = lib.by_path(&path).cloned();
                        *library.write().unwrap() = lib;
                        player.send(player::Cmd::RefreshIdle);
                        match song {
                            Some(song) if enqueue => player.send(player::Cmd::Enqueue { song, singer, owner }),
                            Some(_) => {}
                            None => tracing::warn!("downloaded file not in library: {}", path.display()),
                        }
                    }
                    Ok(Err(e)) => tracing::warn!("rescan after download: {e}"),
                    Err(e) => tracing::warn!("rescan after download: {e}"),
                }
            });
        })
    };
    let on_change: youtube::OnChange = {
        let player = player.clone();
        Arc::new(move || player.send(player::Cmd::RefreshIdle))
    };
    let youtube = youtube::YouTube::start(
        youtube::Config {
            ytdlp: args.ytdlp.clone(),
            deno: args.deno.clone(),
            songs_dir: args.songs.clone(),
            health_video: args.health_video.clone(),
            update_hours: args.update_hours,
        },
        on_downloaded,
        on_change,
    );
    let _ = youtube_cell.set(youtube.clone());

    // Redraw the idle screen when the address changes (Wi-Fi joins, hotspot mode, ...).
    {
        let (url, player) = (url.clone(), player.clone());
        tokio::spawn(async move {
            let mut last = url();
            // Reading the interfaces costs microseconds; redraws happen only on change.
            let mut tick = tokio::time::interval(std::time::Duration::from_millis(500));
            loop {
                tick.tick().await;
                let now = url();
                if now != last {
                    info!("address changed: {now}");
                    player.send(player::Cmd::RefreshIdle);
                    last = now;
                }
            }
        });
    }

    let auth = auth::Auth::load(&state_dir, args.localhost_admin).context("admin PIN")?;
    let app = web::router(web::AppState {
        auth,
        library,
        songs_dir: args.songs.clone(),
        player,
        youtube,
        wifi,
        url: url.clone(),
    });
    let listener = tokio::net::TcpListener::bind((args.bind.as_str(), args.port))
        .await
        .with_context(|| format!("listening on {}:{}", args.bind, args.port))?;
    info!("web UI at {}", url());
    axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>())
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
