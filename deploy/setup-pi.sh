#!/bin/bash
# Runs ON the Pi as root (started by provision.sh). Idempotent: safe to run again at any time.
# Sets up a freshly flashed Raspberry Pi OS Lite 64-bit (trixie) as a lola appliance.
#
#   LOLA_BIN=/tmp/lola-new   new lola binary to install (optional)
#   LOLA_UNIT=/tmp/lola.service
#
# Never touches lola's state (~pi/.local/state/lola: hotspot password, admin PIN) or the songs.
set -euo pipefail

USER_NAME=pi
OPT=/opt/lola
SONGS=/srv/songs

step() { printf '\n== %s\n' "$*"; }
changed() { printf '   changed: %s\n' "$*"; }
ok() { printf '   ok: %s\n' "$*"; }

[ "$(id -u)" = 0 ] || { echo "run as root"; exit 1; }
id "$USER_NAME" >/dev/null 2>&1 || { echo "user $USER_NAME missing"; exit 1; }
[ "$(dpkg --print-architecture)" = arm64 ] || { echo "expected arm64 (Pi OS Lite 64-bit)"; exit 1; }
. /etc/os-release
[ "${VERSION_CODENAME:-}" = trixie ] || echo "warning: tested on trixie, this is ${VERSION_CODENAME:-unknown}"

step "sudo without password for $USER_NAME"
f=/etc/sudoers.d/010_pi-nopasswd
want="$USER_NAME ALL=(ALL) NOPASSWD: ALL"
if [ "$(cat "$f" 2>/dev/null)" != "$want" ]; then
  tmp=$(mktemp); echo "$want" > "$tmp"
  visudo -cf "$tmp" >/dev/null && install -m 440 "$tmp" "$f" && changed "$f"
  rm -f "$tmp"
else ok "$f"; fi

step "packages"
missing=()
for p in mpv ffmpeg curl; do dpkg -s "$p" >/dev/null 2>&1 || missing+=("$p"); done
if [ ${#missing[@]} -gt 0 ]; then
  apt-get update -q
  DEBIAN_FRONTEND=noninteractive apt-get install -y -q "${missing[@]}"
  changed "installed ${missing[*]}"
else ok "mpv ffmpeg curl"; fi

step "yt-dlp and Deno in $OPT (owned by $USER_NAME, so they can update themselves)"
install -d -o "$USER_NAME" -g "$USER_NAME" "$OPT"
if [ ! -x "$OPT/yt-dlp" ]; then
  curl -fsSL -o "$OPT/yt-dlp" https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux_aarch64
  chmod 755 "$OPT/yt-dlp"; changed "yt-dlp $("$OPT/yt-dlp" --version)"
else ok "yt-dlp $("$OPT/yt-dlp" --version)"; fi
if [ ! -x "$OPT/deno" ]; then
  tmp=$(mktemp -d)
  curl -fsSL -o "$tmp/deno.zip" https://github.com/denoland/deno/releases/latest/download/deno-aarch64-unknown-linux-gnu.zip
  python3 -m zipfile -e "$tmp/deno.zip" "$tmp/"
  install -m 755 "$tmp/deno" "$OPT/deno"; rm -rf "$tmp"
  changed "$("$OPT/deno" --version | head -1)"
else ok "$("$OPT/deno" --version | head -1)"; fi
chown "$USER_NAME:$USER_NAME" "$OPT/yt-dlp" "$OPT/deno"

step "songs: USB stick labelled lola-songs at $SONGS"
# The stick is formatted once by hand (ext4, label lola-songs; see docs/songs-stick.md).
# This step never formats. It mounts the stick by UUID with nofail, so the Pi boots without it.
dev=$(blkid -L lola-songs 2>/dev/null || true)
if [ -n "$dev" ]; then
  uuid=$(blkid -s UUID -o value "$dev")
  line="UUID=$uuid $SONGS ext4 defaults,noatime,nofail,x-systemd.device-timeout=10s 0 2"
  if ! grep -qF "$line" /etc/fstab; then
    sed -i "\|[[:space:]]$SONGS[[:space:]]|d" /etc/fstab   # replace an older entry for $SONGS
    printf '%s\n' "$line" >> /etc/fstab
    systemctl daemon-reload
    changed "/etc/fstab: $SONGS on $dev (UUID $uuid)"
  else ok "/etc/fstab entry for $dev"; fi
  if ! mountpoint -q "$SONGS"; then
    # Songs left in the plain directory on the SD card are kept aside, never deleted.
    if [ -d "$SONGS" ] && [ -n "$(ls -A "$SONGS" 2>/dev/null)" ]; then
      aside="$SONGS.on-sd-card.$(date +%Y%m%d-%H%M%S)"
      mv "$SONGS" "$aside"; changed "moved the SD card's songs aside to $aside"
    fi
    install -d "$SONGS"
    mount "$SONGS"; changed "mounted $SONGS"
  else ok "$SONGS mounted"; fi
  chown "$USER_NAME:$USER_NAME" "$SONGS"
elif mountpoint -q "$SONGS"; then ok "$SONGS is a mount"
elif [ -d "$SONGS" ]; then ok "$SONGS is a plain directory (no stick labelled lola-songs)"
else install -d -o "$USER_NAME" -g "$USER_NAME" "$SONGS"; changed "created $SONGS"; fi

step "NetworkManager permissions for lola (polkit)"
f=/etc/polkit-1/rules.d/50-lola-networkmanager.rules
rule='// lola (running as user pi, also as a service without a login session) manages Wi-Fi:
// scan, connect, forget, hotspot. Only NetworkManager actions are allowed.
polkit.addRule(function(action, subject) {
    if (action.id.indexOf("org.freedesktop.NetworkManager.") == 0 && subject.user == "pi") {
        return polkit.Result.YES;
    }
});'
if [ "$(cat "$f" 2>/dev/null)" != "$rule" ]; then
  printf '%s\n' "$rule" > "$f"; chmod 644 "$f"; changed "$f"
else ok "$f"; fi

step "boot: quiet console, no cursor"
f=/boot/firmware/cmdline.txt
line=$(head -1 "$f")
new=$line
for opt in quiet loglevel=3 vt.global_cursor_default=0 logo.nologo consoleblank=0; do
  case " $new " in *" $opt "*) ;; *) new="$new $opt" ;; esac
done
if [ "$new" != "$line" ]; then
  cp "$f" "$f.before-lola"
  printf '%s\n' "$new" > "$f"; changed "$f (backup: $f.before-lola)"
else ok "$f"; fi

step "boot: services an appliance doesn't need"
# cloud-init only applies Imager's first-boot settings; afterwards it costs ~3 s per boot.
if [ ! -e /etc/cloud/cloud-init.disabled ] && [ -d /etc/cloud ]; then
  touch /etc/cloud/cloud-init.disabled; changed "cloud-init disabled"
else ok "cloud-init"; fi
for u in bluetooth.service udisks2.service NetworkManager-wait-online.service \
         apt-daily.timer apt-daily-upgrade.timer; do
  if systemctl is-enabled "$u" >/dev/null 2>&1; then
    systemctl disable --now "$u" >/dev/null 2>&1 || true; changed "disabled $u"
  else ok "$u off"; fi
done

step "persistent system log (survives power-off; Pi OS keeps it in RAM only)"
# To read afterwards what happened before a crash or power loss: journalctl -b -1 -u lola
# Overrides /usr/lib/systemd/journald.conf.d/40-rpi-volatile-storage.conf (90 sorts later).
f=/etc/systemd/journald.conf.d/90-lola-persistent.conf
conf='[Journal]
Storage=persistent
SystemMaxUse=50M
SyncIntervalSec=30s'
if [ "$(cat "$f" 2>/dev/null)" != "$conf" ]; then
  install -d /etc/systemd/journald.conf.d
  printf '%s\n' "$conf" > "$f"; chmod 644 "$f"
  install -d -m 2755 -g systemd-journal /var/log/journal
  systemd-tmpfiles --create --prefix /var/log/journal >/dev/null 2>&1 || true
  systemctl restart systemd-journald
  journalctl --flush >/dev/null 2>&1 || true
  changed "$f"
else ok "$f"; fi

step "lola binary"
if [ -n "${LOLA_BIN:-}" ] && [ -f "$LOLA_BIN" ]; then
  install -m 755 "$LOLA_BIN" /usr/local/bin/lola; rm -f "$LOLA_BIN"
  changed "installed $(/usr/local/bin/lola --version)"
elif [ -x /usr/local/bin/lola ]; then ok "$(/usr/local/bin/lola --version)"
else echo "   missing: no /usr/local/bin/lola and no LOLA_BIN given"; fi

step "systemd unit"
restart=no
if [ -n "${LOLA_UNIT:-}" ] && [ -f "$LOLA_UNIT" ]; then
  if ! cmp -s "$LOLA_UNIT" /etc/systemd/system/lola.service; then
    install -m 644 "$LOLA_UNIT" /etc/systemd/system/lola.service
    systemctl daemon-reload; changed "lola.service"; restart=yes
  else ok "lola.service"; fi
  rm -f "$LOLA_UNIT"
fi
# A lola started by hand (development) would hold the screen and the mpv socket.
if pgrep -x lola >/dev/null && ! systemctl is-active -q lola; then
  pkill -x lola || true; sleep 1; changed "stopped a lola started by hand"
fi
if [ -x /usr/local/bin/lola ] && [ -f /etc/systemd/system/lola.service ]; then
  systemctl enable -q lola
  [ -n "${LOLA_BIN:-}" ] && restart=yes
  if [ "$restart" = yes ] || ! systemctl is-active -q lola; then
    systemctl restart lola; changed "lola (re)started"
  else ok "lola running"; fi
fi

step "done"
systemctl --no-pager --lines=0 status lola 2>/dev/null | head -3 || true
