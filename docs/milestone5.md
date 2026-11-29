# Milestone 5 — provisioning, systemd unit, release workflow

Done 2026-11-29 (cold-boot test by the owner; the 10-boot and 2-hour acceptance checks are open).

## Provisioning

From the dev laptop: `deploy/provision.sh pi@<pi> [lola-binary]`. It copies `deploy/setup-pi.sh`
and `deploy/lola.service` (and the binary, if given) to the Pi and runs the setup with sudo.
The first run on a fresh Pi asks for pi's sudo password once. Every step is idempotent and
reports `ok` or `changed`; a second run changes nothing and does not restart lola.

What `setup-pi.sh` does:
1. Passwordless sudo for `pi` (`/etc/sudoers.d/010_pi-nopasswd`, checked with `visudo -c`).
2. Packages `mpv ffmpeg curl` if missing.
3. `yt-dlp` and Deno into `/opt/lola` (owned by `pi`, so they can update themselves).
4. `/srv/songs` as a plain directory unless something is mounted there (USB stick: open).
5. The polkit rule for NetworkManager (milestone 4).
6. Quiet boot: `quiet loglevel=3 vt.global_cursor_default=0 logo.nologo consoleblank=0` appended
   to `/boot/firmware/cmdline.txt` (backup `cmdline.txt.before-lola`).
7. Off: cloud-init (only needed for Imager's first boot), bluetooth, udisks2 (no automounter),
   NetworkManager-wait-online (lola's watchdog handles a missing network), apt-daily timers
   (no package updates at party boot; update through this script).
8. Persistent system log: `/etc/systemd/journald.conf.d/90-lola-persistent.conf` with
   `Storage=persistent`, `SystemMaxUse=50M`, `SyncIntervalSec=30s`. Pi OS keeps the journal in RAM
   only (`40-rpi-volatile-storage.conf`), so after a crash or power loss nothing was left to read.
   Now: `journalctl -b -1 -u lola` shows the previous boot (verified across a reboot).
9. Installs the lola binary; installs and enables `lola.service`; restarts lola only if the
   binary or unit changed. Stops a lola that was started by hand.

lola's state (`~pi/.local/state/lola`: hotspot password, admin PIN and tokens) and the songs
are never touched.

## systemd unit (`deploy/lola.service`)

Runs as `pi` (groups video, render, audio, input), `lola --songs /srv/songs --port 80`, with
`CAP_NET_BIND_SERVICE` for port 80. `Restart=always`, `KillMode=control-group` (mpv and yt-dlp
stop with it). Ordered after NetworkManager, without waiting for the network to be online.
The web page is now at `http://<pi>/` (port 80).

## Boot (cold boot, battery/mains via the battery, LCD, Ethernet + Wi-Fi)

| | Old pikaraoke setup | lola |
|---|---|---|
| `systemd-analyze` | 50.0 s | **16.7 s** |
| QR code on the screen (stopwatch from power-on) | 4:30–6:10 | **0:40** |
| lola started (kernel time) | – | 16.3 s |
| mpv running, QR drawn | – | 20.0 s |
| Wi-Fi connected | – | 24.6 s |
| YouTube health check OK | – | 47.4 s |

The stopwatch time also covers the firmware and the display waking up before the kernel.

## GitHub Actions

- `ci.yml`: on push/PR: clippy (`-D warnings`), all tests (with mpv), Pi build as artifact.
- `release.yml`: on a tag `vX.Y.Z` (must match `Cargo.toml`): Pi build, `lola-aarch64.tar.gz`
  (binary, `deploy/`, README) plus SHA-256 as a GitHub release. Install: download to the laptop,
  unpack, `deploy/provision.sh pi@<pi> lola/lola`. No GitHub credential on the Pi.
- `youtube-check.yml`: nightly (03:17 UTC) and by hand: latest yt-dlp + Deno download lola's
  health video. Only a warning: YouTube often blocks GitHub's runners; the Pi's boot check counts.

## Fixed along the way

- Guest phones got a `forEach` error: since the lockout they receive only the Wi-Fi mode, but the
  page tried to list networks. The Wi-Fi section now renders only for the admin.

## Open

- Acceptance: 10 cold boots in a row with stopwatch times; `get_throttled` = `0x0` after a 2-hour
  session (needs the separate 5 V supply first; currently `0x50005` = undervoltage now).
- USB stick for the songs (ext4, fstab by UUID, `nofail`): provisioning step once the stick is here.
- First real release (tag) once the workflows ran green on GitHub.
