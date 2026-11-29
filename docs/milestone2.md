# Milestone 2 — player, queue and web UI

Done 2026-11-29. Tested on the laptop (automated) and on the Pi with the LCD (by the owner).

## What it does

- `lola` starts mpv (`--idle --force-window`) and drives it over the JSON IPC socket.
  If mpv dies, lola restarts it and continues with the queue. mpv gets `PR_SET_PDEATHSIG`,
  so it never outlives lola (an orphaned mpv would hold the screen).
- Library: `.mp4/.webm/.mkv`, `.cdg` + `.mp3` pairs, `.zip` with `.cdg` + `.mp3`; any depth
  below `--songs`. Titles drop pikaraoke's `---<videoid>` suffix. Word search.
- Queue: add with singer name (remembered by the phone), remove, skip, pause, software volume
  (0–100 %, starts at `--volume`, default 100). Auto-advance on end of file; stale `end-file`
  events cannot skip a second song.
- Per-song mpv settings from milestone 1: CDG at `--vf=fps=30` with the MP3 as `audio-files`;
  zipped songs are extracted to `/tmp/lola-zip/` first.
- Idle screen: "lola", QR code, address and song count, drawn by mpv as an ASS overlay
  (`osd-overlay`), redrawn when the screen size becomes known. The web page shows the same QR.
- Web UI on port 8080 (port 80 comes with the systemd unit in milestone 5).
- Log lines for queue, skip, pause, volume and song changes.

## Tests

- 7 unit tests (library, search, queue state machine incl. skip/end-of-file races, idle screen).
- `tests/smoke.rs` (acceptance check): real mpv with `--vo=null --ao=null`, generated CDG+MP3
  and zipped songs; queues over HTTP and checks via mpv's socket that playback advances;
  skip to a zip song, volume set and clamped, pause, back to idle. ~3 s.

## On the Pi (2026-11-29, battery, LCD 1024x600, Ethernet)

Started by hand: `lola --songs /srv/songs` (binary in `/usr/local/bin`).

- Idle screen with QR code shown on the LCD; scanning it opened the page on the phone.
- Owner queued ABBA (CDG) and a-ha (MP4) from the phone; pause, skip and volume work.
- Song ending by itself → next song starts; empty queue → idle screen with QR returns.
- No warnings in lola's log. Undervoltage events still occur (9 in ~20 min), see milestone 1.

## Not done (later milestones)

- Start at boot (systemd), port 80: milestone 5.
- Swapping the LCD for a TV without a restart (HDMI hotplug): later, see CLAUDE.md.
- YouTube status on the idle screen: milestone 3.
