# The songs stick

Songs live on a USB stick, never on the SD card (CLAUDE.md). Set up 2026-11-29.

## The stick

SanDisk 3.2 Gen 1, 128 GB (114.6 GiB), in a blue USB 3 port (5000 Mbit/s).

## Preparing a stick (once, by hand; erases it)

Identify the stick first: compare `lsblk -o NAME,SIZE,TRAN,MODEL` before and after plugging it in.
Then, with `/dev/sdX` the stick (not `mmcblk0`, the SD card):

```
sudo wipefs -a /dev/sdX
echo ",,L" | sudo sfdisk --label gpt /dev/sdX      # one Linux partition (",,L", not "type=83" with GPT)
sudo mkfs.ext4 -L lola-songs -m 0 /dev/sdX1        # the label is what provisioning looks for
```

`-m 0`: no space reserved for root; it is a data disk.

## Mounting (provisioning does this)

`deploy/setup-pi.sh` finds the partition labelled `lola-songs` and adds to `/etc/fstab`:

```
UUID=<uuid> /srv/songs ext4 defaults,noatime,nofail,x-systemd.device-timeout=10s 0 2
```

- By UUID, so the path never drifts; no automounter (udisks2 is off).
- `nofail`: the Pi boots without the stick; `lola.service` waits for `srv-songs.mount` up to the
  10 s device timeout, then starts with an empty library.
- Songs that were in a plain `/srv/songs` on the SD card are moved aside to
  `/srv/songs.on-sd-card.<date>`, never deleted.
- The step never formats.

Measured at boot: stick mounted at 10.3 s, lola started at 17.5 s (kernel time).

## lost+found

ext4 creates a root-only `lost+found` folder. lola's library scan skips it (and any unreadable
folder) instead of failing; before that fix lola refused to start on the stick.

## Copying the collection

From the machine that has the songs (pikaraoke's folder, flat, `Title---<id>.ext`):

```
rsync -av --progress --exclude '*.part' --exclude 'dont_sing_this' <song-folder>/ pi@<pi>:/srv/songs/
```

Then "Rescan songs" in the Setup tab (admin), or restart lola.
