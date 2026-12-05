//! Smoke test (acceptance check): start lola with a real mpv (no picture, no sound),
//! queue songs over HTTP and confirm through mpv's own IPC socket that playback advances.
//!
//! Needs `mpv` on PATH. Test songs are generated here: a silent MP3 and a CD+G file.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// A running lola and the file its log goes to. If the test fails, the log is printed (so CI
/// shows why, not just that it timed out).
struct Lola(Child, std::path::PathBuf);

/// lola's stdout (its log) into `<dir>/lola.log`.
fn log_to(dir: &tempfile::TempDir) -> Stdio {
    Stdio::from(std::fs::File::create(dir.path().join("lola.log")).expect("create lola.log"))
}

impl Drop for Lola {
    /// SIGTERM, so lola shuts down cleanly and stops its mpv; SIGKILL after 5 s.
    fn drop(&mut self) {
        if std::thread::panicking() {
            let log = std::fs::read_to_string(&self.1).unwrap_or_default();
            eprintln!("---- lola's log ----\n{log}---- end of lola's log ----");
        }
        let pid = self.0.id().to_string();
        let _ = Command::new("kill").args(["-TERM", &pid]).status();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            if let Ok(Some(_)) = self.0.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn queue_plays_and_skips() {
    let dir = tempfile::tempdir().unwrap();
    let songs = dir.path().join("songs");
    std::fs::create_dir(&songs).unwrap();
    write_song(&songs, "Test - Plain", 20);
    write_zip(&songs, "Test - Zipped", 20);
    std::fs::write(songs.join("Ignored.mp4.part"), b"x").unwrap();

    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let sock = dir.path().join("mpv.sock");
    let _lola = Lola(
        Command::new(env!("CARGO_BIN_EXE_lola"))
            .args(["--songs", songs.to_str().unwrap(), "--bind", "127.0.0.1"])
            .args(["--port", &port.to_string(), "--public-url", "http://lola.test/"])
            .args(["--mpv-socket", sock.to_str().unwrap()])
            .arg("--mpv-output=--vo=null --ao=null")
            .args(["--state-dir", dir.path().join("state").to_str().unwrap()])
            .stdout(log_to(&dir))
            .spawn()
            .expect("start lola"),
        dir.path().join("lola.log"),
    );

    let state = wait_for("lola web UI and mpv", || {
        let s = http(port, "GET", "/api/state", None).ok()?;
        s["player"]["mpv_running"].as_bool()?.then_some(s)
    });
    assert_eq!(state["songs"], 2, "the .part file must not count as a song");
    assert_eq!(state["url"], "http://lola.test/");

    let found = http(port, "GET", "/api/songs?q=plain", None).unwrap();
    assert_eq!(found["songs"][0]["id"], "Test - Plain.cdg");
    assert_eq!(found["songs"][0]["kind"], "cdg");

    for id in ["Test - Plain.cdg", "Test - Zipped.zip"] {
        http(port, "POST", "/api/queue", Some(json!({"song_id": id, "singer": "Smoke"}))).unwrap();
    }
    let missing = http(port, "POST", "/api/queue", Some(json!({"song_id": "../etc/passwd"})));
    assert!(missing.is_err(), "unknown song ids must be rejected");

    // Playback advances, as reported by mpv itself.
    let mut mpv = MpvSocket::connect(&sock);
    let path = wait_for("mpv to load the first song", || mpv.get("path").as_str().map(String::from));
    assert!(path.ends_with("Test - Plain.cdg"), "mpv plays {path}");
    wait_for("time-pos > 1 s in the first song", || {
        (mpv.get("time-pos").as_f64()? > 1.0).then_some(())
    });
    let s = http(port, "GET", "/api/state", None).unwrap();
    assert_eq!(s["player"]["now_playing"]["title"], "Test - Plain");
    assert_eq!(s["player"]["now_playing"]["singer"], "Smoke");
    assert_eq!(s["player"]["queue"][0]["title"], "Test - Zipped");

    // Skip to the zipped song; it must play from its extracted .cdg with the .mp3.
    http(port, "POST", "/api/skip", None).unwrap();
    wait_for("zipped song playing past 1 s", || {
        let p = mpv.get("path");
        let t = mpv.get("time-pos").as_f64()?;
        (p.as_str()?.ends_with("song.cdg") && t > 1.0).then_some(())
    });
    assert_eq!(mpv.get("audio-files"), json!([std::env::temp_dir().join("lola-zip/song.mp3")]));

    // Software volume: starts at 100 %, set over HTTP, clamped to 0–100.
    assert_eq!(mpv.get("volume").as_f64(), Some(100.0));
    http(port, "POST", "/api/volume", Some(json!({"volume": 35}))).unwrap();
    wait_for("volume 35", || (mpv.get("volume").as_f64()? == 35.0).then_some(()));
    http(port, "POST", "/api/volume", Some(json!({"volume": 250}))).unwrap();
    wait_for("volume clamped to 100", || (mpv.get("volume").as_f64()? == 100.0).then_some(()));
    wait_for("state shows volume", || {
        let s = http(port, "GET", "/api/state", None).ok()?;
        (s["player"]["volume"].as_f64()? == 100.0).then_some(())
    });

    // Pause, then skip past the end of the queue: back to idle.
    http(port, "POST", "/api/pause", None).unwrap();
    wait_for("paused", || mpv.get("pause").as_bool()?.then_some(()));
    http(port, "POST", "/api/skip", None).unwrap();
    wait_for("idle", || {
        let s = http(port, "GET", "/api/state", None).ok()?;
        s["player"]["now_playing"].is_null().then_some(())
    });
    assert_eq!(mpv.get("idle-active"), json!(true));
}

/// YouTube path with stand-ins for yt-dlp and Deno (no network): health check at start,
/// search, download into the songs directory, rescan and automatic queueing.
#[test]
fn youtube_download_is_queued() {
    let dir = tempfile::tempdir().unwrap();
    let songs = dir.path().join("songs");
    std::fs::create_dir(&songs).unwrap();
    // Plays while the download runs, so the downloaded song waits in the queue.
    write_song(&songs, "Blocker", 30);
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let ytdlp = bin.join("yt-dlp");
    std::fs::write(&ytdlp, FAKE_YTDLP).unwrap();
    let deno = bin.join("deno");
    std::fs::write(&deno, "#!/bin/sh\necho 'deno 9.9.9'\n").unwrap();
    for f in [&ytdlp, &deno] {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let sock = dir.path().join("mpv.sock");
    let _lola = Lola(
        Command::new(env!("CARGO_BIN_EXE_lola"))
            .args(["--songs", songs.to_str().unwrap(), "--bind", "127.0.0.1"])
            .args(["--port", &port.to_string(), "--mpv-socket", sock.to_str().unwrap()])
            .args(["--ytdlp", ytdlp.to_str().unwrap(), "--deno", deno.to_str().unwrap()])
            .arg("--mpv-output=--vo=null --ao=null")
            .args(["--state-dir", dir.path().join("state").to_str().unwrap()])
            .stdout(log_to(&dir))
            .spawn()
            .expect("start lola"),
        dir.path().join("lola.log"),
    );

    let state = wait_for("health check OK", || {
        let s = http(port, "GET", "/api/state", None).ok()?;
        (s["youtube"]["health"]["state"] == "ok").then_some(s)
    });
    assert_eq!(state["youtube"]["ytdlp_version"], "2099.01.01");
    assert_eq!(state["youtube"]["deno_version"], "deno 9.9.9");
    assert_eq!(state["songs"], 1);
    http(port, "POST", "/api/queue", Some(json!({"song_id": "Blocker.cdg"}))).unwrap();

    let found = http(port, "GET", "/api/youtube/search?q=fake", None).unwrap();
    assert_eq!(found["results"][0]["video_id"], "abcdefghijk");
    assert_eq!(found["results"][0]["song_id"], Value::Null);

    let body = json!({"video_id": "abcdefghijk", "title": "Fake Song", "singer": "Tube"});
    http(port, "POST", "/api/youtube/download", Some(body.clone())).unwrap();
    let bad = json!({"video_id": "../../etc", "title": "x"});
    assert!(http(port, "POST", "/api/youtube/download", Some(bad)).is_err(), "bad ids must be rejected");

    let s = wait_for("download done and queued", || {
        let s = http(port, "GET", "/api/state", None).ok()?;
        let done = s["youtube"]["jobs"][0]["state"] == "done";
        let queued = s["player"]["queue"].as_array()?.iter().any(|i| i["singer"] == "Tube");
        (done && queued).then_some(s)
    });
    assert_eq!(s["songs"], 2);
    assert_eq!(s["player"]["now_playing"]["title"], "Blocker");
    assert!(songs.join("Fake Song---abcdefghijk.mp4").exists());
    assert!(!songs.join(".lola-tmp").read_dir().unwrap().any(|_| true), "temp dir must be empty");

    // Now in the library: search marks it, and "download" again just queues it.
    let found = http(port, "GET", "/api/youtube/search?q=fake", None).unwrap();
    assert_eq!(found["results"][0]["song_id"], "Fake Song---abcdefghijk.mp4");
    let again = http(port, "POST", "/api/youtube/download", Some(body)).unwrap();
    assert_eq!(again["downloaded"], false);
}

/// Behaves like the parts of yt-dlp that lola uses.
const FAKE_YTDLP: &str = r#"#!/bin/sh
case "$*" in
  *--version*) echo 2099.01.01; exit 0 ;;
  *" -U"*|"-U") echo "yt-dlp is up to date"; exit 0 ;;
  *ytsearch*) echo '{"entries":[{"id":"abcdefghijk","title":"Fake Song (Karaoke)","channel":"Fake","duration":61}]}'; exit 0 ;;
esac
out=""; url=""; print=""
while [ $# -gt 0 ]; do
  case "$1" in
    -o) out="$2"; shift ;;
    --print) print="$2"; shift ;;
    https://*) url="$1" ;;
  esac
  shift
done
id="${url##*v=}"
title="Fake Song"
[ "$id" = "jNQXAC9IVRw" ] && title="Me at the zoo"
file=$(printf '%s' "$out" | sed "s|%(title)s|$title|; s|%(id)s|$id|; s|%(ext)s|mp4|")
mkdir -p "$(dirname "$file")"
echo "PROGRESS  50.0%"
printf 'not really a video' > "$file"
echo "PROGRESS 100.0%"
[ "$print" = "after_move:filepath" ] && echo "$file"
exit 0
"#;

/// Lockout: guests may only skip/pause/remove their own songs; volume and setup need the
/// admin PIN. Runs with localhost *not* counting as admin, so the test is a "guest".
#[test]
fn guests_cannot_sabotage() {
    let dir = tempfile::tempdir().unwrap();
    let songs = dir.path().join("songs");
    std::fs::create_dir(&songs).unwrap();
    write_song(&songs, "Alice Song", 30);
    write_song(&songs, "Bob Song", 30);
    let state = dir.path().join("state");

    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let sock = dir.path().join("mpv.sock");
    let _lola = Lola(
        Command::new(env!("CARGO_BIN_EXE_lola"))
            .args(["--songs", songs.to_str().unwrap(), "--bind", "127.0.0.1"])
            .args(["--port", &port.to_string(), "--mpv-socket", sock.to_str().unwrap()])
            .args(["--state-dir", state.to_str().unwrap(), "--localhost-admin", "false"])
            .arg("--mpv-output=--vo=null --ao=null")
            .stdout(log_to(&dir))
            .spawn()
            .expect("start lola"),
        dir.path().join("lola.log"),
    );
    wait_for("lola up", || http(port, "GET", "/api/state", None).ok());

    // Two phones: each gets its own anonymous cookie on the first request.
    let alice = Phone::new(port);
    let bob = Phone::new(port);
    assert_ne!(alice.cookie, bob.cookie);
    let st = alice.req("GET", "/api/state", None);
    assert_eq!(st.0, 200);
    assert_eq!(st.1["me"]["admin"], false);
    assert!(st.1["wifi"].get("known").is_none(), "guests get no Wi-Fi details");

    assert_eq!(alice.req("POST", "/api/queue", Some(json!({"song_id": "Alice Song.cdg", "singer": "Alice"}))).0, 204);
    assert_eq!(bob.req("POST", "/api/queue", Some(json!({"song_id": "Bob Song.cdg", "singer": "Bob"}))).0, 204);
    wait_for("Alice playing", || {
        let s = alice.req("GET", "/api/state", None).1;
        (s["player"]["now_playing"]["singer"] == "Alice").then_some(())
    });
    let a = alice.req("GET", "/api/state", None).1;
    let b = bob.req("GET", "/api/state", None).1;
    assert_eq!(a["player"]["now_playing"]["mine"], true);
    assert_eq!(b["player"]["now_playing"]["mine"], false);
    assert_eq!(b["player"]["queue"][0]["mine"], true);
    assert_eq!(a["player"]["queue"][0]["mine"], false);
    assert!(!a.to_string().contains(&alice.cookie[12..]), "client ids must never be sent back");

    // Bob, the saboteur: everything on Alice's song and the admin controls is refused.
    assert_eq!(bob.req("POST", "/api/skip", None).0, 403);
    assert_eq!(bob.req("POST", "/api/pause", None).0, 403);
    assert_eq!(bob.req("POST", "/api/volume", Some(json!({"volume": 0}))).0, 403);
    assert_eq!(bob.req("POST", "/api/rescan", None).0, 403);
    assert_eq!(bob.req("POST", "/api/wifi/hotspot", Some(json!({"on": true}))).0, 403);
    assert_eq!(bob.req("POST", "/api/youtube/update", None).0, 403);
    let bob_item = b["player"]["queue"][0]["id"].as_u64().unwrap();
    assert_eq!(alice.req("DELETE", &format!("/api/queue/{bob_item}"), None).0, 403);
    // Alice may pause her own song.
    assert_eq!(alice.req("POST", "/api/pause", None).0, 204);

    // Admin: wrong PIN refused, right PIN unlocks Bob's phone for everything.
    assert_eq!(bob.req("POST", "/api/admin/login", Some(json!({"pin": "99999999"}))).0, 403);
    let pin = std::fs::read_to_string(state.join("admin-pin")).unwrap();
    let (code, _, set) = bob.raw("POST", "/api/admin/login", Some(json!({"pin": pin})));
    assert_eq!(code, 204);
    let admin_cookie = set.iter().find(|c| c.starts_with("lola_admin=")).expect("admin cookie").clone();
    let boss = Phone { port, cookie: format!("{}; {}", bob.cookie, admin_cookie.split(';').next().unwrap()) };
    assert_eq!(boss.req("GET", "/api/state", None).1["me"]["admin"], true);
    assert_eq!(boss.req("POST", "/api/volume", Some(json!({"volume": 40}))).0, 204);
    assert_eq!(boss.req("POST", "/api/skip", None).0, 204);
    assert_eq!(boss.req("POST", "/api/admin/logout", None).0, 204);
    assert_eq!(boss.req("POST", "/api/volume", Some(json!({"volume": 40}))).0, 403);
}

/// A song sung to the end gets a score; the next song waits until the score display is over.
#[test]
fn finished_song_gets_a_score() {
    let dir = tempfile::tempdir().unwrap();
    let songs = dir.path().join("songs");
    std::fs::create_dir(&songs).unwrap();
    write_song(&songs, "Short One", 3);
    write_song(&songs, "Next One", 30);
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let sock = dir.path().join("mpv.sock");
    let _lola = Lola(
        Command::new(env!("CARGO_BIN_EXE_lola"))
            .args(["--songs", songs.to_str().unwrap(), "--bind", "127.0.0.1"])
            .args(["--port", &port.to_string(), "--mpv-socket", sock.to_str().unwrap()])
            .args(["--state-dir", dir.path().join("state").to_str().unwrap()])
            .arg("--mpv-output=--vo=null --ao=null")
            .stdout(log_to(&dir))
            .spawn()
            .expect("start lola"),
        dir.path().join("lola.log"),
    );
    wait_for("lola up", || http(port, "GET", "/api/state", None).ok());
    for id in ["Short One.cdg", "Next One.cdg"] {
        http(port, "POST", "/api/queue", Some(json!({"song_id": id, "singer": "Ann"}))).unwrap();
    }
    let scored = wait_for("a score", || {
        let s = http(port, "GET", "/api/state", None).ok()?;
        let sc = s["player"]["score"].clone();
        (!sc.is_null()).then_some(sc)
    });
    let shown_at = Instant::now();
    assert_eq!(scored["title"], "Short One");
    assert_eq!(scored["singer"], "Ann");
    let n = scored["score"].as_u64().unwrap();
    assert!((40..=100).contains(&n), "score {n}");
    assert!(!scored["comment"].as_str().unwrap().is_empty());

    // The next song only starts after the score display (~2.6 s rolling + 4 s).
    let mut mpv = MpvSocket::connect(&sock);
    wait_for("next song playing", || {
        let p = mpv.get("path");
        p.as_str()?.ends_with("Next One.cdg").then_some(())
    });
    let waited = shown_at.elapsed();
    assert!(waited >= Duration::from_secs(5), "next song started after {waited:?}");
    // Scores are not kept once the display is over.
    let s = http(port, "GET", "/api/state", None).unwrap();
    assert!(s["player"]["score"].is_null(), "score gone after the display");
}

/// A phone: a cookie jar of one.
struct Phone {
    port: u16,
    cookie: String,
}

impl Phone {
    fn new(port: u16) -> Phone {
        let (_, _, set) = Phone { port, cookie: String::new() }.raw("GET", "/api/state", None);
        let c = set.iter().find(|c| c.starts_with("lola_client=")).expect("client cookie");
        Phone { port, cookie: c.split(';').next().unwrap().to_string() }
    }

    fn req(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let (code, json, _) = self.raw(method, path, body);
        (code, json)
    }

    fn raw(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value, Vec<String>) {
        let mut s = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        write!(
            s,
            "{method} {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\nCookie: {}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            self.cookie,
            body.len()
        )
        .unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        let code = resp.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
        let (head, content) = resp.split_once("\r\n\r\n").unwrap_or((&resp, ""));
        let cookies = head
            .lines()
            .filter_map(|l| l.split_once(':'))
            .filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))
            .map(|(_, v)| v.trim().to_string())
            .collect();
        (code, serde_json::from_str(content).unwrap_or(Value::Null), cookies)
    }
}

fn wait_for<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Tiny HTTP/1.1 client (no extra dependencies). Errors on non-2xx.
fn http(port: u16, method: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).map_err(|e| e.to_string())?;
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    write!(
        s,
        "{method} {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .map_err(|e| e.to_string())?;
    let mut resp = String::new();
    s.read_to_string(&mut resp).map_err(|e| e.to_string())?;
    let status: u16 = resp.split(' ').nth(1).and_then(|c| c.parse().ok()).ok_or("bad response")?;
    let content = resp.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    if !(200..300).contains(&status) {
        return Err(format!("HTTP {status}: {content}"));
    }
    Ok(serde_json::from_str(content).unwrap_or(Value::Null))
}

struct MpvSocket {
    w: UnixStream,
    r: BufReader<UnixStream>,
    id: u64,
}

impl MpvSocket {
    fn connect(path: &Path) -> MpvSocket {
        let w = UnixStream::connect(path).expect("connect to mpv socket");
        w.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let r = BufReader::new(w.try_clone().unwrap());
        MpvSocket { w, r, id: 1000 }
    }

    /// Property value, or null if unavailable (e.g. time-pos while idle).
    fn get(&mut self, prop: &str) -> Value {
        self.id += 1;
        let req = json!({"command": ["get_property", prop], "request_id": self.id});
        writeln!(self.w, "{req}").unwrap();
        loop {
            let mut line = String::new();
            let n = self.r.read_line(&mut line).expect("read from mpv");
            assert!(n > 0, "mpv closed its socket");
            let msg: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
            if msg["request_id"] == self.id {
                return msg.get("data").cloned().unwrap_or(Value::Null);
            }
        }
    }
}

// ---- generated test media -------------------------------------------------------

/// Silence as a real MP3 (encoded by ffmpeg/LAME, 8 kbit/s mono). Hand-made all-zero frames were
/// accepted by some ffmpeg versions and not by others (CI), which broke playing to the end.
fn silent_mp3(secs: u32) -> Vec<u8> {
    match secs {
        3 => include_bytes!("fixtures/silence-3s.mp3").to_vec(),
        20 => include_bytes!("fixtures/silence-20s.mp3").to_vec(),
        30 => include_bytes!("fixtures/silence-30s.mp3").to_vec(),
        _ => panic!("no {secs} s silence fixture; add one to tests/fixtures"),
    }
}

/// CD+G: 300 packets/s of 24 bytes; a colour table, a screen clear, some tiles, and no-op padding.
fn cdg(secs: u32) -> Vec<u8> {
    let packet = |instr: u8, data: &[u8]| {
        let mut p = vec![0u8; 24];
        p[0] = 0x09;
        p[1] = instr;
        p[4..4 + data.len()].copy_from_slice(data);
        p
    };
    let mut out = Vec::new();
    for i in 0..secs * 300 {
        let p = match i {
            0 => packet(30, &[0x00, 0x04, 0x3C, 0x0F, 0x03, 0x30, 0x3F, 0x3F, 0, 0, 0, 0, 0, 0, 0, 0]),
            1..=16 => packet(1, &[0, (i - 1) as u8]),
            i if i % 300 == 50 => {
                let col = ((i / 300) % 50) as u8;
                packet(6, &[0, 1 + (col % 3), 8, col, 0x3F, 0x3F, 0x3F, 0x3F, 0x3F, 0x3F, 0x3F, 0x3F, 0x3F, 0x3F, 0x3F, 0x3F])
            }
            // Padding carries the CD+G command byte with an empty instruction (ignored by the
            // decoder), like real files. ffmpeg recognises CD+G by counting such packets; with
            // all-zero padding a 3 s file had too few and CI's ffmpeg rejected it.
            _ => packet(0, &[]),
        };
        out.extend(p);
    }
    out
}

fn write_song(dir: &Path, name: &str, secs: u32) {
    std::fs::write(dir.join(format!("{name}.cdg")), cdg(secs)).unwrap();
    std::fs::write(dir.join(format!("{name}.mp3")), silent_mp3(secs)).unwrap();
}

fn write_zip(dir: &Path, name: &str, secs: u32) {
    let f = std::fs::File::create(dir.join(format!("{name}.zip"))).unwrap();
    let mut z = zip::ZipWriter::new(f);
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    z.start_file(format!("{name}.cdg"), opts).unwrap();
    z.write_all(&cdg(secs)).unwrap();
    z.start_file(format!("{name}.mp3"), opts).unwrap();
    z.write_all(&silent_mp3(secs)).unwrap();
    z.finish().unwrap();
}
