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

use crate::library::Library;
use crate::player::{Cmd, Player};
use crate::wifi::Wifi;
use crate::youtube::YouTube;

#[derive(Clone)]
pub struct AppState {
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
        .with_state(state)
}

async fn index() -> Html<&'static str> {
    Html(include_str!("../static/index.html"))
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

async fn get_state(State(st): State<AppState>) -> Json<serde_json::Value> {
    let snap = st.player.snapshot();
    let songs = st.library.read().unwrap().len();
    Json(json!({ "player": snap, "songs": songs, "url": (st.url)(), "youtube": st.youtube.status(),
                 "wifi": st.wifi.status() }))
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

async fn enqueue(State(st): State<AppState>, Json(b): Json<EnqueueBody>) -> Response {
    let song = st.library.read().unwrap().get(&b.song_id).cloned();
    match song {
        Some(song) => {
            let singer: String = b.singer.trim().chars().take(40).collect();
            st.player.send(Cmd::Enqueue { song, singer });
            StatusCode::NO_CONTENT.into_response()
        }
        None => (StatusCode::NOT_FOUND, "no such song").into_response(),
    }
}

async fn remove(State(st): State<AppState>, Path(id): Path<u64>) -> StatusCode {
    st.player.send(Cmd::Remove(id));
    StatusCode::NO_CONTENT
}

async fn skip(State(st): State<AppState>) -> StatusCode {
    st.player.send(Cmd::Skip);
    StatusCode::NO_CONTENT
}

async fn pause(State(st): State<AppState>) -> StatusCode {
    st.player.send(Cmd::TogglePause);
    StatusCode::NO_CONTENT
}

#[derive(Deserialize)]
struct VolumeBody {
    volume: f64,
}

async fn volume(State(st): State<AppState>, Json(b): Json<VolumeBody>) -> StatusCode {
    if !b.volume.is_finite() {
        return StatusCode::BAD_REQUEST;
    }
    st.player.send(Cmd::SetVolume(b.volume));
    StatusCode::NO_CONTENT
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

async fn yt_download(State(st): State<AppState>, Json(b): Json<YtDownloadBody>) -> Response {
    let singer: String = b.singer.trim().chars().take(40).collect();
    // Already downloaded earlier: just queue it.
    let existing = st.library.read().unwrap().by_youtube_id(&b.video_id).cloned();
    if let Some(song) = existing {
        if b.enqueue {
            st.player.send(Cmd::Enqueue { song, singer });
        }
        return Json(json!({ "queued": true, "downloaded": false })).into_response();
    }
    match st.youtube.download(b.video_id, b.title, singer, b.enqueue) {
        Ok(job) => Json(json!({ "job": job, "downloaded": true })).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

async fn yt_update(State(st): State<AppState>) -> StatusCode {
    st.youtube.update();
    StatusCode::NO_CONTENT
}

async fn yt_check(State(st): State<AppState>) -> StatusCode {
    st.youtube.check();
    StatusCode::NO_CONTENT
}

fn wifi_result(r: anyhow::Result<()>) -> Response {
    match r {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    }
}

async fn wifi_scan(State(st): State<AppState>) -> Response {
    wifi_result(st.wifi.scan().await)
}

#[derive(Deserialize)]
struct WifiConnectBody {
    ssid: String,
    #[serde(default)]
    password: Option<String>,
}

async fn wifi_connect(State(st): State<AppState>, Json(b): Json<WifiConnectBody>) -> Response {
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

async fn wifi_forget(State(st): State<AppState>, Json(b): Json<WifiForgetBody>) -> Response {
    wifi_result(st.wifi.forget(b.uuid).await)
}

#[derive(Deserialize)]
struct WifiHotspotBody {
    on: bool,
}

async fn wifi_hotspot(State(st): State<AppState>, Json(b): Json<WifiHotspotBody>) -> Response {
    let wifi = st.wifi.clone();
    tokio::spawn(async move {
        if let Err(e) = wifi.hotspot(b.on).await {
            tracing::warn!("Wi-Fi hotspot: {e:#}");
        }
    });
    StatusCode::ACCEPTED.into_response()
}

async fn rescan(State(st): State<AppState>) -> Response {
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
