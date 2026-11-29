# Milestone 3 — YouTube: search, download, self-update

Done 2026-11-29 (owner tested on the Pi over Wi-Fi, mains). Usability round still open.

## On the Pi

- `/opt/lola/yt-dlp` (standalone `yt-dlp_linux_aarch64`) and `/opt/lola/deno`, both from public
  GitHub releases, owned by `pi` so `yt-dlp -U` and `deno upgrade` work without sudo.
  Installed by hand for now; the provisioning script (milestone 5) must do the same.
- Versions at install: yt-dlp 2026.11.23, Deno 2.9.8.

## Measurements (Pi 4, Wi-Fi/Ethernet)

| Step | Time |
|---|---|
| Search, `ytsearch10:` with `--flat-playlist -J` | 4.7 s |
| Download "Me at the zoo" (19 s video), first run | 22.8 s |
| Download a 4 min karaoke video (KaraFun "Take on Me"), 17 MB | 22.9 s |
| JS challenge with **Deno** (health video, no cache) | 14.7 s total |
| JS challenge with **QuickJS** 2025.04.26 (Debian package) | 48.5 s total |

Most of a download's time is solving YouTube's JS challenge, not the transfer.
**QuickJS is 3× slower than Deno**, which would add ~35 s to every download, so Deno stays.
(QuickJS was removed again.)

Format: `-S vcodec:h264,res:1080,acodec:m4a --merge-output-format mp4` gave H.264 720p + AAC
for the karaoke video (hardware decoding on the Pi, see milestone 1).

## What lola does

- **Search** (web page, YouTube tab): `yt-dlp --flat-playlist -J "ytsearch10:<query> karaoke"`
  ("karaoke" is added unless the query has it). Results already in the library are offered as
  "Add" instead of "Get".
- **Download**: one at a time, at `nice 10`, into the songs directory as `Title---<id>.mp4`
  (pikaraoke's naming). Partial files go to `<songs>/.lola-tmp/` (hidden, so a rescan never sees
  them). Progress is read from `--progress-template`; the final path from
  `--print after_move:filepath`. Afterwards: rescan, then queue for the singer. A video that is
  already in the library is queued without downloading.
- **Health check** at every start and after every update: downloads `jNQXAC9IVRw`
  ("Me at the zoo", 19 s) into a scratch directory; 3 attempts 20 s apart (the network may not be
  up yet after boot). Shown on the idle screen ("YouTube OK / broken / checking…") and the page.
  First check on the Pi: OK after 22 s.
- **Update** button: `yt-dlp -U`, then `deno upgrade`, then a new health check. Optional timer:
  `--update-hours N` (default 0 = off).
- yt-dlp always runs with `--ignore-config` and `--js-runtimes deno:/opt/lola/deno`.

## Related changes

- The address on the idle screen prefers Wi-Fi (`wlan0`); it is re-read every 15 s and the
  idle screen is redrawn when it changes (Wi-Fi joins, later: hotspot mode).
- mpv runs with `--osc=no --ytdl=no --load-scripts=no`: the on-screen controller's idle screen
  ("Drop files or URLs to play here") was showing behind lola's QR code on mpv 0.40.
  `--load-scripts=no` alone did not help: it only covers external scripts, not built-in ones.

## Tests

- Unit tests for error parsing and status labels.
- `tests/smoke.rs::youtube_download_is_queued`: stand-in yt-dlp/Deno scripts (no network);
  health check, search, download into the library, automatic queueing, "already have it".

## Open (usability round)

- YouTube search should show matching **library songs first**, then YouTube results, with
  results already in the library moved to the top. (Owner found a downloaded song via YouTube
  search once, but not with a different query.)
- Nightly GitHub Actions check with the latest yt-dlp (acceptance check): milestone 5 with the
  release workflow.
