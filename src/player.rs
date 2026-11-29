//! The player: owns the queue and the mpv process.
//!
//! One task (the "actor") runs mpv, talks to it over the IPC socket and processes
//! commands from the web UI. Queue logic lives in [`Core`], which does no I/O so it
//! can be unit-tested.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tracing::{info, warn};

use crate::idle;
use crate::library::{Kind, Library, Song};
use crate::mpv::Mpv;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Item {
    /// Queue entry id (not the song id); unique for the lifetime of the process.
    pub id: u64,
    pub song_id: String,
    pub title: String,
    pub singer: String,
    #[serde(skip)]
    pub song: Song,
    /// Anonymous id of the phone that added it (never sent to clients).
    #[serde(skip)]
    pub owner: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Snapshot {
    pub now_playing: Option<Item>,
    pub queue: Vec<Item>,
    pub paused: bool,
    /// mpv software volume, 0–100 %.
    pub volume: f64,
    pub position: Option<f64>,
    pub duration: Option<f64>,
    pub mpv_running: bool,
    /// The score while it is on the screen; gone afterwards (scores are not kept).
    pub score: Option<Scored>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Scored {
    pub title: String,
    pub singer: String,
    pub score: u32,
    pub comment: &'static str,
    #[serde(skip)]
    pub cheer: crate::score::Cheer,
}

/// The rolling number before the score lands: frame delays in ms. About 1.1 s at full speed,
/// then a smooth spin-down (each step ~10 % longer than the last) so it reads as slowing, not as
/// lag. They add up to score::ROLL_SECS (2.4 s), when the drum roll in the clip hits.
const ROLL_MS: [u64; 54] = [
    30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, // 1110
    33, 36, 40, 43, 48, 52, 57, 63, 69, 76, 83, 91, 100, 110, 120, 132, 137,
];
// The rolling number must land exactly on the drum roll's hit in the clips: checked at compile time.
const _: () = {
    let (mut i, mut sum) = (0, 0);
    while i < ROLL_MS.len() {
        sum += ROLL_MS[i];
        i += 1;
    }
    assert!(sum == (crate::score::ROLL_SECS * 1000.0) as u64, "ROLL_MS must add up to ROLL_SECS");
};
/// How long the final score stays on the screen before the next song starts (the crowd in the
/// clip fades out by then), and the frame interval of the confetti meanwhile.
const SCORE_HOLD_SECS: u64 = 5;
/// If the clip's start isn't reported within this time, the number rolls without waiting.
const ROLL_START_TIMEOUT_MS: u64 = 800;
const CONFETTI_FRAME_MS: u64 = 50;

#[derive(Debug, PartialEq)]
#[allow(clippy::large_enum_variant)] // short-lived, one at a time
pub enum Action {
    Load(Item),
    Stop,
    Nothing,
}

/// Queue state machine.
///
/// mpv reports `start-file`/`end-file` events with a `playlist_entry_id`. We only advance
/// on the end of the entry we know is current, so a stale `end-file` (e.g. the old song
/// ending while a skip is already loading the next one) can never skip a second song.
#[derive(Debug, Default)]
pub struct Core {
    queue: VecDeque<Item>,
    current: Option<Item>,
    current_entry: Option<i64>,
    pending_loads: u32,
    next_id: u64,
}

impl Core {
    pub fn enqueue(&mut self, song: Song, singer: String, owner: String) -> Action {
        self.next_id += 1;
        self.queue.push_back(Item {
            id: self.next_id,
            song_id: song.id.clone(),
            title: song.title.clone(),
            singer,
            song,
            owner,
        });
        if self.current.is_none() { self.advance() } else { Action::Nothing }
    }

    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.queue.len();
        self.queue.retain(|i| i.id != id);
        self.queue.len() != before
    }

    pub fn skip(&mut self) -> Action {
        if self.current.is_none() { Action::Nothing } else { self.advance() }
    }

    fn advance(&mut self) -> Action {
        self.current_entry = None;
        match self.queue.pop_front() {
            Some(item) => {
                self.current = Some(item.clone());
                self.pending_loads += 1;
                Action::Load(item)
            }
            None => match self.current.take() {
                Some(_) => Action::Stop,
                None => Action::Nothing,
            },
        }
    }

    pub fn on_start_file(&mut self, entry: i64) {
        if self.pending_loads > 0 {
            self.pending_loads -= 1;
            if self.pending_loads == 0 {
                self.current_entry = Some(entry);
            }
        }
    }

    /// The item that just finished, if `entry` is the current song and it played to the end.
    pub fn finished(&self, entry: Option<i64>, reason: &str) -> Option<Item> {
        let ours = entry.is_some() && entry == self.current_entry;
        if ours && reason == "eof" { self.current.clone() } else { None }
    }

    pub fn on_end_file(&mut self, entry: Option<i64>, reason: &str) -> Action {
        let ours = entry.is_some() && entry == self.current_entry;
        if ours && matches!(reason, "eof" | "error") { self.advance() } else { Action::Nothing }
    }

    /// The load never reached mpv (e.g. a broken zip): move on.
    pub fn load_failed(&mut self) -> Action {
        self.pending_loads = self.pending_loads.saturating_sub(1);
        self.advance()
    }

    /// mpv was (re)started: whatever was playing is gone.
    pub fn reset_playback(&mut self) {
        self.current = None;
        self.current_entry = None;
        self.pending_loads = 0;
    }

    pub fn is_idle(&self) -> bool {
        self.current.is_none()
    }

    pub fn has_queue(&self) -> bool {
        !self.queue.is_empty()
    }

    fn fill(&self, s: &mut Snapshot) {
        s.now_playing = self.current.clone();
        s.queue = self.queue.iter().cloned().collect();
    }
}

pub enum Cmd {
    Enqueue { song: Song, singer: String, owner: String },
    Remove(u64),
    Skip,
    TogglePause,
    SetVolume(f64),
    RefreshIdle,
    /// A frame of the rolling number (`Some(n)`) or the final score (`None`), for this token.
    ScoreFrame { token: u64, rolling: Option<u32>, frame: u32 },
    /// Start the rolling number for this token (sent when the clip starts, or on a timeout).
    StartRoll(u64),
    /// The score display with this token is over.
    ScoreDone(u64),
    /// Admin demo: the score display without a song (only while nothing plays). A fixed score
    /// can be given to try a particular reaction.
    ScoreDemo { singer: String, score: Option<u32> },
}

#[derive(Clone)]
pub struct Player {
    tx: mpsc::UnboundedSender<Cmd>,
    state: Arc<RwLock<Snapshot>>,
}

impl Player {
    pub fn send(&self, cmd: Cmd) {
        let _ = self.tx.send(cmd);
    }

    pub fn snapshot(&self) -> Snapshot {
        self.state.read().unwrap().clone()
    }
}

pub struct Config {
    pub mpv_binary: String,
    pub socket: PathBuf,
    /// Output-related mpv arguments (video output, decoder, audio device).
    pub output_args: Vec<String>,
    pub library: Arc<RwLock<Library>>,
    pub url: Arc<dyn Fn() -> String + Send + Sync>,
    /// Status line for the idle screen (YouTube health).
    pub status: Arc<dyn Fn() -> String + Send + Sync>,
    /// Hotspot SSID and password while in hotspot mode (second QR code on the idle screen).
    pub join: Arc<dyn Fn() -> Option<(String, String)> + Send + Sync>,
    /// Software volume at start, 0–100 %.
    pub volume: f64,
    /// Show a random score after each song sung to the end.
    pub score: bool,
    /// Directory with the cheer clips (see score::install_sounds); none: silent scores.
    pub sounds: Option<PathBuf>,
}

pub fn start(cfg: Config) -> Player {
    let (tx, rx) = mpsc::unbounded_channel();
    let state = Arc::new(RwLock::new(Snapshot { volume: cfg.volume, ..Snapshot::default() }));
    let actor = Actor {
        cfg,
        core: Core::default(),
        state: state.clone(),
        rx,
        tx: tx.clone(),
        rng: crate::score::Rng::new(),
        held: None,
        score_token: 0,
        sfx_loads: 0,
        roll_waiting: None,
    };
    tokio::spawn(actor.run());
    Player { tx, state }
}

struct Actor {
    cfg: Config,
    core: Core,
    state: Arc<RwLock<Snapshot>>,
    rx: mpsc::UnboundedReceiver<Cmd>,
    /// For messages to itself (end of the score display).
    tx: mpsc::UnboundedSender<Cmd>,
    rng: crate::score::Rng,
    /// The next song, held back while the score is on the screen.
    held: Option<Action>,
    score_token: u64,
    /// Cheer clips loaded into mpv whose start-file event hasn't arrived yet. Their start must
    /// not clear the score screen or count as a queued song starting.
    sfx_loads: u32,
    /// Token of a score whose rolling number waits for its clip to start (to stay in sync).
    roll_waiting: Option<u64>,
}

impl Actor {
    async fn run(mut self) {
        loop {
            if let Err(e) = self.run_mpv().await {
                warn!("mpv: {e:#}");
            }
            self.core.reset_playback();
            self.held = None; // mpv is gone: no song is waiting for the score to end
            self.score_token += 1;
            self.sfx_loads = 0;
            self.roll_waiting = None;
            {
                let mut s = self.state.write().unwrap();
                s.mpv_running = false;
                s.position = None;
                s.duration = None;
                self.core.fill(&mut s);
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    /// Runs one mpv process until it exits or its socket closes.
    async fn run_mpv(&mut self) -> Result<()> {
        let _ = std::fs::remove_file(&self.cfg.socket);
        let mut cmd = tokio::process::Command::new(&self.cfg.mpv_binary);
        cmd.arg("--no-config")
            .arg("--idle=yes")
            .arg("--force-window=yes")
            .arg("--no-terminal")
            .arg("--keep-open=no")
            .arg("--input-default-bindings=no")
            // No on-screen controller: its idle screen ("Drop files or URLs to play here") would
            // show behind ours, and it is useless without a mouse. --load-scripts only covers
            // external scripts. No ytdl hook either: lola runs yt-dlp itself.
            .args(["--osc=no", "--ytdl=no", "--load-scripts=no"])
            .arg(format!("--input-ipc-server={}", self.cfg.socket.display()))
            .arg(format!("--volume={}", self.state.read().unwrap().volume))
            .args(&self.cfg.output_args)
            .stdin(Stdio::null())
            .kill_on_drop(true);
        // If lola dies without cleaning up (crash, SIGKILL), the kernel kills mpv too.
        // Otherwise an orphaned mpv would keep the screen and block the next start.
        // SAFETY: prctl is async-signal-safe and touches no memory of the parent.
        unsafe {
            cmd.pre_exec(|| {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cmd
            .spawn()
            .with_context(|| format!("starting {}", self.cfg.mpv_binary))?;

        let (mpv, mut events) = connect_with_retry(&self.cfg.socket, &mut child).await?;
        info!("mpv started");
        for (i, prop) in ["time-pos", "duration", "pause", "osd-dimensions", "volume"].iter().enumerate() {
            mpv.command(vec![json!("observe_property"), json!(i + 1), json!(prop)]).await?;
        }
        self.state.write().unwrap().mpv_running = true;

        // Resume the queue after an mpv restart, or show the idle screen.
        if self.core.has_queue() {
            let action = self.core.advance();
            self.apply(&mpv, action).await;
        }
        self.publish();
        if self.core.is_idle() {
            self.draw_idle(&mpv).await;
        }

        loop {
            tokio::select! {
                cmd = self.rx.recv() => {
                    let Some(cmd) = cmd else { return Ok(()) };
                    self.handle_cmd(&mpv, cmd).await;
                }
                ev = events.recv() => {
                    let Some(ev) = ev else { bail!("mpv connection closed") };
                    self.handle_event(&mpv, ev).await;
                }
                status = child.wait() => {
                    bail!("mpv exited: {}", status.map(|s| s.to_string()).unwrap_or_else(|e| e.to_string()));
                }
            }
            self.publish();
        }
    }

    async fn handle_cmd(&mut self, mpv: &Mpv, cmd: Cmd) {
        match cmd {
            Cmd::Enqueue { song, singer, owner } => {
                info!("queued {:?} for {:?}", song.title, singer);
                let action = self.core.enqueue(song, singer, owner);
                self.apply(mpv, action).await;
            }
            Cmd::Remove(id) => {
                if self.core.remove(id) {
                    info!("removed queue entry {id}");
                }
            }
            Cmd::Skip if self.held.is_some() => {
                // Skip during the score display: on to the next song right away.
                info!("skip (score)");
                self.end_score(mpv).await;
            }
            Cmd::Skip => {
                info!("skip");
                let action = self.core.skip();
                self.apply(mpv, action).await;
            }
            Cmd::TogglePause => {
                if !self.core.is_idle() {
                    info!("pause/resume");
                    let _ = mpv.command(vec![json!("cycle"), json!("pause")]).await;
                }
            }
            Cmd::SetVolume(v) => {
                let v = v.clamp(0.0, 100.0).round();
                info!("volume {v} %");
                if let Err(e) = mpv.set("volume", json!(v)).await {
                    warn!("setting volume: {e:#}");
                }
            }
            Cmd::ScoreDemo { singer, score } => {
                if self.core.is_idle() && self.held.is_none() && self.roll_waiting.is_none() {
                    info!("score demo for {singer:?}");
                    self.show_score_for("(demo)".into(), singer, score, Action::Nothing, mpv).await;
                }
            }
            Cmd::StartRoll(token) => {
                if self.roll_waiting == Some(token) {
                    self.start_roll(token);
                }
            }
            Cmd::ScoreFrame { token, rolling, frame } => {
                if token == self.score_token {
                    self.draw_score(mpv, rolling, frame).await;
                }
            }
            Cmd::ScoreDone(token) => {
                if token == self.score_token {
                    self.end_score(mpv).await;
                }
            }
            Cmd::RefreshIdle => {
                if self.core.is_idle() {
                    self.draw_idle(mpv).await;
                } else {
                    self.draw_playing(mpv).await; // e.g. the address changed
                }
            }
        }
    }

    async fn handle_event(&mut self, mpv: &Mpv, ev: Value) {
        let entry = ev.get("playlist_entry_id").and_then(Value::as_i64);
        match ev.get("event").and_then(Value::as_str) {
            Some("start-file") if self.sfx_loads > 0 => {
                self.sfx_loads -= 1; // a score clip, not a song: leave screen and queue alone
                if let Some(token) = self.roll_waiting {
                    self.start_roll(token); // the drum roll is playing: roll the number now
                }
            }
            Some("start-file") => {
                if let Some(e) = entry {
                    self.core.on_start_file(e);
                }
                for id in [1, 3] {
                    let _ = mpv.named(json!({"name": "osd-overlay", "id": id, "format": "none", "data": ""})).await;
                }
                self.draw_playing(mpv).await;
            }
            Some("end-file") => {
                let reason = ev.get("reason").and_then(Value::as_str).unwrap_or("");
                if reason == "error" {
                    let err = ev.get("file_error").cloned().unwrap_or_default();
                    warn!("mpv could not play a file: {err}");
                }
                let finished = self.core.finished(entry, reason);
                let action = self.core.on_end_file(entry, reason);
                match finished {
                    Some(item) if self.cfg.score => self.show_score(mpv, item, action).await,
                    _ => self.apply(mpv, action).await,
                }
            }
            Some("property-change") if ev.get("name").and_then(Value::as_str) == Some("osd-dimensions") => {
                // The screen size is often unknown right after start, and the black bars change
                // with every song's aspect ratio: redraw whichever overlay is showing.
                if self.core.is_idle() {
                    self.draw_idle(mpv).await;
                } else {
                    self.draw_playing(mpv).await;
                }
            }
            Some("property-change") => {
                let data = ev.get("data");
                let mut s = self.state.write().unwrap();
                match ev.get("name").and_then(Value::as_str) {
                    Some("time-pos") => s.position = data.and_then(Value::as_f64),
                    Some("duration") => s.duration = data.and_then(Value::as_f64),
                    Some("pause") => s.paused = data.and_then(Value::as_bool).unwrap_or(false),
                    Some("volume") => {
                        if let Some(v) = data.and_then(Value::as_f64) {
                            s.volume = v;
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    async fn apply(&mut self, mpv: &Mpv, mut action: Action) {
        // A failed load moves on to the next song, which may fail too.
        loop {
            match action {
                Action::Nothing => return,
                Action::Stop => {
                    let _ = mpv.command(vec![json!("stop")]).await;
                    self.draw_idle(mpv).await;
                    return;
                }
                Action::Load(item) => match load(mpv, &item).await {
                    Ok(()) => {
                        info!("playing {:?} for {:?}", item.title, item.singer);
                        return;
                    }
                    Err(e) => {
                        warn!("cannot play {:?}: {e:#}", item.song_id);
                        action = self.core.load_failed();
                        if action == Action::Nothing {
                            self.draw_idle(mpv).await;
                        }
                    }
                },
            }
        }
    }

    /// Shows the score for the song that just ended: a rolling number that slows down and lands,
    /// then the comment. The next song waits until it is over.
    async fn show_score(&mut self, mpv: &Mpv, item: Item, next: Action) {
        self.show_score_for(item.title, item.singer, None, next, mpv).await;
    }

    async fn show_score_for(&mut self, title: String, singer: String, fixed: Option<u32>, next: Action, mpv: &Mpv) {
        let score = match fixed {
            _ if crate::score::is_tobi(&singer) => crate::score::score_for(&singer, &mut self.rng),
            Some(s) => s.clamp(40, 100),
            None => crate::score::score_for(&singer, &mut self.rng),
        };
        let cheer = crate::score::cheer(score);
        let item = (title, singer);
        let scored = Scored {
            title: item.0.clone(),
            singer: item.1.clone(),
            score,
            comment: crate::score::comment(score, cheer, &mut self.rng),
            cheer,
        };
        info!("score {score} for {:?} ({:?}), {cheer:?}", item.1, item.0);
        // The address overlay belongs to the song that just ended.
        let _ = mpv.named(json!({"name": "osd-overlay", "id": 2, "format": "none", "data": ""})).await;
        self.state.write().unwrap().score = Some(scored);
        match next {
            Action::Load(_) => self.held = Some(next),
            other => self.apply(mpv, other).await, // nothing next: idle screen underneath
        }
        self.score_token += 1;
        let token = self.score_token;
        // Play the clip (drum roll, hit, crowd); the number starts rolling when the clip starts.
        if self.play_cheer(mpv, cheer).await {
            self.roll_waiting = Some(token);
            let tx = self.tx.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(ROLL_START_TIMEOUT_MS)).await;
                let _ = tx.send(Cmd::StartRoll(token));
            });
        } else {
            self.start_roll(token);
        }
    }

    /// Sends the frames of the score display: the rolling number, then the landed score with
    /// confetti, then the end.
    fn start_roll(&mut self, token: u64) {
        self.roll_waiting = None;
        let tx = self.tx.clone();
        let mut rng = crate::score::Rng::new();
        tokio::spawn(async move {
            let mut frame = 0;
            for ms in ROLL_MS {
                let rolling = Some(crate::score::rolling(&mut rng));
                if tx.send(Cmd::ScoreFrame { token, rolling, frame }).is_err() {
                    return;
                }
                frame += 1;
                tokio::time::sleep(Duration::from_millis(ms)).await;
            }
            // Landed: frame `landing` plays the cheer; later frames only move the confetti.
            for _ in 0..(SCORE_HOLD_SECS * 1000 / CONFETTI_FRAME_MS) {
                if tx.send(Cmd::ScoreFrame { token, rolling: None, frame }).is_err() {
                    return;
                }
                frame += 1;
                tokio::time::sleep(Duration::from_millis(CONFETTI_FRAME_MS)).await;
            }
            let _ = tx.send(Cmd::ScoreDone(token));
        });
    }

    /// One frame of the score screen: a rolling number with a little confetti, or the final
    /// score with the comment and confetti matching the cheer. The first final frame plays the cheer.
    async fn draw_score(&mut self, mpv: &Mpv, rolling: Option<u32>, frame: u32) {
        let Some(s) = self.state.read().unwrap().score.clone() else { return };
        let d = mpv.get("osd-dimensions").await.unwrap_or_default();
        let num = |k: &str, def: f64| d.get(k).and_then(Value::as_f64).filter(|&x| x > 0.0).unwrap_or(def);
        let (w, h) = (num("w", 1280.0), num("h", 720.0));
        // No confetti while rolling (it would give the result away); it bursts when the score lands.
        let data = match rolling {
            Some(n) => idle::score(&s.singer, n, "", "FFFFFF", w, h, None),
            None => {
                let (count, waves) = s.cheer.confetti();
                let burst = idle::Burst {
                    t: frame.saturating_sub(ROLL_MS.len() as u32),
                    count,
                    waves,
                    vegetables: s.cheer == crate::score::Cheer::Boo,
                };
                idle::score(&s.singer, s.score, s.comment, s.cheer.color(), w, h, Some(burst))
            }
        };
        let cmd = json!({"name": "osd-overlay", "id": 3, "format": "ass-events", "z": 10,
                         "data": data, "res_x": w as i64, "res_y": h as i64});
        if let Err(e) = mpv.named(cmd).await {
            warn!("drawing the score: {e:#}");
        }
    }

    /// Plays a score clip through mpv (so lola's volume applies). mpv is idle at this point:
    /// the song has ended and the next one is held back. Returns whether a clip was started.
    async fn play_cheer(&mut self, mpv: &Mpv, cheer: crate::score::Cheer) -> bool {
        let Some(dir) = &self.cfg.sounds else { return false };
        let path = dir.join(cheer.file_name());
        let Some(p) = path.to_str() else { return false };
        // The last song's per-file settings must not apply to the clip.
        let _ = mpv.command(vec![json!("change-list"), json!("audio-files"), json!("clr"), json!("")]).await;
        let _ = mpv.set("vf", json!("")).await;
        let _ = mpv.set("pause", json!(false)).await;
        self.sfx_loads += 1;
        match mpv.command(vec![json!("loadfile"), json!(p), json!("replace")]).await {
            Ok(_) => true,
            Err(e) => {
                self.sfx_loads -= 1;
                warn!("playing the score clip: {e:#}");
                false
            }
        }
    }

    /// Removes the score and starts the song that was held back, if any. Scores are not kept.
    async fn end_score(&mut self, mpv: &Mpv) {
        self.score_token += 1; // a pending timer no longer matters
        self.state.write().unwrap().score = None;
        let _ = mpv.named(json!({"name": "osd-overlay", "id": 3, "format": "none", "data": ""})).await;
        if let Some(action) = self.held.take() {
            self.apply(mpv, action).await;
        }
    }

    /// The address while a song plays (bottom left; in the black bar if there is one): overlay 2.
    async fn draw_playing(&self, mpv: &Mpv) {
        let d = mpv.get("osd-dimensions").await.unwrap_or_default();
        let num = |k: &str| d.get(k).and_then(Value::as_f64).unwrap_or(0.0);
        let (w, h) = (num("w"), num("h"));
        if w <= 0.0 || h <= 0.0 {
            return; // not known yet; the osd-dimensions event will bring us back
        }
        let data = idle::playing(&(self.cfg.url)(), h, num("ml"));
        let cmd = json!({"name": "osd-overlay", "id": 2, "format": "ass-events",
                         "data": data, "res_x": w as i64, "res_y": h as i64});
        if let Err(e) = mpv.named(cmd).await {
            warn!("drawing the address overlay: {e:#}");
        }
    }

    async fn draw_idle(&self, mpv: &Mpv) {
        let _ = mpv.named(json!({"name": "osd-overlay", "id": 2, "format": "none", "data": ""})).await;
        let dim = |v: Result<Value>| v.ok().and_then(|v| v.as_f64()).filter(|&x| x > 0.0);
        let w = dim(mpv.get("osd-width").await).unwrap_or(1280.0);
        let h = dim(mpv.get("osd-height").await).unwrap_or(720.0);
        let songs = self.cfg.library.read().unwrap().len();
        let info = idle::Idle {
            url: (self.cfg.url)(),
            songs,
            status: (self.cfg.status)(),
            join: (self.cfg.join)(),
        };
        let data = idle::ass(&info, w, h);
        let cmd = json!({"name": "osd-overlay", "id": 1, "format": "ass-events",
                         "data": data, "res_x": w as i64, "res_y": h as i64});
        if let Err(e) = mpv.named(cmd).await {
            warn!("drawing idle screen: {e:#}");
        }
    }

    fn publish(&self) {
        let mut s = self.state.write().unwrap();
        self.core.fill(&mut s);
        if self.core.is_idle() {
            s.position = None;
            s.duration = None;
            s.paused = false;
        }
    }
}

/// Sets per-song options and loads the file.
async fn load(mpv: &Mpv, item: &Item) -> Result<()> {
    let song = &item.song;
    let (file, audio, vf) = match song.kind {
        Kind::Video => (song.path.clone(), None, ""),
        // CD+G is 300 frames/s; showing 30 halves the CPU load (milestone 1).
        Kind::Cdg => (song.path.clone(), song.audio.clone(), "fps=30"),
        Kind::Zip => {
            let path = song.path.clone();
            let (cdg, mp3) = tokio::task::spawn_blocking(move || extract_zip(&path)).await??;
            (cdg, Some(mp3), "fps=30")
        }
    };
    mpv.command(vec![json!("change-list"), json!("audio-files"), json!("clr"), json!("")]).await?;
    if let Some(a) = audio {
        mpv.command(vec![json!("change-list"), json!("audio-files"), json!("append"), json!(path_str(&a)?)])
            .await?;
    }
    mpv.set("vf", json!(vf)).await?;
    mpv.set("pause", json!(false)).await?;
    mpv.command(vec![json!("loadfile"), json!(path_str(&file)?), json!("replace")]).await?;
    let label = if item.singer.is_empty() {
        item.title.clone()
    } else {
        format!("{}  —  {}", item.title, item.singer)
    };
    let _ = mpv.command(vec![json!("show-text"), json!(label), json!(6000)]).await;
    Ok(())
}

fn path_str(p: &Path) -> Result<&str> {
    p.to_str().ok_or_else(|| anyhow!("non-UTF-8 path {}", p.display()))
}

/// Extracts the `.cdg` and `.mp3` of a zipped CD+G song into a scratch directory.
fn extract_zip(path: &Path) -> Result<(PathBuf, PathBuf)> {
    let dir = std::env::temp_dir().join("lola-zip");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let mut zip = zip::ZipArchive::new(std::fs::File::open(path)?)?;
    let (mut cdg, mut mp3) = (None, None);
    for i in 0..zip.len() {
        let mut f = zip.by_index(i)?;
        if !f.is_file() {
            continue;
        }
        let name = f.name()?.to_ascii_lowercase();
        let (slot, out) = if name.ends_with(".cdg") {
            (&mut cdg, dir.join("song.cdg"))
        } else if name.ends_with(".mp3") {
            (&mut mp3, dir.join("song.mp3"))
        } else {
            continue;
        };
        if slot.is_none() {
            std::io::copy(&mut f, &mut std::fs::File::create(&out)?)?;
            *slot = Some(out);
        }
    }
    match (cdg, mp3) {
        (Some(c), Some(m)) => Ok((c, m)),
        _ => bail!("{} does not contain a .cdg and an .mp3", path.display()),
    }
}

async fn connect_with_retry(
    socket: &Path,
    child: &mut tokio::process::Child,
) -> Result<(Mpv, mpsc::UnboundedReceiver<Value>)> {
    let mut last = anyhow!("timeout");
    for _ in 0..50 {
        if let Some(status) = child.try_wait()? {
            bail!("mpv exited during startup: {status}");
        }
        match Mpv::connect(socket).await {
            Ok(c) => return Ok(c),
            Err(e) => last = e,
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(last.context("mpv socket did not appear within 5 s"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str) -> Song {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(id), b"x").unwrap();
        crate::library::Library::scan(dir.path()).unwrap().get(id).unwrap().clone()
    }

    fn loaded(a: Action) -> String {
        match a {
            Action::Load(i) => i.song_id,
            other => panic!("expected Load, got {other:?}"),
        }
    }

    #[test]
    fn rolling_number_lands_on_the_drum_roll_hit() {
        let total: u64 = ROLL_MS.iter().sum();
        assert_eq!(total, (crate::score::ROLL_SECS * 1000.0) as u64);
    }

    #[test]
    fn plays_queue_in_order() {
        let mut c = Core::default();
        assert_eq!(loaded(c.enqueue(song("a.mp4"), "Ann".into(), String::new())), "a.mp4");
        assert_eq!(c.enqueue(song("b.mp4"), "Bob".into(), String::new()), Action::Nothing);
        c.on_start_file(1);
        assert_eq!(loaded(c.on_end_file(Some(1), "eof")), "b.mp4");
        c.on_start_file(2);
        assert_eq!(c.on_end_file(Some(2), "eof"), Action::Stop);
        assert!(c.is_idle());
    }

    #[test]
    fn stale_end_file_does_not_skip_twice() {
        let mut c = Core::default();
        c.enqueue(song("a.mp4"), String::new(), String::new());
        c.enqueue(song("b.mp4"), String::new(), String::new());
        c.enqueue(song("c.mp4"), String::new(), String::new());
        c.on_start_file(1);
        // User skips; mpv's "a ended" arrives after the skip was issued.
        assert_eq!(loaded(c.skip()), "b.mp4");
        assert_eq!(c.on_end_file(Some(1), "eof"), Action::Nothing);
        assert_eq!(c.on_end_file(Some(1), "stop"), Action::Nothing);
        c.on_start_file(2);
        assert_eq!(c.snapshot_current(), Some("b.mp4".into()));
    }

    #[test]
    fn rapid_skips_only_track_the_last_load() {
        let mut c = Core::default();
        for s in ["a.mp4", "b.mp4", "c.mp4"] {
            c.enqueue(song(s), String::new(), String::new());
        }
        c.skip(); // -> b (pending 2 loads: a, b)
        c.on_start_file(1); // a starts: not current
        assert_eq!(c.on_end_file(Some(1), "error"), Action::Nothing);
        c.on_start_file(2); // b starts: current
        assert_eq!(loaded(c.on_end_file(Some(2), "eof")), "c.mp4");
    }

    #[test]
    fn remove_and_skip_when_idle() {
        let mut c = Core::default();
        assert_eq!(c.skip(), Action::Nothing);
        c.enqueue(song("a.mp4"), String::new(), String::new());
        c.enqueue(song("b.mp4"), String::new(), String::new());
        assert!(c.remove(2));
        assert!(!c.remove(2));
        c.on_start_file(1);
        assert_eq!(c.skip(), Action::Stop);
    }

    impl Core {
        fn snapshot_current(&self) -> Option<String> {
            self.current.as_ref().map(|i| i.song_id.clone())
        }
    }
}
