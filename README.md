# lola

A headless karaoke machine for the Raspberry Pi 4: one Rust binary that plays songs
with mpv straight to the screen (no desktop) and serves a web page for the queue.

Inspired by [pikaraoke](https://github.com/vicwomg/pikaraoke) by vicwomg. lola is a
separate rewrite and shares no code with it; it keeps pikaraoke's file naming
(`Title---<videoid>.ext`) so an existing song collection works unchanged.

## Songs

`/srv/songs` (any depth):
- `.mp4`, `.webm`, `.mkv`
- `Name.cdg` + `Name.mp3`
- `Name.zip` containing one `.cdg` and one `.mp3`

## Install on a Pi

Flash Raspberry Pi OS Lite 64-bit (trixie) with Raspberry Pi Imager (hostname `lola`, user `pi`,
SSH on), add your SSH key with `ssh-copy-id`, then from the laptop:

```
deploy/provision.sh pi@<pi-address> path/to/lola     # binary from a release or your own build
```

The script is idempotent; run it again for updates. lola then starts at boot and serves
`http://<pi-address>/`. Details: `docs/milestone5.md`.

## Run by hand

On the Pi (defaults are the Pi 4 settings: DRM output, hardware decoding, headphone jack):

```
lola --songs /srv/songs --port 8080
```

On a laptop, without picture and sound:

```
cargo run -- --songs ./some-songs --mpv-output="--vo=null --ao=null"
```

Then open `http://<address>:8080/`. `lola --help` lists all options.

## Build and test

```
cargo test                      # needs mpv on PATH for tests/smoke.rs
cargo zigbuild --release --target aarch64-unknown-linux-gnu.2.36
```
