# Milestone 0 — baseline of the old pikaraoke setup

Measured 2026-11-28 on the old SD card. Read-only: nothing on the card was changed
(apart from stopping one of our own stuck `journalctl` reads).

## Conditions

- Power: **mains supply** on the shared power bus, battery switched off, for boots A and B.
  Boot C ran on battery only (the normal party setup); see "Battery run".
- Network: Wi-Fi, `192.168.0.83` (Ethernet unplugged).
- Two boots happened in this session:
  - **Boot A** (timed): cold boot by unplugging power. Crashed hard about 5 min in,
    right when the sound was switched on.
  - **Boot B**: automatic restart after that crash. All `systemd-analyze` numbers below
    are from boot B. Not a clean cold boot, but power was cut and restored, so it
    went through the full boot sequence.

## Stopwatch (boot A, from power-on, by the owner)

| Event | Time |
|---|---|
| Raspberry Pi splash screen disappears | 1:00 |
| Mouse cursor appears | 1:40 |
| Desktop appears | 1:50 |
| First pikaraoke attempt (white browser screen) | 4:00 |
| pikaraoke splash (dolphin) shown | 4:30 |
| Background music and wave video running | not measured, later than 4:30 |

Then the system crashed when the sound was switched on and restarted by itself.

## Battery run (boot C, cold boot on battery only, Wi-Fi)

Stopwatch from power-on, by the owner:

| Event | Time |
|---|---|
| Splash screen disappears | 1:00–1:10 |
| Desktop appears | 1:50 |
| First pikaraoke attempt (white screen) | 4:00 |
| Dolphin shown | 4:20 |
| Background video running | 5:50 |
| **Background music running (ready)** | **6:10** |
| Music and video stutter | 6:30, again at 7:45 |

Measured on the Pi:

- `systemd-analyze`: 7.4 s kernel + 58.9 s userspace = **66.3 s** (boot B on mains: 50.0 s).
- `get_throttled` = `0x50000`, the same as on mains.
- **4 undervoltage events**: at 24 s (6 s long), 42 s (14 s), 218 s (6 s) and 230 s (6 s).
  The last two fall in the window where Chromium and pikaraoke were starting.
- pikaraoke start loop: killed and restarted **twice** again; the third attempt succeeded
  (the splash registered at 16:56:03, about 4 min after boot).
- The PipeWire xrun (audio dropout) at **380 s** matches the stutter at 6:30. **No undervoltage
  event at that time**, so that stutter came from load (swap and iowait), not from power.
  After 7 min: swap 195 of 200 MB used, load average 3.7–4.0. Our SSH measurements were
  running around 7:00–7:45 and added some load of their own.

**Mains vs battery: no meaningful difference.** Both undervolt during boot and Chromium startup
(mains 2 events, battery 4), and both show `0x50000`. The weak point is the shared 5 V bus or
its converter and wiring under load, not the source feeding it.

## Hardware and OS

| Item | Value |
|---|---|
| Board | Raspberry Pi 4 Model B **Rev 1.1, 1 GB RAM** (907 MiB usable) |
| OS | Raspbian 12 (bookworm), **32-bit userland with 64-bit kernel** `6.6.51+rpt-rpi-v8`, full desktop (labwc, Wayland) |
| Hostname | `karaokemachine` |
| SD card | "NCard", manfid `0x89`, oemid `0x0303`, date 01/2010; 29.1 GiB; no-name card |
| Root fs | ext4, 29 G, **27 G used, 646 M free (98 %)** |
| Swap | dphys-swapfile, 200 MB on the SD card, **196 of 200 MB in use** 7 min after boot |
| Temperature | 45–47 °C (no thermal issue) |

## Power

- `vcgencmd get_throttled` = **`0x50000`** in boot B, meaning undervoltage **has occurred** (bit 16)
  and throttling **has occurred** (bit 18) since boot, but neither was active at that moment.
- Kernel `Undervoltage detected!` in boot B at 28 s (during boot) and at 349 s
  (while the desktop and Chromium were loading), each lasting 4–6 s.
- Undervoltage events per recorded boot (persistent journal):

  | Boot | Undervoltage events | Note |
  |---|---|---|
  | −4 (ended 2026-11-02) | 33 | power source unknown |
  | −3 (ended 2026-11-21) | 4 | power source unknown |
  | −2 (ended 2026-11-28 16:17, ~1 h up) | 27 | session before the test; power source unknown |
  | −1 = boot A (crashed) | 0 logged | log ends abruptly at 227 s with no shutdown messages; the last seconds before the crash were probably never written |
  | 0 = boot B | 2 | mains |

- **Undervoltage happens on mains too**, not only on battery. The crash came when the sound
  was switched on. If the amplifier is on the same 5 V bus, its inrush current is the
  prime suspect for a brownout. Not proven: the crash's own log is missing.

## Boot timing (boot B)

`systemd-analyze`: **8.0 s kernel + 42.0 s userspace = 50.0 s** to `graphical.target`.
The rest of the ~4.5 min until the splash screen is the desktop session, Chromium and
pikaraoke, after systemd reports "finished".

Critical chain highlights: `dbus` 5.4 s → `NetworkManager` 6.2 s →
`NetworkManager-wait-online` 9.9 s → `rc-local`.

Top of `systemd-analyze blame` (much of it runs in parallel):

```
17.922s e2scrub_reap.service
11.501s dev-mmcblk0p2.device
11.363s udisks2.service
 9.877s ModemManager.service
 9.854s NetworkManager-wait-online.service
 9.053s systemd-journal-flush.service
 8.690s upower.service
 7.362s rpi-eeprom-update.service
 7.245s cups.service
 6.600s accounts-daemon.service
```

Several of these aren't needed on a karaoke appliance: ModemManager, cups (printing),
udisks2 (automount), bluetooth, colord, PackageKit (refreshes package lists at
every login, 30 s of disk and network work in boot A).

## How pikaraoke starts

- Desktop autostart `~/.config/autostart/pikaraoke.desktop` → `/usr/local/bin/start-pikaraoke.sh`
  (systemd shows it as the generated `app-pikaraoke@autostart.service`).
- pikaraoke **1.23.0**, installed with pip as user `pi` (`~/.local/bin/pikaraoke`); it starts
  Chromium in kiosk mode on `http://<ip>:5555/splash`.
- yt-dlp **2026.11.23** via pip, plus `yt-dlp-ejs` 0.8.0; Node.js at `/usr/bin/node`.
- Also installed: RaspiWiFi (`/usr/lib/raspiwifi/configuration_app/app.py`) for AP-mode setup.
- `start-pikaraoke.sh` is a restart loop: start pikaraoke, wait **60 s**, and if the log
  doesn't contain "Master splash screens assigned", **kill pikaraoke and Chromium and start over**.
  In boot B the first two attempts were killed at 60 s each (16:27:04, 16:28:05). Chromium
  needed ~47 s just to register the splash screen. Only the third attempt survived (16:30:15).
  On a slow, swapping machine this loop throws away work it was about to finish.
  This matches the "white screen first, then it loads" seen on the stopwatch.

## Load right after boot (boot B, ~6 min up)

- Load average 8.8–9.4, **52 % iowait**, swap full: the 1 GB board was swapping to the SD card.
- Biggest memory users: several Chromium processes (~70 MB resident each for the main ones),
  pikaraoke, desktop (pcmanfm, wf-panel-pi, labwc), PipeWire.
- PipeWire logged audio buffer underruns (xruns) on the headphone output during that time.

## Songs

- Location: `/home/pi/pikaraoke-songs`, flat (no subfolders), **19 GB**, 5,955 files.
- **3,178 songs** (pikaraoke's scan agrees):

  | Type | Count |
  |---|---|
  | CDG + MP3 pairs | 2,775 |
  | MP4 (YouTube downloads) | 403 |
  | `.zip` | 0 |
  | WebM | 0 |

- 404 files use the `Title---<videoid>.ext` convention (the MP4s plus one leftover).
- Leftovers not to import: one unfinished download
  (`…Birdhouse In Your Soul…---HuA4-D9S3Gw.mp4.part`) and a file named `dont_sing_this`.
- USB stick sizing: 19 GB now → a **128 GB** stick is ordered.

## Conclusions for lola

1. **Power is a real problem, on mains and on battery alike.** The 5 V bus dips whenever the Pi
   is under load. The fix is in hardware: the converter, the wiring, and whether the amplifier shares
   the Pi's 5 V supply. A lighter software stack reduces peak load but won't cure brownouts.
2. **1 GB RAM rules out a desktop plus browser.** Most of the 4.5 min is the desktop and
   Chromium swapping on an SD card. mpv with no desktop (milestone 1) addresses exactly this.
3. **The old SD card is a no-name card and 98 % full.** Both slow it down; the new card
   (SanDisk Extreme PLUS, songs on USB) fixes both.
4. **The pikaraoke retry loop makes slow starts slower.** lola needs a supervisor that waits for
   a readiness signal (systemd `Restart=on-failure`), not a fixed 60 s timeout.
5. Systemd itself takes ~50 s; trimming unneeded services (ModemManager, cups, udisks2,
   bluetooth, PackageKit, `NetworkManager-wait-online` if nothing needs it) should cut that a lot.

## Open

- Power wiring (from the owner): mains adapter → 12 V → battery and amplifier. Battery
  **TalentCell YB1208300-USB**, USB output **5 V / 2 A max**, feeds the Pi and an LCD display.
  So the Pi always runs from the battery's 5 V USB output, whether mains is plugged in or not.
  This explains why mains and battery behave the same. The Pi 4 is specified for 5.1 V / 3 A,
  and here it shares 2 A with the display. Whether a lighter software stack keeps it
  within budget will show in milestone 1 (`get_throttled` must read `0x0`).
- Measure the full "ready" time on mains (on battery it was 6:10).
- SD card health: no I/O errors in `dmesg`. The card is a no-name card, so no deeper check
  was done; it is being replaced anyway.

Raw command output was saved during the session (not committed).
