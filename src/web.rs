//! HTTP: the web page and a small JSON API.

use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;

use crate::auth::{Auth, LoginError, Who, forbidden};
use crate::library::Library;
use crate::player::{Cmd, Player};
use crate::wifi::Wifi;
use crate::youtube::YouTube;

#[derive(Clone)]
pub struct AppState {
    pub auth: Arc<Auth>,
    pub library: Arc<RwLock<Library>>,
    pub songs_dir: PathBuf,
    pub player: Player,
    pub youtube: YouTube,
    pub wifi: Wifi,
    pub url: Arc<dyn Fn() -> String + Send + Sync>,
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/qr.svg", get(qr))
        .route("/api/state", get(get_state))
        .route("/api/songs", get(search))
        .route("/api/queue", post(enqueue))
        .route("/api/queue/{id}", delete(remove))
        .route("/api/skip", post(skip))
        .route("/api/pause", post(pause))
        .route("/api/volume", post(volume))
        .route("/api/rescan", post(rescan))
        .route("/api/youtube/search", get(yt_search))
        .route("/api/youtube/download", post(yt_download))
        .route("/api/youtube/update", post(yt_update))
        .route("/api/youtube/check", post(yt_check))
        .route("/api/wifi/scan", post(wifi_scan))
        .route("/api/wifi/connect", post(wifi_connect))
        .route("/api/wifi/forget", post(wifi_forget))
        .route("/api/wifi/hotspot", post(wifi_hotspot))
        .route("/api/admin/login", post(admin_login))
        .route("/api/admin/logout", post(admin_logout))
        .route("/api/admin/pin", post(admin_pin))
        .route("/api/score/demo", post(score_demo))
        .layer(axum::middleware::from_fn(crate::auth::client_cookie))
        .with_state(state)
}

/// The page, never cached: after an update, phones must not keep running an old version.
async fn index() -> impl IntoResponse {
    ([(header::CACHE_CONTROL, "no-cache, no-store, must-revalidate")], Html(include_str!("../static/index.html")))
}

async fn qr(State(st): State<AppState>) -> Response {
    match qrcode::QrCode::new((st.url)().as_bytes()) {
        Ok(code) => {
            let svg = code.render::<qrcode::render::svg::Color>().min_dimensions(200, 200).build();
            ([(header::CONTENT_TYPE, "image/svg+xml")], svg).into_response()
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// True if `owner` is this phone.
fn mine(owner: &str, who: &Who) -> bool {
    !owner.is_empty() && owner == who.client
}

async fn get_state(State(st): State<AppState>, who: Who) -> Json<serde_json::Value> {
    let snap = st.player.snapshot();
    let songs = st.library.read().unwrap().len();
    // Mark this phone's own songs ("mine"); owner ids themselves never leave the server.
    let mut player = serde_json::to_value(&snap).unwrap_or_default();
    if let (Some(np), Some(item)) = (player["now_playing"].as_object_mut(), &snap.now_playing) {
        np.insert("mine".into(), json!(mine(&item.owner, &who)));
    }
    if let Some(q) = player["queue"].as_array_mut() {
        for (v, item) in q.iter_mut().zip(&snap.queue) {
            v["mine"] = json!(mine(&item.owner, &who));
        }
    }
    // Wi-Fi details (saved networks, hotspot password) only for the admin.
    let w = st.wifi.status();
    let wifi = if who.admin { json!(w) } else { json!({ "mode": w.mode }) };
    Json(json!({ "player": player, "songs": songs, "url": (st.url)(), "youtube": st.youtube.status(),
                 "wifi": wifi, "me": { "admin": who.admin } }))
}

#[derive(Deserialize)]
struct SearchParams {
    #[serde(default)]
    q: String,
    limit: Option<usize>,
}

async fn search(State(st): State<AppState>, Query(p): Query<SearchParams>) -> Json<serde_json::Value> {
    let lib = st.library.read().unwrap();
    let limit = p.limit.unwrap_or(100).min(500);
    let hits = lib.search(&p.q, limit + 1);
    let more = hits.len() > limit;
    Json(json!({ "songs": &hits[..hits.len().min(limit)], "more": more }))
}

#[derive(Deserialize)]
struct EnqueueBody {
    song_id: String,
    #[serde(default)]
    singer: String,
}

async fn enqueue(State(st): State<AppState>, who: Who, Json(b): Json<EnqueueBody>) -> Response {
    let song = st.library.read().unwrap().get(&b.song_id).cloned();
    match song {
        Some(song) => {
            let singer: String = b.singer.trim().chars().take(40).collect();
            st.player.send(Cmd::Enqueue { song, singer, owner: who.client });
            StatusCode::NO_CONTENT.into_response()
        }
        None => (StatusCode::NOT_FOUND, "no such song").into_response(),
    }
}

async fn remove(State(st): State<AppState>, who: Who, Path(id): Path<u64>) -> Response {
    let snap = st.player.snapshot();
    let Some(item) = snap.queue.iter().find(|i| i.id == id) else {
        return StatusCode::NO_CONTENT.into_response(); // already gone
    };
    if !who.admin && !mine(&item.owner, &who) {
        return forbidden("only the phone that added this song (or the admin) can remove it");
    }
    st.player.send(Cmd::Remove(id));
    StatusCode::NO_CONTENT.into_response()
}

/// Skip and pause: the phone that added the current song, or the admin.
#[allow(clippy::result_large_err)] // the Err is the HTTP response itself
fn may_control_current(st: &AppState, who: &Who) -> Result<(), Response> {
    if who.admin {
        return Ok(());
    }
    match st.player.snapshot().now_playing {
        Some(item) if mine(&item.owner, who) => Ok(()),
        Some(_) => Err(forbidden("only the singer's phone (or the admin) can do that")),
        None => Ok(()), // nothing playing: harmless
    }
}

async fn skip(State(st): State<AppState>, who: Who) -> Response {
    if let Err(r) = may_control_current(&st, &who) {
        return r;
    }
    st.player.send(Cmd::Skip);
    StatusCode::NO_CONTENT.into_response()
}

async fn pause(State(st): State<AppState>, who: Who) -> Response {
    if let Err(r) = may_control_current(&st, &who) {
        return r;
    }
    st.player.send(Cmd::TogglePause);
    StatusCode::NO_CONTENT.into_response()
}

#[derive(Deserialize)]
struct VolumeBody {
    volume: f64,
}

async fn volume(State(st): State<AppState>, who: Who, Json(b): Json<VolumeBody>) -> Response {
    if let Err(r) = who.require_admin() {
        return r;
    }
    if !b.volume.is_finite() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    st.player.send(Cmd::SetVolume(b.volume));
    StatusCode::NO_CONTENT.into_response()
}

#[derive(Deserialize)]
struct YtSearchParams {
    #[serde(default)]
    q: String,
}

async fn yt_search(State(st): State<AppState>, Query(p): Query<YtSearchParams>) -> Response {
    match st.youtube.search(&p.q).await {
        Ok(results) => {
            // Mark results that are already in the library, so the page can queue them directly.
            let lib = st.library.read().unwrap();
            let results: Vec<_> = results
                .into_iter()
                .map(|r| {
                    let local = lib.by_youtube_id(&r.video_id).map(|s| s.id.clone());
                    json!({ "video_id": r.video_id, "title": r.title, "channel": r.channel,
                            "duration": r.duration, "song_id": local })
                })
                .collect();
            Json(json!({ "results": results })).into_response()
        }
        Err(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct YtDownloadBody {
    video_id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    singer: String,
    #[serde(default = "yes")]
    enqueue: bool,
}

fn yes() -> bool {
    true
}

async fn yt_download(State(st): State<AppState>, who: Who, Json(b): Json<YtDownloadBody>) -> Response {
    let singer: String = b.singer.trim().chars().take(40).collect();
    // Already downloaded earlier: just queue it.
    let existing = st.library.read().unwrap().by_youtube_id(&b.video_id).cloned();
    if let Some(song) = existing {
        if b.enqueue {
            st.player.send(Cmd::Enqueue { song, singer, owner: who.client });
        }
        return Json(json!({ "queued": true, "downloaded": false })).into_response();
    }
    match st.youtube.download(b.video_id, b.title, singer, who.client, b.enqueue) {
        Ok(job) => Json(json!({ "job": job, "downloaded": true })).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

async fn yt_update(State(st): State<AppState>, who: Who) -> Response {
    if let Err(r) = who.require_admin() {
        return r;
    }
    st.youtube.update();
    StatusCode::NO_CONTENT.into_response()
}

async fn yt_check(State(st): State<AppState>, who: Who) -> Response {
    if let Err(r) = who.require_admin() {
        return r;
    }
    st.youtube.check();
    StatusCode::NO_CONTENT.into_response()
}

fn wifi_result(r: anyhow::Result<()>) -> Response {
    match r {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

async fn wifi_scan(State(st): State<AppState>, who: Who) -> Response {
    if let Err(r) = who.require_admin() {
        return r;
    }
    wifi_result(st.wifi.scan().await)
}

#[derive(Deserialize)]
struct WifiConnectBody {
    ssid: String,
    #[serde(default)]
    password: Option<String>,
}

async fn wifi_connect(State(st): State<AppState>, who: Who, Json(b): Json<WifiConnectBody>) -> Response {
    if let Err(r) = who.require_admin() {
        return r;
    }
    let password = b.password.filter(|p| !p.is_empty());
    // The phone loses its connection when lola leaves the hotspot, so answer first.
    let wifi = st.wifi.clone();
    tokio::spawn(async move {
        if let Err(e) = wifi.connect(b.ssid, password).await {
            tracing::warn!("Wi-Fi connect: {e:#}");
        }
    });
    StatusCode::ACCEPTED.into_response()
}

#[derive(Deserialize)]
struct WifiForgetBody {
    uuid: String,
}

async fn wifi_forget(State(st): State<AppState>, who: Who, Json(b): Json<WifiForgetBody>) -> Response {
    if let Err(r) = who.require_admin() {
        return r;
    }
    wifi_result(st.wifi.forget(b.uuid).await)
}

#[derive(Deserialize)]
struct WifiHotspotBody {
    on: bool,
}

async fn wifi_hotspot(State(st): State<AppState>, who: Who, Json(b): Json<WifiHotspotBody>) -> Response {
    if let Err(r) = who.require_admin() {
        return r;
    }
    let wifi = st.wifi.clone();
    tokio::spawn(async move {
        if let Err(e) = wifi.hotspot(b.on).await {
            tracing::warn!("Wi-Fi hotspot: {e:#}");
        }
    });
    StatusCode::ACCEPTED.into_response()
}

async fn rescan(State(st): State<AppState>, who: Who) -> Response {
    if let Err(r) = who.require_admin() {
        return r;
    }
    let dir = st.songs_dir.clone();
    match tokio::task::spawn_blocking(move || Library::scan(&dir)).await {
        Ok(Ok(lib)) => {
            let n = lib.len();
            *st.library.write().unwrap() = lib;
            st.player.send(Cmd::RefreshIdle);
            Json(json!({ "songs": n })).into_response()
        }
        Ok(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct PinBody {
    pin: String,
}

async fn admin_login(State(st): State<AppState>, Json(b): Json<PinBody>) -> Response {
    match st.auth.login(&b.pin) {
        Ok(token) => {
            ([(header::SET_COOKIE, crate::auth::admin_cookie(&token))], StatusCode::NO_CONTENT).into_response()
        }
        Err(LoginError::Wrong) => forbidden("wrong PIN"),
        Err(LoginError::TooMany) => {
            (StatusCode::TOO_MANY_REQUESTS, "too many wrong PINs, try again in a minute").into_response()
        }
        Err(LoginError::Internal) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn admin_logout(State(st): State<AppState>, who: Who) -> Response {
    if let Some(t) = &who.token {
        st.auth.logout(t);
    }
    ([(header::SET_COOKIE, crate::auth::clear_admin_cookie())], StatusCode::NO_CONTENT).into_response()
}

async fn admin_pin(State(st): State<AppState>, who: Who, Json(b): Json<PinBody>) -> Response {
    if let Err(r) = who.require_admin() {
        return r;
    }
    match st.auth.set_pin(b.pin.trim()) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

#[derive(Deserialize)]
struct ScoreDemoBody {
    #[serde(default)]
    singer: String,
    score: Option<u32>,
}

/// Admin: show the score display (drum roll, crowd, confetti) without a song.
async fn score_demo(State(st): State<AppState>, who: Who, Json(b): Json<ScoreDemoBody>) -> Response {
    if let Err(r) = who.require_admin() {
        return r;
    }
    if st.player.snapshot().now_playing.is_some() {
        return (StatusCode::CONFLICT, "a song is playing").into_response();
    }
    let singer: String = b.singer.trim().chars().take(40).collect();
    st.player.send(Cmd::ScoreDemo { singer, score: b.score });
    StatusCode::ACCEPTED.into_response()
}
