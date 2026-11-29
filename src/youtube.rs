//! YouTube: search, download, self-update and a health check, all through the standalone
//! `yt-dlp` binary run as an external command (with Deno as its JS runtime).
//!
//! Search runs directly (several may run at once). Downloads, updates and health checks go
//! through one worker task, one at a time, so an update never replaces yt-dlp mid-download.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde::Serialize;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;
use tracing::{info, warn};

/// Prefer H.264 (hardware decoding on the Pi 4, milestone 1) up to 1080p, AAC audio.
const FORMAT_SORT: &str = "vcodec:h264,res:1080,acodec:m4a";
const SEARCH_RESULTS: usize = 10;
const KEEP_FINISHED_JOBS: usize = 10;

pub struct Config {
    pub ytdlp: PathBuf,
    pub deno: PathBuf,
    pub songs_dir: PathBuf,
    /// Short, stable video downloaded by the health check.
    pub health_video: String,
    /// Run an update (and health check) every this many hours; 0 = only by button.
    pub update_hours: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum Health {
    #[default]
    Unknown,
    Checking,
    Updating,
    Ok,
    Broken {
        error: String,
    },
}

impl Health {
    /// Short text for the idle screen.
    pub fn label(&self) -> &'static str {
        match self {
            Health::Unknown => "YouTube: not checked",
            Health::Checking => "YouTube: checking…",
            Health::Updating => "YouTube: updating…",
            Health::Ok => "YouTube OK",
            Health::Broken { .. } => "YouTube broken",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum JobState {
    Waiting,
    Downloading,
    Done,
    Failed,
}

#[derive(Debug, Clone, Serialize)]
pub struct Job {
    pub id: u64,
    pub video_id: String,
    pub title: String,
    pub singer: String,
    /// Add to the queue when finished.
    pub enqueue: bool,
    /// Anonymous id of the phone that asked (never sent to clients).
    #[serde(skip)]
    pub owner: String,
    pub state: JobState,
    pub percent: f64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Status {
    pub health: Health,
    pub ytdlp_version: Option<String>,
    pub deno_version: Option<String>,
    pub jobs: Vec<Job>,
    /// Output of the last update, for the web page.
    pub last_update: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchResult {
    pub video_id: String,
    pub title: String,
    pub channel: Option<String>,
    pub duration: Option<f64>,
}

/// Called after a successful download: (file path, singer, owner, enqueue).
pub type OnDownloaded = Arc<dyn Fn(PathBuf, String, String, bool) + Send + Sync>;
/// Called whenever the status shown on the idle screen may have changed.
pub type OnChange = Arc<dyn Fn() + Send + Sync>;

enum Work {
    Download(u64),
    Update,
    Check,
}

#[derive(Clone)]
pub struct YouTube {
    cfg: Arc<Config>,
    status: Arc<RwLock<Status>>,
    tx: mpsc::UnboundedSender<Work>,
    next_job: Arc<std::sync::atomic::AtomicU64>,
}

impl YouTube {
    pub fn start(cfg: Config, on_downloaded: OnDownloaded, on_change: OnChange) -> YouTube {
        let cfg = Arc::new(cfg);
        let status = Arc::new(RwLock::new(Status::default()));
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = Worker { cfg: cfg.clone(), status: status.clone(), on_downloaded, on_change };
        tokio::spawn(worker.run(rx));

        // Health check at every start (the machine is stored powered off between parties).
        let _ = tx.send(Work::Check);
        if cfg.update_hours > 0 {
            let tx = tx.clone();
            let every = Duration::from_secs(cfg.update_hours * 3600);
            tokio::spawn(async move {
                let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
                loop {
                    tick.tick().await;
                    if tx.send(Work::Update).is_err() {
                        break;
                    }
                }
            });
        }
        YouTube { cfg, status, tx, next_job: Arc::default() }
    }

    pub fn status(&self) -> Status {
        self.status.read().unwrap().clone()
    }

    pub fn health_label(&self) -> &'static str {
        self.status.read().unwrap().health.label()
    }

    pub fn update(&self) {
        let _ = self.tx.send(Work::Update);
    }

    pub fn check(&self) {
        let _ = self.tx.send(Work::Check);
    }

    pub fn download(
        &self,
        video_id: String,
        title: String,
        singer: String,
        owner: String,
        enqueue: bool,
    ) -> Result<u64> {
        if !crate::library::is_youtube_id(&video_id) {
            bail!("not a YouTube video id: {video_id:?}");
        }
        let id = self.next_job.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        {
            let mut s = self.status.write().unwrap();
            if s.jobs.iter().any(|j| j.video_id == video_id && matches!(j.state, JobState::Waiting | JobState::Downloading)) {
                bail!("already downloading");
            }
            s.jobs.push(Job {
                id,
                video_id,
                title,
                singer,
                enqueue,
                owner,
                state: JobState::Waiting,
                percent: 0.0,
                error: None,
            });
        }
        let _ = self.tx.send(Work::Download(id));
        Ok(id)
    }

    /// `ytsearchN:` search. Adds "karaoke" unless the query already says so.
    pub async fn search(&self, query: &str) -> Result<Vec<SearchResult>> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let query = if query.to_lowercase().contains("karaoke") {
            query.to_string()
        } else {
            format!("{query} karaoke")
        };
        let mut cmd = ytdlp(&self.cfg);
        cmd.args(["--flat-playlist", "-J"]).arg(format!("ytsearch{SEARCH_RESULTS}:{query}"));
        let out = run(cmd, Duration::from_secs(45)).await?;
        let json: Value = serde_json::from_slice(&out.stdout).context("yt-dlp search output")?;
        let results = json["entries"]
            .as_array()
            .map(|entries| {
                entries
                    .iter()
                    .filter_map(|e| {
                        let video_id = e["id"].as_str()?.to_string();
                        crate::library::is_youtube_id(&video_id).then(|| SearchResult {
                            video_id,
                            title: e["title"].as_str().unwrap_or("?").to_string(),
                            channel: e["channel"].as_str().or(e["uploader"].as_str()).map(String::from),
                            duration: e["duration"].as_f64(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(results)
    }
}

struct Worker {
    cfg: Arc<Config>,
    status: Arc<RwLock<Status>>,
    on_downloaded: OnDownloaded,
    on_change: OnChange,
}

impl Worker {
    async fn run(self, mut rx: mpsc::UnboundedReceiver<Work>) {
        self.refresh_versions().await;
        while let Some(work) = rx.recv().await {
            match work {
                Work::Download(id) => self.download(id).await,
                Work::Update => {
                    self.set_health(Health::Updating);
                    let report = self.update().await;
                    info!("update finished:\n{report}");
                    self.status.write().unwrap().last_update = Some(report);
                    self.refresh_versions().await;
                    self.health_check().await;
                }
                Work::Check => self.health_check().await,
            }
        }
    }

    fn set_health(&self, h: Health) {
        self.status.write().unwrap().health = h;
        (self.on_change)();
    }

    fn update_job(&self, id: u64, f: impl FnOnce(&mut Job)) {
        let mut s = self.status.write().unwrap();
        if let Some(j) = s.jobs.iter_mut().find(|j| j.id == id) {
            f(j);
        }
        // Forget old finished jobs.
        let finished = s.jobs.iter().filter(|j| matches!(j.state, JobState::Done | JobState::Failed)).count();
        if finished > KEEP_FINISHED_JOBS {
            let mut drop = finished - KEEP_FINISHED_JOBS;
            s.jobs.retain(|j| {
                let old = matches!(j.state, JobState::Done | JobState::Failed) && drop > 0;
                if old {
                    drop -= 1;
                }
                !old
            });
        }
    }

    async fn download(&self, id: u64) {
        let Some(job) = self.status.read().unwrap().jobs.iter().find(|j| j.id == id).cloned() else {
            return;
        };
        self.update_job(id, |j| j.state = JobState::Downloading);
        info!("downloading {} ({:?})", job.video_id, job.title);
        match self.fetch(&job).await {
            Ok(path) => {
                info!("downloaded {}", path.display());
                self.update_job(id, |j| {
                    j.state = JobState::Done;
                    j.percent = 100.0;
                });
                (self.on_downloaded)(path, job.singer.clone(), job.owner.clone(), job.enqueue);
            }
            Err(e) => {
                warn!("download of {} failed: {e:#}", job.video_id);
                self.update_job(id, |j| {
                    j.state = JobState::Failed;
                    j.error = Some(format!("{e:#}"));
                });
            }
        }
    }

    /// Downloads into the songs directory as `Title---<id>.mp4` (pikaraoke's naming).
    /// Partial files go to a hidden directory, which the library scan skips.
    async fn fetch(&self, job: &Job) -> Result<PathBuf> {
        let tmp = self.cfg.songs_dir.join(".lola-tmp");
        tokio::fs::create_dir_all(&tmp).await?;
        let mut cmd = ytdlp(&self.cfg);
        cmd.args(["-S", FORMAT_SORT, "--merge-output-format", "mp4", "--no-playlist"])
            .arg("--paths")
            .arg(format!("temp:{}", tmp.display()))
            .arg("-o")
            .arg(self.cfg.songs_dir.join("%(title)s---%(id)s.%(ext)s"))
            .args(["--no-simulate", "--print", "after_move:filepath", "--progress", "--newline"])
            .args(["--progress-template", "download:PROGRESS %(progress._percent_str)s"])
            .arg(format!("https://www.youtube.com/watch?v={}", job.video_id))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().context("starting yt-dlp")?;
        let stdout = child.stdout.take().unwrap();
        let mut stderr = child.stderr.take().unwrap();
        let err_task = tokio::spawn(async move {
            let mut buf = String::new();
            let _ = stderr.read_to_string(&mut buf).await;
            buf
        });

        let mut path = None;
        let mut lines = BufReader::new(stdout).lines();
        let read = async {
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(p) = line.strip_prefix("PROGRESS") {
                    if let Ok(pct) = p.trim().trim_end_matches('%').parse::<f64>() {
                        self.update_job(job.id, |j| j.percent = pct);
                    }
                } else if line.starts_with('/') {
                    path = Some(PathBuf::from(line));
                }
            }
        };
        if tokio::time::timeout(Duration::from_secs(15 * 60), read).await.is_err() {
            let _ = child.kill().await;
            bail!("timed out after 15 minutes");
        }
        let status = child.wait().await?;
        let stderr = err_task.await.unwrap_or_default();
        if !status.success() {
            bail!("{}", last_error(&stderr).unwrap_or_else(|| format!("yt-dlp failed ({status})")));
        }
        let path = path.ok_or_else(|| anyhow!("yt-dlp did not report the file"))?;
        if !path.starts_with(&self.cfg.songs_dir) || !path.exists() {
            bail!("unexpected download location {}", path.display());
        }
        Ok(path)
    }

    /// Downloads the fixed health video into a scratch directory. Retries a few times,
    /// because the network may not be up yet right after boot.
    async fn health_check(&self) {
        self.set_health(Health::Checking);
        let dir = std::env::temp_dir().join("lola-health");
        let mut last = String::new();
        for attempt in 1..=3 {
            let _ = tokio::fs::remove_dir_all(&dir).await;
            let mut cmd = ytdlp(&self.cfg);
            cmd.args(["-S", FORMAT_SORT, "--merge-output-format", "mp4", "--no-playlist"])
                .arg("-o")
                .arg(dir.join("%(id)s.%(ext)s"))
                .arg(format!("https://www.youtube.com/watch?v={}", self.cfg.health_video));
            match run(cmd, Duration::from_secs(180)).await {
                Ok(_) if dir.join(format!("{}.mp4", self.cfg.health_video)).exists() => {
                    let _ = tokio::fs::remove_dir_all(&dir).await;
                    info!("YouTube health check: OK");
                    self.set_health(Health::Ok);
                    return;
                }
                Ok(_) => last = "download produced no file".into(),
                Err(e) => last = format!("{e:#}"),
            }
            warn!("YouTube health check attempt {attempt} failed: {last}");
            if attempt < 3 {
                tokio::time::sleep(Duration::from_secs(20)).await;
            }
        }
        let _ = tokio::fs::remove_dir_all(&dir).await;
        self.set_health(Health::Broken { error: last });
    }

    /// `yt-dlp -U`, then `deno upgrade`. Returns a short report.
    async fn update(&self) -> String {
        let mut report = String::new();
        for (name, cmd) in [
            ("yt-dlp", plain(&self.cfg.ytdlp, &["-U"])),
            ("deno", plain(&self.cfg.deno, &["upgrade"])),
        ] {
            let text = match run(cmd, Duration::from_secs(300)).await {
                Ok(out) => summary(&out.stdout, &out.stderr),
                Err(e) => format!("FAILED: {e:#}"),
            };
            report.push_str(&format!("{name}: {text}\n"));
        }
        report
    }

    async fn refresh_versions(&self) {
        let yt = version(plain(&self.cfg.ytdlp, &["--version"])).await;
        let deno = version(plain(&self.cfg.deno, &["--version"])).await;
        let mut s = self.status.write().unwrap();
        s.ytdlp_version = yt;
        s.deno_version = deno;
    }
}

/// yt-dlp with lola's fixed options: no user config, Deno as JS runtime, low CPU priority.
fn ytdlp(cfg: &Config) -> Command {
    let mut cmd = plain(&cfg.ytdlp, &["--ignore-config", "--no-warnings"]);
    cmd.arg("--js-runtimes").arg(format!("deno:{}", cfg.deno.display()));
    cmd
}

/// A command at lowered CPU priority, killed if lola drops it.
fn plain(bin: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(bin);
    cmd.args(args).stdin(Stdio::null()).kill_on_drop(true);
    // SAFETY: nice() is async-signal-safe and touches no memory of the parent.
    unsafe {
        cmd.pre_exec(|| {
            libc::nice(10);
            Ok(())
        });
    }
    cmd
}

async fn run(mut cmd: Command, timeout: Duration) -> Result<std::process::Output> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let child = cmd.spawn().context("starting process")?;
    let out = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .map_err(|_| anyhow!("timed out after {} s", timeout.as_secs()))??;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("{}", last_error(&stderr).unwrap_or_else(|| format!("exit status {}", out.status)));
    }
    Ok(out)
}

async fn version(cmd: Command) -> Option<String> {
    let out = run(cmd, Duration::from_secs(30)).await.ok()?;
    String::from_utf8_lossy(&out.stdout).lines().next().map(|l| l.trim().to_string())
}

/// The last `ERROR:` line of yt-dlp's stderr, or its last non-empty line.
fn last_error(stderr: &str) -> Option<String> {
    let lines: Vec<&str> = stderr.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines
        .iter()
        .rev()
        .find(|l| l.starts_with("ERROR"))
        .or(lines.last())
        .map(|l| l.chars().take(300).collect())
}

fn summary(stdout: &[u8], stderr: &[u8]) -> String {
    let text = format!("{}\n{}", String::from_utf8_lossy(stdout), String::from_utf8_lossy(stderr));
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines.iter().rev().take(2).rev().cloned().collect::<Vec<_>>().join(" / ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_lines() {
        let e = "[youtube] x: Downloading\nERROR: [youtube] x: Video unavailable\n\n";
        assert_eq!(last_error(e).unwrap(), "ERROR: [youtube] x: Video unavailable");
        assert_eq!(last_error("just this\n").unwrap(), "just this");
        assert!(last_error("\n \n").is_none());
    }

    #[test]
    fn labels() {
        assert_eq!(Health::Ok.label(), "YouTube OK");
        assert_eq!(Health::Broken { error: "x".into() }.label(), "YouTube broken");
    }
}
