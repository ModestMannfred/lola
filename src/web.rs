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

#[derive(Clone)]
pub struct AppState {
    pub library: Arc<RwLock<Library>>,
    pub songs_dir: PathBuf,
    pub player: Player,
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
    Json(json!({ "player": snap, "songs": songs, "url": (st.url)() }))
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
