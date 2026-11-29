# Milestone 4 — Wi-Fi manager and hotspot fallback

Done 2026-11-29. Tested on the Pi (Wi-Fi + Ethernet for the dev connection, mains) by the
owner with a phone, and by Claude over Ethernet.

## Setup on the Pi (by hand; the provisioning script must repeat it)

- **polkit rule** `/etc/polkit-1/rules.d/50-lola-networkmanager.rules`: user `pi` may use all
  `org.freedesktop.NetworkManager.*` actions. Pi OS only allows that to active login sessions
  (`sudo`/`netdev` groups); lola runs as a service without one.

  ```js
  polkit.addRule(function(action, subject) {
      if (action.id.indexOf("org.freedesktop.NetworkManager.") == 0 && subject.user == "pi") {
          return polkit.Result.YES;
      }
  });
  ```
- `dnsmasq-base` is installed by default (NetworkManager's shared mode needs it).
- Pi OS Lite boots with the Wi-Fi radio soft-blocked and has no `rfkill` binary; lola runs
  `nmcli radio wifi on` at start.

## What lola does

- **Status**: mode (client / hotspot / disconnected), SSID, signal; polled every 5 s.
- **Scan, connect (with password), forget, hotspot on/off** from the web page, live, no restart.
  Connect uses `nmcli device wifi connect`; the password goes to NetworkManager and is not logged.
- **Hotspot** profile `lola-hotspot`, recreated at every start: SSID `lola`, WPA2 (RSN/CCMP),
  2.4 GHz channel 6, `ipv4.method shared` → lola at `10.42.0.1`. The password is generated once
  (10 characters without look-alikes) and kept in `~/.local/state/lola/hotspot-password` (0600),
  so phones that joined once can come back.
- **Watchdog**: no saved network at all → hotspot at once; saved networks but none connected
  for 60 s (`--hotspot-after`) → hotspot. It scans right before starting the hotspot, because
  the radio cannot scan in hotspot mode, so the page can offer the venue's Wi-Fi. A hotspot the
  user switched on is left alone.
- **Leaving the hotspot**: scan, then `nmcli connection up` the strongest saved network in range.
  (`nmcli device connect` picked the hotspot profile again, which is always "available".)
- **Idle screen in hotspot mode**: two QR codes, "1. Join the Wi-Fi" (`WIFI:T:WPA;S:…;P:…;;`)
  with SSID and password as text, and "2. Open lola".
- **Address on the idle screen**: the Wi-Fi address; while Wi-Fi switches and has none, the last
  Wi-Fi address stays (never the Ethernet address, which guests can't reach). Checked every
  0.5 s; the screen is redrawn only on change.
- Wi-Fi management is off when `wlan0` (`--wifi-iface`) doesn't exist, e.g. on the dev laptop.

## Results on the Pi

| Test | Result |
|---|---|
| Hotspot by hand with nmcli | up in 4 s at 10.42.0.1; back to client in 7 s |
| Hotspot on/off from the page (owner) | works; phone joins via the Wi-Fi QR, page via the second QR |
| Wi-Fi dropped (`nmcli device disconnect`), saved network exists | hotspot after 68 s (60 s + start) |
| Leave hotspot → strongest saved network | 5 s |
| "Forget" the only saved network | hotspot within ~5 s |
| Setup flow: on the hotspot, choose home network, enter password, join | back on the home network in 7 s |

Bugs found and fixed during the tests: 202 responses without a body broke the page ("Failed
to execute 'json'"); leaving the hotspot re-activated the hotspot; the Connect button did not
open the password field; the idle screen showed the Ethernet address during switches and lagged
10–13 s behind.

## Open

- Booting with no known network → hotspot: same watchdog path, but needs lola started at boot
  (milestone 5) to test end to end.
- No admin protection: anyone on the network can change Wi-Fi settings (like the rest of the page).
- Web page layout: separate tabs (e.g. Wi-Fi apart from the song search), in the usability round.
