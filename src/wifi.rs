//! Wi-Fi: scan, connect, forget, and a setup hotspot, through NetworkManager's `nmcli`.
//!
//! All changes go through one worker task, one at a time. A watchdog raises the hotspot
//! when no known network has been connected for a while (at boot or after a dropout).
//! The Pi 4's radio can't be client and hotspot at once, so switching drops users briefly.
//!
//! Permissions: lola runs as `pi`; a polkit rule allows `pi` the NetworkManager actions
//! (`/etc/polkit-1/rules.d/50-lola-networkmanager.rules`, see docs/milestone4.md).

use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use serde::Serialize;
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};
use tracing::{info, warn};

/// NetworkManager connection profile for lola's own hotspot.
const HOTSPOT_PROFILE: &str = "lola-hotspot";
const POLL: Duration = Duration::from_secs(5);

pub struct Config {
    pub iface: String,
    pub hotspot_ssid: String,
    pub hotspot_password: String,
    /// Raise the hotspot after this long without a client connection.
    pub fallback: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// No Wi-Fi management (no interface, e.g. on a laptop).
    Unavailable,
    /// Not connected (yet); the watchdog may raise the hotspot.
    Disconnected,
    Client,
    Hotspot,
}

#[derive(Debug, Clone, Serialize)]
pub struct Network {
    pub ssid: String,
    pub signal: u8,
    pub secure: bool,
    pub in_use: bool,
    /// A saved profile exists for this SSID.
    pub known: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Known {
    pub name: String,
    pub uuid: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub mode: Mode,
    pub ssid: Option<String>,
    pub signal: Option<u8>,
    pub hotspot_ssid: String,
    pub hotspot_password: String,
    pub known: Vec<Known>,
    /// Last scan result (in hotspot mode the radio can't scan, so this may be older).
    pub networks: Vec<Network>,
    pub busy: Option<String>,
    pub last_error: Option<String>,
}

pub type OnChange = Arc<dyn Fn() + Send + Sync>;

enum Op {
    Scan,
    Connect { ssid: String, password: Option<String> },
    Forget { uuid: String },
    Hotspot(bool),
}

#[derive(Clone)]
pub struct Wifi {
    status: Arc<RwLock<Status>>,
    tx: Option<mpsc::UnboundedSender<(Op, oneshot::Sender<Result<()>>)>>,
}

impl Wifi {
    /// Starts Wi-Fi management if `cfg.iface` exists; otherwise returns a stub that reports
    /// [`Mode::Unavailable`] (so lola never touches a laptop's network in development).
    pub fn start(cfg: Config, on_change: OnChange) -> Wifi {
        let status = Arc::new(RwLock::new(Status {
            mode: Mode::Unavailable,
            ssid: None,
            signal: None,
            hotspot_ssid: cfg.hotspot_ssid.clone(),
            hotspot_password: cfg.hotspot_password.clone(),
            known: Vec::new(),
            networks: Vec::new(),
            busy: None,
            last_error: None,
        }));
        if !Path::new("/sys/class/net").join(&cfg.iface).exists() {
            info!("no {} interface: Wi-Fi management off", cfg.iface);
            return Wifi { status, tx: None };
        }
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = Worker {
            cfg,
            status: status.clone(),
            on_change,
            last_connected: Instant::now(), // the boot grace period counts from start
            forced_hotspot: false,
        };
        tokio::spawn(worker.run(rx));
        Wifi { status, tx: Some(tx) }
    }

    pub fn status(&self) -> Status {
        self.status.read().unwrap().clone()
    }

    /// Hotspot credentials while in hotspot mode, for the idle screen's join QR.
    pub fn hotspot_join(&self) -> Option<(String, String)> {
        let s = self.status.read().unwrap();
        (s.mode == Mode::Hotspot).then(|| (s.hotspot_ssid.clone(), s.hotspot_password.clone()))
    }

    async fn op(&self, op: Op) -> Result<()> {
        let tx = self.tx.as_ref().ok_or_else(|| anyhow!("Wi-Fi management is not available"))?;
        let (done, rx) = oneshot::channel();
        tx.send((op, done)).map_err(|_| anyhow!("Wi-Fi worker stopped"))?;
        rx.await.map_err(|_| anyhow!("Wi-Fi worker stopped"))?
    }

    pub async fn scan(&self) -> Result<()> {
        self.op(Op::Scan).await
    }

    pub async fn connect(&self, ssid: String, password: Option<String>) -> Result<()> {
        if ssid.is_empty() || ssid.len() > 32 {
            bail!("invalid network name");
        }
        if let Some(p) = &password
            && !(8..=63).contains(&p.len())
        {
            bail!("a WPA password has 8 to 63 characters");
        }
        self.op(Op::Connect { ssid, password }).await
    }

    pub async fn forget(&self, uuid: String) -> Result<()> {
        self.op(Op::Forget { uuid }).await
    }

    pub async fn hotspot(&self, on: bool) -> Result<()> {
        self.op(Op::Hotspot(on)).await
    }
}

struct Worker {
    cfg: Config,
    status: Arc<RwLock<Status>>,
    on_change: OnChange,
    last_connected: Instant,
    /// The user switched the hotspot on: the watchdog leaves it alone.
    forced_hotspot: bool,
}

impl Worker {
    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<(Op, oneshot::Sender<Result<()>>)>) {
        if let Err(e) = self.prepare().await {
            warn!("Wi-Fi setup: {e:#}");
            self.status.write().unwrap().last_error = Some(format!("{e:#}"));
        }
        let _ = self.scan().await;
        self.refresh().await;
        let mut tick = tokio::time::interval(POLL);
        loop {
            tokio::select! {
                op = rx.recv() => {
                    let Some((op, done)) = op else { return };
                    let result = self.handle(op).await;
                    {
                        let mut s = self.status.write().unwrap();
                        s.busy = None;
                        s.last_error = result.as_ref().err().map(|e| format!("{e:#}"));
                    }
                    self.refresh().await;
                    let _ = done.send(result);
                }
                _ = tick.tick() => {
                    self.refresh().await;
                    self.watchdog().await;
                }
            }
        }
    }

    /// Radio on (Pi OS Lite boots with it soft-blocked) and a fresh hotspot profile.
    async fn prepare(&self) -> Result<()> {
        nmcli(&["radio", "wifi", "on"]).await?;
        let _ = nmcli(&["connection", "delete", HOTSPOT_PROFILE]).await;
        nmcli(&[
            "connection", "add", "type", "wifi", "ifname", &self.cfg.iface,
            "con-name", HOTSPOT_PROFILE, "autoconnect", "no", "ssid", &self.cfg.hotspot_ssid,
            "802-11-wireless.mode", "ap", "802-11-wireless.band", "bg", "802-11-wireless.channel", "6",
            "ipv4.method", "shared", "ipv6.method", "disabled",
            "wifi-sec.key-mgmt", "wpa-psk", "wifi-sec.proto", "rsn",
            "wifi-sec.pairwise", "ccmp", "wifi-sec.group", "ccmp",
            "wifi-sec.psk", &self.cfg.hotspot_password,
        ])
        .await?;
        Ok(())
    }

    fn set_busy(&self, what: &str) {
        self.status.write().unwrap().busy = Some(what.to_string());
    }

    async fn handle(&mut self, op: Op) -> Result<()> {
        match op {
            Op::Scan => {
                self.set_busy("scanning");
                self.scan().await
            }
            Op::Connect { ssid, password } => {
                self.set_busy(&format!("connecting to {ssid}"));
                info!("Wi-Fi: connecting to {ssid:?}");
                self.forced_hotspot = false;
                self.leave_hotspot().await;
                let mut args = vec!["device", "wifi", "connect", ssid.as_str()];
                if let Some(p) = password.as_deref() {
                    args.extend(["password", p]);
                }
                args.extend(["ifname", self.cfg.iface.as_str()]);
                let result = nmcli_timeout(&args, Duration::from_secs(45)).await.map(drop);
                // Count the fallback grace period from now, success or not.
                self.last_connected = Instant::now();
                result
            }
            Op::Forget { uuid } => {
                let known = self.status.read().unwrap().known.iter().any(|k| k.uuid == uuid);
                if !known {
                    bail!("unknown network");
                }
                info!("Wi-Fi: forgetting {uuid}");
                nmcli(&["connection", "delete", "uuid", &uuid]).await.map(drop)
            }
            Op::Hotspot(true) => {
                self.set_busy("starting hotspot");
                self.forced_hotspot = true;
                self.raise_hotspot().await
            }
            Op::Hotspot(false) => {
                self.set_busy("leaving hotspot");
                self.forced_hotspot = false;
                self.leave_hotspot().await;
                self.last_connected = Instant::now();
                self.join_best_known().await
            }
        }
    }

    async fn raise_hotspot(&mut self) -> Result<()> {
        info!("Wi-Fi: starting hotspot {:?}", self.cfg.hotspot_ssid);
        nmcli_timeout(&["connection", "up", HOTSPOT_PROFILE], Duration::from_secs(30)).await?;
        Ok(())
    }

    async fn leave_hotspot(&self) {
        if self.status.read().unwrap().mode == Mode::Hotspot {
            info!("Wi-Fi: leaving hotspot");
            let _ = nmcli(&["connection", "down", HOTSPOT_PROFILE]).await;
            self.refresh().await;
        }
    }

    /// Scans and brings up the saved network with the strongest signal. Not
    /// `nmcli device connect`: that may pick the hotspot profile, which is always "available".
    async fn join_best_known(&self) -> Result<()> {
        self.scan().await?;
        let best = {
            let s = self.status.read().unwrap();
            best_known(&s.networks, &s.known).map(|k| (k.name.clone(), k.uuid.clone()))
        };
        let Some((name, uuid)) = best else {
            bail!("no saved network in range");
        };
        info!("Wi-Fi: joining {name:?}");
        nmcli_timeout(&["connection", "up", "uuid", &uuid], Duration::from_secs(45)).await.map(drop)
    }

    async fn watchdog(&mut self) {
        let (mode, has_known) = {
            let s = self.status.read().unwrap();
            (s.mode, !s.known.is_empty())
        };
        let now = Instant::now();
        if mode == Mode::Client {
            self.last_connected = now;
        }
        let since = now - self.last_connected;
        if should_raise_hotspot(mode, since, self.cfg.fallback, self.forced_hotspot, has_known) {
            if has_known {
                warn!("Wi-Fi: no known network for {} s, starting the setup hotspot", since.as_secs());
            } else {
                warn!("Wi-Fi: no saved networks, starting the setup hotspot");
            }
            // The radio can't scan in hotspot mode: scan now, so the page can offer the
            // networks around (e.g. the venue's Wi-Fi) while lola runs the hotspot.
            if let Err(e) = self.scan().await {
                warn!("Wi-Fi: scan before hotspot: {e:#}");
            }
            if let Err(e) = self.raise_hotspot().await {
                warn!("Wi-Fi: hotspot failed: {e:#}");
                self.status.write().unwrap().last_error = Some(format!("hotspot: {e:#}"));
            }
            self.last_connected = Instant::now(); // don't retry every tick
            self.refresh().await;
        }
    }

    async fn scan(&self) -> Result<()> {
        if self.status.read().unwrap().mode == Mode::Hotspot {
            bail!("cannot scan while the hotspot is on");
        }
        let out = nmcli_timeout(
            &["-t", "-e", "yes", "-f", "SSID,SIGNAL,SECURITY,IN-USE", "device", "wifi", "list",
              "ifname", &self.cfg.iface, "--rescan", "yes"],
            Duration::from_secs(30),
        )
        .await?;
        let mut networks = parse_networks(&out);
        let known = self.status.read().unwrap().known.clone();
        for n in &mut networks {
            n.known = known.iter().any(|k| k.name == n.ssid);
        }
        self.status.write().unwrap().networks = networks;
        Ok(())
    }

    /// Reads the current state from NetworkManager and notifies on mode/SSID changes.
    async fn refresh(&self) {
        let before = {
            let s = self.status.read().unwrap();
            (s.mode, s.ssid.clone())
        };
        let (mode, ssid, signal) = match self.current().await {
            Ok(v) => v,
            Err(e) => {
                warn!("Wi-Fi status: {e:#}");
                return;
            }
        };
        let known = match nmcli(&["-t", "-e", "yes", "-f", "NAME,UUID,TYPE", "connection", "show"]).await {
            Ok(out) => parse_known(&out),
            Err(_) => self.status.read().unwrap().known.clone(),
        };
        {
            let mut s = self.status.write().unwrap();
            s.mode = mode;
            s.ssid = ssid.clone();
            s.signal = signal;
            for n in &mut s.networks {
                n.known = known.iter().any(|k| k.name == n.ssid);
                n.in_use = ssid.as_deref() == Some(n.ssid.as_str()) && mode == Mode::Client;
            }
            s.known = known;
        }
        if before != (mode, ssid) {
            info!("Wi-Fi: {mode:?} {}", self.status.read().unwrap().ssid.as_deref().unwrap_or(""));
            (self.on_change)();
        }
    }

    async fn current(&self) -> Result<(Mode, Option<String>, Option<u8>)> {
        let out = nmcli(&["-t", "-e", "yes", "-f", "DEVICE,STATE,CONNECTION", "device"]).await?;
        let row = out
            .lines()
            .map(split_terse)
            .find(|f| f.first().map(String::as_str) == Some(self.cfg.iface.as_str()))
            .ok_or_else(|| anyhow!("{} not known to NetworkManager", self.cfg.iface))?;
        let state = row.get(1).map(String::as_str).unwrap_or("");
        let conn = row.get(2).cloned().unwrap_or_default();
        if state == "connected" && conn == HOTSPOT_PROFILE {
            return Ok((Mode::Hotspot, Some(self.cfg.hotspot_ssid.clone()), None));
        }
        if state != "connected" {
            return Ok((Mode::Disconnected, None, None));
        }
        // SSID and signal of the network in use (no rescan: cheap).
        let list = nmcli(&["-t", "-e", "yes", "-f", "IN-USE,SSID,SIGNAL", "device", "wifi", "list",
                           "ifname", &self.cfg.iface, "--rescan", "no"]).await?;
        let used = list.lines().map(split_terse).find(|f| f.first().map(String::as_str) == Some("*"));
        let ssid = used.as_ref().and_then(|f| f.get(1).cloned()).or(Some(conn));
        let signal = used.and_then(|f| f.get(2).and_then(|s| s.parse().ok()));
        Ok((Mode::Client, ssid, signal))
    }
}

/// The saved profile whose network is in range with the strongest signal.
fn best_known<'a>(networks: &[Network], known: &'a [Known]) -> Option<&'a Known> {
    networks
        .iter()
        .filter_map(|n| known.iter().find(|k| k.name == n.ssid).map(|k| (n.signal, k)))
        .max_by_key(|(signal, _)| *signal)
        .map(|(_, k)| k)
}

/// The watchdog's decision, kept pure for testing. Without any saved network there is
/// nothing to wait for, so the hotspot comes at once; otherwise after `fallback`
/// (a saved network may just be briefly out of reach).
pub fn should_raise_hotspot(
    mode: Mode,
    since_connected: Duration,
    fallback: Duration,
    forced: bool,
    has_known: bool,
) -> bool {
    mode == Mode::Disconnected && !forced && (!has_known || since_connected >= fallback)
}

async fn nmcli(args: &[&str]) -> Result<String> {
    nmcli_timeout(args, Duration::from_secs(15)).await
}

async fn nmcli_timeout(args: &[&str], timeout: Duration) -> Result<String> {
    let child = Command::new("nmcli")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let out = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .map_err(|_| anyhow!("nmcli timed out"))??;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let err = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("nmcli failed");
        bail!("{}", err.trim().trim_start_matches("Error: "));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Splits one line of `nmcli -t -e yes` output: fields separated by `:`, with `\:` and `\\`.
pub fn split_terse(line: &str) -> Vec<String> {
    let mut fields = vec![String::new()];
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(n) = chars.next() {
                    fields.last_mut().unwrap().push(n);
                }
            }
            ':' => fields.push(String::new()),
            c => fields.last_mut().unwrap().push(c),
        }
    }
    fields
}

/// `SSID:SIGNAL:SECURITY:IN-USE` lines → networks, one per SSID (strongest), hidden ones dropped.
fn parse_networks(out: &str) -> Vec<Network> {
    let mut nets: Vec<Network> = Vec::new();
    for f in out.lines().map(split_terse) {
        let [ssid, signal, security, in_use] = f.as_slice() else { continue };
        if ssid.is_empty() {
            continue;
        }
        let n = Network {
            ssid: ssid.clone(),
            signal: signal.parse().unwrap_or(0),
            secure: !security.is_empty() && security != "--",
            in_use: in_use == "*",
            known: false,
        };
        match nets.iter_mut().find(|x| x.ssid == n.ssid) {
            Some(x) => {
                x.in_use |= n.in_use;
                if n.signal > x.signal {
                    x.signal = n.signal;
                }
            }
            None => nets.push(n),
        }
    }
    nets.sort_by_key(|n| std::cmp::Reverse(n.signal));
    nets
}

/// `NAME:UUID:TYPE` lines → saved Wi-Fi profiles, without lola's hotspot.
fn parse_known(out: &str) -> Vec<Known> {
    out.lines()
        .map(split_terse)
        .filter_map(|f| match f.as_slice() {
            [name, uuid, ty] if ty == "802-11-wireless" && name != HOTSPOT_PROFILE => {
                Some(Known { name: name.clone(), uuid: uuid.clone() })
            }
            _ => None,
        })
        .collect()
}

/// The hotspot password: read from `path`, or generated (10 characters, no look-alikes)
/// and saved there on first use, so phones that joined once keep working.
pub fn hotspot_password(path: &Path) -> Result<String> {
    if let Ok(p) = std::fs::read_to_string(path) {
        let p = p.trim().to_string();
        if (8..=63).contains(&p.len()) {
            return Ok(p);
        }
    }
    const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut bytes = [0u8; 10];
    use std::io::Read;
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let pw: String = bytes.iter().map(|b| ALPHABET[*b as usize % ALPHABET.len()] as char).collect();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, format!("{pw}\n"))?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(pw)
}

/// Text for a "join this Wi-Fi" QR code (understood by Android and iOS cameras).
pub fn join_qr_text(ssid: &str, password: &str) -> String {
    let esc = |s: &str| {
        s.chars()
            .flat_map(|c| match c {
                '\\' | ';' | ',' | ':' | '"' => vec!['\\', c],
                c => vec![c],
            })
            .collect::<String>()
    };
    format!("WIFI:T:WPA;S:{};P:{};;", esc(ssid), esc(password))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terse_split() {
        assert_eq!(split_terse(r"a\:b:c\\d::e"), ["a:b", r"c\d", "", "e"]);
        assert_eq!(split_terse("*:Home:98"), ["*", "Home", "98"]);
    }

    #[test]
    fn networks() {
        let out = "Home:98:WPA2:*\nHome:60:WPA2:\n:40:WPA2:\nCafe\\:Free:50::\nOld:30:--:\n";
        let n = parse_networks(out);
        assert_eq!(n.iter().map(|x| x.ssid.as_str()).collect::<Vec<_>>(), ["Home", "Cafe:Free", "Old"]);
        assert!(n[0].in_use && n[0].secure && n[0].signal == 98);
        assert!(!n[1].secure && !n[2].secure);
    }

    #[test]
    fn known() {
        let out = "Wired connection 1:aaa:802-3-ethernet\nHome:bbb:802-11-wireless\nlola-hotspot:ccc:802-11-wireless\n";
        let k = parse_known(out);
        assert_eq!(k.len(), 1);
        assert_eq!((k[0].name.as_str(), k[0].uuid.as_str()), ("Home", "bbb"));
    }

    #[test]
    fn best_saved_network() {
        let net = |ssid: &str, signal| Network { ssid: ssid.into(), signal, secure: true, in_use: false, known: false };
        let k = |name: &str| Known { name: name.into(), uuid: format!("uuid-{name}") };
        let nets = [net("Cafe", 90), net("Home", 70), net("Office", 40)];
        let known = [k("Office"), k("Home")];
        assert_eq!(best_known(&nets, &known).unwrap().name, "Home");
        assert!(best_known(&nets, &[k("Elsewhere")]).is_none());
    }

    #[test]
    fn watchdog() {
        let f = Duration::from_secs(60);
        let s = Duration::from_secs;
        // With saved networks: wait for the fallback time.
        assert!(should_raise_hotspot(Mode::Disconnected, s(61), f, false, true));
        assert!(!should_raise_hotspot(Mode::Disconnected, s(30), f, false, true));
        // No saved networks: at once.
        assert!(should_raise_hotspot(Mode::Disconnected, s(0), f, false, false));
        // Never while connected, already in hotspot mode, or after the user chose the hotspot.
        assert!(!should_raise_hotspot(Mode::Client, s(600), f, false, false));
        assert!(!should_raise_hotspot(Mode::Hotspot, s(600), f, false, false));
        assert!(!should_raise_hotspot(Mode::Disconnected, s(600), f, true, true));
    }

    #[test]
    fn password_is_generated_once() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("state/hotspot-password");
        let a = hotspot_password(&p).unwrap();
        assert_eq!(a.len(), 10);
        assert!(a.chars().all(|c| c.is_ascii_alphanumeric() && !"0o1li".contains(c)));
        assert_eq!(hotspot_password(&p).unwrap(), a);
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn join_qr() {
        assert_eq!(join_qr_text("lola", "abc;def"), r"WIFI:T:WPA;S:lola;P:abc\;def;;");
    }
}
