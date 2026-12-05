# Acceptance checks

From CLAUDE.md, done by the owner, independent of the developer.

## 1. Ten cold boots in a row

Each boot must reach the QR code on the screen; zero failed starts.

**Result 2026-11-29: 5 of 5 cold boots reached the QR code, no failed start.** The owner
accepted 5 boots instead of 10 as sufficient, given how consistent they were.

Procedure, per boot:
1. Power off at the source (unplug), wait ~10 s.
2. Plug in and start the stopwatch.
3. Stop at the **QR code on the screen**. Note anything unusual (text, flicker, a black screen
   that stays, a restart).
4. Optional: when "YouTube OK" appears at the bottom, note that time too.
5. Wait until the QR code is there before the next power-off (at least ~60 s).

Conditions: mains via the battery (the Pi is always on the battery's 5 V output), Wi-Fi with
Ethernet also plugged in, LCD, 2026-11-29, lola from milestone 5.

| # | QR code (stopwatch) | YouTube OK (stopwatch) | Notes |
|---|---|---|---|
| 1 | 35 s | 65 s | |
| 2 | 35 s | 55 s | |
| 3 | 35 s | 55 s | |
| 4 | 35 s | 55 s | |
| 5 | 35 s | 60 s | |

The Pi's journal was in RAM only (Pi OS trixie default), so only boot 5 could be read
afterwards (times from kernel start): lola started 12.7 s (system ready 13.5 s), mpv and QR 16.3 s,
Wi-Fi connected 21.2 s, YouTube check OK 42.6 s on the first attempt. One lola start, no warnings
or errors; 5 undervoltage events (known power issue). The stopwatch adds firmware and display
start-up before the kernel.

Old setup for comparison (milestone 0): QR/dolphin at 4:30, music and video at 6:10.

## 2. Two-hour session

`vcgencmd get_throttled` must read `0x0` after 2 hours of playing. Blocked until the Pi has its
own 5 V supply (it reads `0x50005` on the battery's 2 A USB output).

## 3. Automated smoke test

Done: `tests/smoke.rs` (queue over HTTP, playback advancing on mpv's socket), runs in CI.

## 4. Nightly YouTube check

Dropped 2026-12-05 (owner's decision): from 29 Nov to 4 Dec every scheduled run was bot-blocked by
YouTube on GitHub's runner ("inconclusive"), and GitHub skipped or shifted several nights. It never
gave information. The Pi's own check at every boot (idle screen: "YouTube OK / broken") remains.

## 5. Sync and sound from the jack

By ear. Done for the test songs in milestone 1 (owner: lyrics in sync).
