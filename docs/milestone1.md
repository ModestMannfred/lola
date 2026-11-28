# Milestone 1 — mpv without a desktop

Started 2026-11-28 on the new SD card. Status: **passed.** MP4 and CDG+MP3 play with picture and sound from the jack, without a desktop.
Open: the power supply (see Power).

## Setup

- Raspberry Pi OS Lite 64-bit, **Debian 13 (trixie)**, kernel `6.18.50+rpt-rpi-v8`, hostname `lola`.
- Flashed with Raspberry Pi Imager 2: user `pi`, password login, then the laptop's
  `id_ed25519` key added with `ssh-copy-id`.
- Passwordless sudo for `pi`: `/etc/sudoers.d/010_pi-nopasswd`. The Imager-created user
  on trixie needs a password for sudo by default; the provisioning script (milestone 5)
  must set this.
- Ethernet, `192.168.0.100`. Power: battery (TalentCell USB 5 V / 2 A), LCD connected.
- First boot measured with `systemd-analyze`: 3.2 s kernel + 47.1 s userspace = 50.2 s;
  `multi-user.target` after 24.9 s. RAM in use after boot: 178 MB of 905 MB.
- Installed: `mpv` 0.40.0. `ffmpeg` 7.1 was pulled in as a dependency (yt-dlp will need it anyway).

## Devices

- Audio: `card 0: Headphones [bcm2835 Headphones]` is the 3.5 mm jack.
  mpv device string: **`alsa/plughw:CARD=Headphones,DEV=0`** (by name, not by number).
- Video: DRM card `/dev/dri/card1` (vc4), connector **HDMI-A-1**, which is the screen in use.
  Its preferred mode is **1024x600 @ 59.82 Hz** (the LCD); it also offers 1920x1080.
  HDMI-A-2 is unused.

## Test files

Synthetic, in `/srv/songs/_test/` (a plain directory on the SD card until the USB stick exists):
- `test-cdg.cdg` + `test-cdg.mp3`: 30 s CD+G made by a small generator (coloured tiles fill the
  screen column by column; the border colour changes every second), with a 440 Hz tone.
- `test-720p-h264.mp4`, `test-1080p-h264.mp4`: 30 s ffmpeg test pattern, H.264 + AAC tone.

A real CDG song and a real YouTube MP4 from the collection are still to be tested.

## Results (all with `--volume=0`; nobody watching the screen)

Measured through mpv's JSON IPC socket after ~13 s of playback. "Drops" = `frame-drop-count`.

| Settings | File | Drops | mpv CPU | Note |
|---|---|---|---|---|
| `--vo=gpu --gpu-context=drm --hwdec=auto` | 720p | – | ~55 % | auto picks **software** decoding (tries nvdec/vaapi/vulkan only) |
| `--hwdec=no` | 1080p | 342 / 565 | 126 % | ARM throttled to 600 MHz (undervoltage) |
| `--hwdec=v4l2m2m-copy` | 1080p | 266 | 59 % | throttled |
| `--hwdec=v4l2m2m` | 1080p | 209 | 52 % | throttled |
| `--hwdec=v4l2m2m-copy --vo=drm` | 1080p | 102 | 262 % | throttled; `--vo=drm` is worse |
| **`--hwdec=v4l2m2m --profile=fast`** | 1080p | **1** | **41–45 %** | not throttled; repeated twice |
| `--hwdec=v4l2m2m --profile=fast` | 720p | 1 | 37 % | |
| `--hwdec=v4l2m2m-copy --profile=fast` | 1080p | 1 | 81 % | |
| `--hwdec=no --profile=fast` | 1080p | 1 | 95 % | software works too, but costs 2× CPU |
| `--profile=fast --audio-file=….mp3` | CDG | 305 | 48 % | see CDG note |

A/V sync (`avsync`) stayed below 0.1 ms for MP4 and 5.8 ms for CDG.

**Working command line (MP4):**

```
mpv --vo=gpu --gpu-context=drm --hwdec=v4l2m2m --profile=fast \
    --ao=alsa --audio-device=alsa/plughw:CARD=Headphones,DEV=0 FILE.mp4
```

**CDG+MP3:** `mpv … --audio-file=SONG.mp3 SONG.cdg` plays (libavformat's `cdg` demuxer,
300x216). The many "drops" are probably expected: CD+G is 300 packets/s, and anything above the
display's 60 Hz is dropped by the output. Still to check: does it look right, and can the CPU
cost be lowered (e.g. `--vf=fps=30`)?

Notes:
- `--profile=fast` matters more than the decoder: without it, scaling 1080p down to 1024x600 with
  the default high-quality shaders is too much for the Pi 4 GPU.
- `--hwdec=auto` does not try the Pi's decoder; it must be set explicitly to `v4l2m2m`.
- mpv logs "Can't open TTY for VT control" when started over SSH. Harmless here; under systemd
  it should get its own VT (milestone 5).
- YouTube often serves VP9 or AV1, which the Pi 4 can only decode in software. The downloader
  (milestone 3) should prefer H.264 (`-S vcodec:h264`) at ≤1080p.

## Real songs (owner watching and listening)

| File | Settings | Drops | mpv CPU | A/V sync | Throttled? |
|---|---|---|---|---|---|
| a-ha – Take On Me (H.264 640x360, 25 fps) | `--hwdec=v4l2m2m --profile=fast` | 1 | 23 % | 0.02 ms | no |
| ABBA – Fernando (CDG+MP3) | `--profile=fast` | 1,498 | 88 % | 21 ms | **yes, 600 MHz** |
| ABBA – Fernando | `--profile=fast --vf=fps=30` (muted) | **0** | **44 %** | 0.05 ms | no |
| ABBA – Fernando | `--profile=fast --vf=fps=25` (muted) | 0 | 44 % | 0.07 ms | yes |
| ABBA – Fernando, 60 s with lyrics | `--profile=fast --vf=fps=30` | 1 | 38 % | 0.02 ms | **yes, 600 MHz** |

- 440 Hz tone at `--volume=30`: heard from the speaker.
- Owner's verdict on the 30 s runs of a-ha and ABBA at `--volume=50`: picture and sound good,
  but both ended before the lyrics started, so lyric timing was not judged then.
  The `fps=30` / `fps=25` runs were muted on purpose.
- ABBA with `--vf=fps=30`, 60 s at `--volume=50`, lyrics included: **owner says it looks good**
  (lyric highlighting in time with the singing). 1 drop, 38 % CPU, A/V sync 0.02 ms, even though
  the Pi was throttled to 600 MHz during this run.
- a-ha, 57 s at `--volume=50` with the MP4 command line: **owner confirms lyrics in sync.**
  1 drop, A/V sync 0.02 ms, hardware decoding (`v4l2m2m`). Stopped over the JSON IPC socket (`quit`).

**Working command line (CDG+MP3):**

```
mpv --vo=gpu --gpu-context=drm --profile=fast --vf=fps=30 \
    --ao=alsa --audio-device=alsa/plughw:CARD=Headphones,DEV=0 \
    --audio-file=SONG.mp3 SONG.cdg
```

## Power

- `vcgencmd get_throttled` went to **`0x50005`** (undervoltage and throttling **right now**) during
  the first tests, and the ARM clock dropped to 600 MHz. Later it read `0x50000` (only "has occurred")
  and 1500 MHz. **22 undervoltage events in 80 minutes**, including two during an idle first boot
  (11 s and 23 s) and two during `apt install`.
- So even without a desktop, the battery's 5 V / 2 A USB output (shared with the LCD) is not
  enough. A separate 12 V → 5.1 V converter (≥3 A) for the Pi is needed; see `docs/baseline.md`.
- Was the battery getting low by then? Unknown; recheck on a full battery or mains.

## Still to do

- [x] Sound from the jack, by ear.
- [x] Picture during MP4 and CDG playback.
- [x] One real CDG+MP3 and one real YouTube MP4.
- [x] Look at CDG with `--vf=fps=30` on screen, lyrics included.
- [x] a-ha (MP4) up to the lyrics.
- [ ] Power: separate 5.1 V / ≥3 A supply for the Pi, then repeat the tests with `get_throttled` = `0x0`.
- [ ] CDG+MP3 inside `.zip` (none in the collection, but the format is in scope).
