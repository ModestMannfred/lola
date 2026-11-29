# Web page: layout and lockout

Usability round after milestone 4, 2026-11-29. Tested on the Pi by the owner.

## Layout

- **Top (always visible):** now playing (title, singer, time, progress), Pause/Skip, volume.
- **Tabs at the bottom:** Songs · Queue (badge: waiting songs + running downloads) · Setup.
  The page remembers the last tab and the Library/YouTube choice.
- **Songs:** "Singing as" name, Library/YouTube switch, search. An empty library search shows
  "Type to search N songs" instead of a list. A YouTube search first shows matching songs
  **from the library** ("In your library"), then the YouTube results, with videos that are
  already downloaded moved to the top.
- **Queue:** running downloads with progress, then the queue.
- **Setup:** invite QR; Admin box; for the admin: Wi-Fi, YouTube status/update, rescan.

## Lockout (against party sabotage)

Owner's choice: "Strict".

| Action | Guest | Admin |
|---|---|---|
| Search, add songs, download from YouTube | ✓ | ✓ |
| Skip, pause the current song | only their own song, with confirmation | ✓, with confirmation |
| Remove from queue | only their own entries, with confirmation | ✓ |
| Volume | ✗ | ✓ |
| Wi-Fi, hotspot, YouTube update/check, rescan | ✗ | ✓ |
| See Wi-Fi details (saved networks, hotspot password) | ✗ | ✓ |

How it works (`src/auth.rs`):
- Every browser gets a random anonymous id in an HttpOnly cookie (`lola_client`) on its first
  request. Queue entries and downloads remember the id of the phone that added them. Ids are
  never sent back; `/api/state` only says `"mine": true/false` per entry.
- The admin unlocks a phone once with a PIN (Setup tab) and gets a random token in a second
  cookie (`lola_admin`). Tokens survive restarts (`<state-dir>/admin-tokens`).
- The PIN (6 digits) is generated at the first start into `<state-dir>/admin-pin` (0600) and can
  be changed on the page (4–8 digits). 5 wrong PINs within a minute block further tries for
  that minute.
- Requests from the Pi itself (localhost) are admin (`--localhost-admin`, default true), for
  maintenance over SSH.
- Limits: protects against guests, not against someone sniffing the Wi-Fi (plain HTTP).

Read the PIN: `ssh pi@<pi> cat ~/.local/state/lola/admin-pin`.

## Tests

- Unit: PIN login, lockout after wrong PINs, tokens surviving a restart, PIN change, cookies.
- `tests/smoke.rs::guests_cannot_sabotage`: two phones (cookie jars); the second one can't skip,
  pause, remove the first one's song, or touch volume, Wi-Fi, updates, rescan; client ids never
  appear in responses; a wrong PIN is refused; the right PIN unlocks everything; logout locks again.
