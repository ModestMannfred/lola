# lola — karaoke appliance, project handover

"Her name was Lola, she was a showgirl." `lola` is the repo name, binary name, systemd
service name and the new Pi's hostname. Headless karaoke machine for a Raspberry Pi 4B. A rewrite inspired by
[pikaraoke](https://github.com/vicwomg/pikaraoke) by vicwomg; credit it in the README.
No license was visible on that repo, so share no code or assets with it unless a
license permitting that is confirmed.

## Working rules
- Never read, print, export, decrypt or copy credentials from any credential store.
- Commits: deliver the commit message as text; the owner runs the commit.
- The Pi is for running and debugging only. All compiling happens on the dev laptop
  (WSL2) or in GitHub Actions. The Pi is reached over SSH from the dev laptop.

## Development setup
- **Dev machine:** a Windows laptop running Claude Code inside WSL2 (Ubuntu).
  Rust toolchain and `cargo-zigbuild` live in WSL2.
- **Sync point:** the GitHub repo. GitHub Actions does release builds.
- **Pi on the LAN:** `192.168.0.100` (DHCP; reserve it on the router). During development
  the Pi is on **Ethernet to the router**, so Wi-Fi work (milestone 4) cannot cut the
  dev connection.
- **AP-mode testing:** a laptop joined to the Pi's hotspot has no internet, so those tests
  are run by hand (on the second laptop) and the results reported back.
- **Songs backup:** local only, with rsync from WSL2.

## Hardware facts
- Raspberry Pi 4B. A fresh SD card holds the new OS (the 32 GB "limit" is a myth; Imager
  formats larger cards correctly). The old pikaraoke SD card stays untouched as the
  fallback for parties and for the milestone 0 baseline.
- Video: HDMI to a **1024x600 LCD** (`HDMI-A-1`) by default; optionally a TV or projector
  via HDMI instead. Priorities: (1) LCD only, working reliably; (2) later, swapping to a TV
  without a restart: lola detects HDMI hotplug and restarts mpv with the new display's mode;
  (3) nice to have, never done before: LCD and TV at the same time.
  Audio: the **3.5 mm headphone jack**, not HDMI.
  Pin the ALSA device explicitly; do not rely on defaults.
- The 5V rail is tight (an HDMI audio extractor was removed for power reasons).
  Suspect undervoltage in any instability: `vcgencmd get_throttled` must be `0x0`.
- Power wiring: mains adapter → 12 V → TalentCell YB1208300-USB battery and the amplifier.
  The battery's USB output (**5 V / 2 A max**) feeds the Pi and an LCD display, so the Pi is on
  that output even when mains is plugged in. The Pi 4's spec is 5.1 V / 3 A.
- **Normal power at parties is a battery**, not mains. Power-related measurements
  and acceptance checks (boot timing, `get_throttled`, the 2-hour session) must be
  done on battery; mains runs are the reference for comparison.
- Network: sometimes at the edge of Wi-Fi range, sometimes standalone in AP mode.

## Why the old setup failed
- yt-dlp breaks periodically, and pikaraoke versions pinned or bundled it, forcing app upgrades.
- Pikaraoke's player became a browser page, which forced a desktop OS. That desktop is the
  main cause of the slow, failing startup (to be confirmed by measurement).
- The Node.js requirement is really yt-dlp's: it needs a JS runtime for YouTube player
  challenges. **Any on-device YouTube downloader still needs one.** Use the single-file
  Deno binary in /opt, and check whether a lighter runtime that yt-dlp supports
  (e.g. QuickJS) is fast enough on the Pi.

## Decisions
- **OS:** Raspberry Pi OS Lite 64-bit, with no desktop, X or Wayland. Flash it from Windows with
  Raspberry Pi Imager (enable SSH and Wi-Fi there). Then run one idempotent provisioning
  script from the dev laptop over SSH. No Buildroot/Yocto unless measurements force it.
- **Songs are never in the image.** They live on a USB stick formatted **ext4**, mounted
  at the fixed path `/srv/songs` via `/etc/fstab` by UUID with `nofail` — no automounter,
  so the path never drifts (desktop automount renames the mountpoint after unclean
  removals). Not a partition on the SD card: Imager wipes the whole card. Until the stick
  exists, `/srv/songs` is a plain directory on the SD card. App updates replace one
  binary; reflashing is OS-only.
- **App updates** are rare: download the release to the laptop and `scp` it to the Pi.
  No GitHub credential on the Pi.
- **App:** one Rust binary, cross-compiled for `aarch64-unknown-linux-gnu`
  (cargo-zigbuild or cross; GitHub Actions release build).
  - Web UI: axum serving plain HTML/JS. No npm, no frontend build step. QR code to join.
  - Player: mpv drawing straight to the screen (`--vo=gpu --gpu-context=drm` or
    `--vo=drm`, whichever works on the Pi 4), driven over its JSON socket interface.
    Idle screen shows the QR code.
  - Formats: MP4/WebM (YouTube downloads), CDG+MP3 pairs, and CDG+MP3 in `.zip`.
  - **No pitch shifting** (not used).
  - Downloads: run the standalone `yt-dlp_linux_aarch64` binary as an external command
    only. Search with `ytsearchN:`. Self-update with `yt-dlp -U`, from a web UI
    button and an optional timer. A broken YouTube must be fixable without an app release.
    The updater also updates the Deno binary (newer yt-dlp may need a newer runtime).
    Both come from public GitHub releases, so no credentials are needed.
  - YouTube health check on the Pi: the machine is stored powered off between parties,
    so at every boot (and after each update) download one fixed short video and show
    "YouTube OK / broken" on the idle screen next to the QR code.
  - Library: keep pikaraoke's filename convention (`Title---<videoid>.ext`) so the
    existing song collection imports unchanged.
  - Wi-Fi: NetworkManager via nmcli, D-Bus later if needed. The web page offers
    scan, connect, forget and switch to AP mode, all live with no restart. Watchdog: if no
    known network connects within ~60 s, raise a setup hotspot. The Pi 4's built-in
    radio cannot reliably run client and AP at once, so a mode switch drops users briefly.
    For poor range, recommend a USB Wi-Fi adapter with an external antenna (mind the 5V budget).

## Status (2026-11-29)
- **Milestone 0 done:** `docs/baseline.md`. **Milestone 1 done:** `docs/milestone1.md`
  (working mpv flags and ALSA device are there).
- **Milestone 2 done:** `docs/milestone2.md`. Tested on the laptop (unit tests +
  `tests/smoke.rs`) and on the Pi with the LCD.
- **Milestone 3 done:** `docs/milestone3.md`. yt-dlp and Deno in `/opt/lola` (owned by `pi`);
  YouTube search, download, update button and health check on the idle screen.
- **Milestone 4 done:** `docs/milestone4.md`. Wi-Fi manager and hotspot fallback; polkit rule
  for `pi` installed by hand on the Pi.
- **Web page usability round done:** `docs/web-ui.md` (tabs; library songs first in YouTube
  search; lockout with admin PIN against party sabotage).
- lola's state lives in `~/.local/state/lola/` on the Pi: `hotspot-password`, `admin-pin`,
  `admin-tokens` (all 0600). Never print them; the owner reads the PIN on the Pi. Reprovisioning
  must keep this directory.
- **Milestone 5 done:** `docs/milestone5.md`. `deploy/provision.sh pi@<pi> [binary]` sets up or
  updates the Pi (idempotent); lola runs as `lola.service` on **port 80** and starts at boot
  (QR code 40 s after power-on). Deploy new builds through the script, not by hand.
  GitHub workflows: CI and release on tag (the nightly YouTube check was dropped, see below).
- **Songs stick done:** `docs/songs-stick.md`; 3,187 songs (20 GB) on it, rescan 0.25 s,
  search ~3 ms. Cold-boot acceptance passed (5 of 5, owner's call). Open: the 2-hour check
  (needs the separate 5 V supply), first release tag, cleanup from `tools/song_audit.py`
  (report and the owner's cleanup list live on the stick in `/srv/songs/.cleanup/`, trash in
  `/srv/songs/.trash/`; song data is never in the repo).
- **Next (agreed 2026-11-29):** kamikaze karaoke mode and the popular-songs list, in one commit;
  both need a persistent play history in the state directory. Open questions for the owner before
  building: which kamikaze variant (random song for whoever taps, title hidden until it starts /
  random song and random singer / fill an empty queue), and what counts as a play for the ranking
  (sung to the end / queued / played at least a minute).
- **Score after each song done** (`src/score.rs`, `assets/sounds/README.md`): our own generous
  distribution (mean ~81, floor 40, tested over 100,000 samples), drum roll with the number landing
  on its hit at 2.4 s, crowd reaction by score (golf 30–74 "meh", applause 75–89, cheering 90+),
  confetti burst from 75 up, booing with rotten vegetables below 30, which only Tobi/Tobias reaches
  (easter egg). Sounds are CC0 (Freesound, BigSoundBank), nothing from pikaraoke. Scores are not
  kept. Admin demo: Setup tab, "Score display" (`POST /api/score/demo`).
- **Address during songs done:** bottom left; CD+G: two lines in the left black bar, larger;
  videos: one line, semi-transparent. A QR code during songs was tried and dropped: in the
  ~95 px bar on the 7" LCD it was too small for phones to read.
- The Pi runs the **new SD card**: Pi OS Lite 64-bit (trixie), hostname `lola`,
  `192.168.0.100` on Ethernet, SSH key login, passwordless sudo
  (`/etc/sudoers.d/010_pi-nopasswd`), mpv + ffmpeg installed, test songs in
  `/srv/songs/_test/` (a plain directory; the USB stick is not set up yet).
  The old pikaraoke card is the party fallback; do not modify it.
- Wi-Fi: saved NetworkManager connection to the home network (autoconnect), `192.168.0.83`.
  Imager's Wi-Fi settings did not take effect: the radio was soft-blocked and no network was
  saved. Pi OS Lite has no `rfkill` binary; use `nmcli radio wifi on` (milestones 4 and 5).
- The Pi is often packed away; ask before assuming it is on.
- Power: undervoltage on the battery's 5 V / 2 A output even without a desktop. A separate
  12 V → 5.1 V ≥3 A converter for the Pi is the recommended fix (owner's decision).
- Laptop toolchain: rustup stable, `cargo-zigbuild` + zig (pip), mpv 0.34 (for tests).
  Pi build: `cargo zigbuild --release --target aarch64-unknown-linux-gnu.2.36`.
- The song collection lives on the owner's **other** laptop; it is copied with rsync
  from there.

## Milestones (riskiest first)
0. Measure the current Pi (old SD card): `systemd-analyze blame`, `journalctl -b -p warning`,
   `vcgencmd get_throttled`, SD card health, plus a stopwatch time from power-on to
   pikaraoke's QR code. Record the results in `docs/baseline.md`.
1. On fresh Pi OS Lite: mpv plays **one CDG+MP3 and one MP4** with sound from the
   headphone jack, without a desktop. Note the exact mpv flags and ALSA device that work.
   This validates the whole architecture; do it before writing app code.
2. Player and queue, with the web UI to search the local library, queue, skip and see now-playing.
3. yt-dlp search, download and self-update; Deno or alternative runtime in /opt.
4. Wi-Fi manager and AP fallback watchdog.
5. Provisioning script, systemd unit, and a release workflow.

## Backlog (owner's wishes, after milestone 5 unless reprioritised)
- **Own background image** for the idle screen (QR overlay on top). Upload via the Setup tab
  (admin) or a file in the state directory. Open: also between songs?
- **Kamikaze karaoke mode** (like a random-song adder). Open, to clarify with the owner: random
  song for whoever taps (title hidden until it starts?), random singer from recent names, or
  random songs when the queue runs empty.
- **Popular songs list** (browse, in addition to search): songs ranked by how often and how
  recently they were queued. Needs a persistent play history in the state directory
  (song id + timestamp per queue/play), since the queue itself is lost on restart.
  Ranking proposal: each play counts with a weight that halves over time (e.g. half-life
  ~3 months), so old favourites fade slowly and recent hits rise. Shown as its own view
  in the Songs tab, with "Add" like search results.
- From earlier rounds: swap LCD ↔ TV without restart (HDMI hotplug); later maybe LCD and TV at once.

## Acceptance checks (independent of the developer)
- 10 cold boots in a row, each reaching the QR code on the TV with zero failed starts;
  the time from power-on is measured with a stopwatch and recorded.
- `vcgencmd get_throttled` reads `0x0` after a 2-hour session.
- Automated smoke test: queue a song over HTTP and confirm mpv reports playback
  advancing over its socket.
- ~~Nightly GitHub Actions YouTube check~~: dropped 2026-12-05 by the owner. In its first week
  YouTube bot-blocked GitHub's runners every single night (5 of 5 runs "inconclusive"), and the
  schedule itself was unreliable. The Pi's boot-time check is the one that counts.
- Audio/video sync and audio quality from the jack: judged by ear. There is no automated check.
