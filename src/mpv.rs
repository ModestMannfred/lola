//! Minimal client for mpv's JSON IPC protocol over a Unix socket.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::{Mutex, mpsc, oneshot};

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>>;

pub struct Mpv {
    writer: Mutex<tokio::net::unix::OwnedWriteHalf>,
    pending: Pending,
    next_id: AtomicU64,
}

impl Mpv {
    /// Connects to mpv's IPC socket. Returns the client and a channel of mpv events
    /// (objects with an `"event"` field). The channel closes when mpv goes away.
    pub async fn connect(socket: &Path) -> Result<(Mpv, mpsc::UnboundedReceiver<Value>)> {
        let stream = UnixStream::connect(socket)
            .await
            .with_context(|| format!("connecting to mpv socket {}", socket.display()))?;
        let (read, write) = stream.into_split();
        let pending: Pending = Arc::default();
        let (events_tx, events_rx) = mpsc::unbounded_channel();

        let pending_r = pending.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(read).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
                if let Some(id) = msg.get("request_id").and_then(Value::as_u64) {
                    if let Some(tx) = pending_r.lock().await.remove(&id) {
                        let result = match msg.get("error").and_then(Value::as_str) {
                            Some("success") => Ok(msg.get("data").cloned().unwrap_or(Value::Null)),
                            Some(e) => Err(anyhow!("mpv: {e}")),
                            None => Err(anyhow!("mpv: malformed reply")),
                        };
                        let _ = tx.send(result);
                    }
                } else if msg.get("event").is_some() && events_tx.send(msg).is_err() {
                    break;
                }
            }
            // Fail everything still waiting.
            for (_, tx) in pending_r.lock().await.drain() {
                let _ = tx.send(Err(anyhow!("mpv connection closed")));
            }
        });

        let mpv = Mpv { writer: Mutex::new(write), pending, next_id: AtomicU64::new(1) };
        Ok((mpv, events_rx))
    }

    /// Runs one mpv command, e.g. `["loadfile", "x.mp4"]`, and returns its `data`.
    pub async fn command(&self, args: Vec<Value>) -> Result<Value> {
        self.send(Value::Array(args)).await
    }

    /// Runs a command with named arguments, e.g. `{"name": "osd-overlay", "id": 1, ...}`.
    pub async fn named(&self, cmd: Value) -> Result<Value> {
        self.send(cmd).await
    }

    async fn send(&self, args: Value) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);
        let mut line = serde_json::to_vec(&json!({ "command": args, "request_id": id }))?;
        line.push(b'\n');
        if let Err(e) = self.writer.lock().await.write_all(&line).await {
            self.pending.lock().await.remove(&id);
            bail!("writing to mpv: {e}");
        }
        match tokio::time::timeout(Duration::from_secs(5), rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => bail!("mpv connection closed"),
            Err(_) => {
                self.pending.lock().await.remove(&id);
                bail!("mpv did not answer within 5 s")
            }
        }
    }

    pub async fn set(&self, property: &str, value: Value) -> Result<()> {
        self.command(vec![json!("set_property"), json!(property), value]).await.map(drop)
    }

    pub async fn get(&self, property: &str) -> Result<Value> {
        self.command(vec![json!("get_property"), json!(property)]).await
    }
}
