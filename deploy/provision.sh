#!/bin/bash
# Sets up (or updates) a Pi as a lola appliance, from the dev laptop over SSH.
#
#   deploy/provision.sh pi@192.168.0.100              # system setup, keep the installed lola
#   deploy/provision.sh pi@192.168.0.100 path/to/lola # also install this lola binary
#
# Needs SSH access as pi. The first run on a fresh Pi asks for pi's sudo password once;
# afterwards sudo works without one. Idempotent: run it again at any time.
# lola restarts only if its binary or unit changed (or it wasn't running).
set -euo pipefail

host=${1:?usage: deploy/provision.sh <user@pi> [lola-binary]}
bin=${2:-}
here=$(cd "$(dirname "$0")" && pwd)

files=("$here/setup-pi.sh" "$here/lola.service")
env="LOLA_UNIT=/tmp/lola.service"
if [ -n "$bin" ]; then
  [ -f "$bin" ] || { echo "no such file: $bin"; exit 1; }
  file "$bin" | grep -q "ARM aarch64" || { echo "$bin is not an aarch64 binary"; exit 1; }
  cp "$bin" /tmp/lola-new.$$
  files+=("/tmp/lola-new.$$")
  env="$env LOLA_BIN=/tmp/lola-new"
fi

echo "copying to $host ..."
scp -q "${files[@]}" "$host:/tmp/"
[ -n "$bin" ] && { ssh "$host" "mv /tmp/lola-new.$$ /tmp/lola-new"; rm -f "/tmp/lola-new.$$"; }
# -t: a terminal, so sudo can ask for the password on the very first run.
ssh -t "$host" "sudo $env bash /tmp/setup-pi.sh; rc=\$?; rm -f /tmp/setup-pi.sh; exit \$rc"
