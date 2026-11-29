#!/usr/bin/env python3
"""Read-only audit of a karaoke song folder: duplicates, broken pairs, suspicious files.

Usage: song_audit.py <songs-dir> [--probe]   (--probe: read durations with ffprobe; slower)
Prints a Markdown report. Deletes nothing.
"""
import collections
import hashlib
import json
import os
import re
import subprocess
import sys

VIDEO = {".mp4", ".webm", ".mkv"}
YT_ID = re.compile(r"---([A-Za-z0-9_-]{11})$")
JUNK = re.compile(r"\b(\d+ ?hz|pure tone|\d+ ?hr|hours?|full album|8d audio|reaction|tutorial)\b", re.I)
WITH_VOCALS = re.compile(r"\b(lyrics?|lyric video|official (music )?video|official audio|live)\b", re.I)
KARAOKE = re.compile(r"karaoke|instrumental|sing ?king|karafun|zoom|sing ?along|backing track|"
                     r"no (lead )?vocal|piano karaoke|stingray|party tyme|songjam", re.I)

root = sys.argv[1]
probe = "--probe" in sys.argv

files = []
for dirpath, dirs, names in os.walk(root):
    dirs[:] = [d for d in dirs if not d.startswith(".") and d not in ("lost+found", "_test")]
    for n in names:
        if n.startswith("."):
            continue
        p = os.path.join(dirpath, n)
        try:
            files.append((p, os.path.getsize(p)))
        except OSError:
            pass

def rel(p):
    return os.path.relpath(p, root)

def stem_ext(p):
    s, e = os.path.splitext(os.path.basename(p))
    return s, e.lower()

def title_of(stem):
    m = YT_ID.search(stem)
    return stem[: m.start()] if m and stem[: m.start()].strip() else stem

def norm(t):
    t = t.lower()
    t = re.sub(r"\((?:[^)]*)\)|\[(?:[^]]*)\]", " ", t)          # drop (Karaoke Version) etc.
    t = re.sub(r"\b(karaoke|version|instrumental|lyrics?|with|official|hd|hq|in the style of)\b", " ", t)
    t = re.sub(r"[^a-z0-9]+", " ", t)
    return " ".join(sorted(set(t.split())))                      # word set: order-insensitive

by_stem = collections.defaultdict(dict)
for p, size in files:
    s, e = stem_ext(p)
    by_stem[os.path.join(os.path.dirname(p), s)][e] = (p, size)

songs = []          # (kind, main path, size, title)
orphans, other, empty = [], [], []
for key, exts in by_stem.items():
    stem = os.path.basename(key)
    for e, (p, size) in exts.items():
        if size == 0:
            empty.append(p)
    if ".cdg" in exts and ".mp3" in exts:
        songs.append(("cdg", exts[".cdg"][0], exts[".cdg"][1] + exts[".mp3"][1], title_of(stem)))
    elif ".cdg" in exts:
        orphans.append((exts[".cdg"][0], "CDG without MP3"))
    elif ".mp3" in exts and not any(e in VIDEO for e in exts):
        orphans.append((exts[".mp3"][0], "MP3 without CDG"))
    for e, (p, size) in exts.items():
        if e in VIDEO:
            songs.append(("video", p, size, title_of(stem)))
        elif e == ".zip":
            songs.append(("zip", p, size, title_of(stem)))
        elif e not in (".cdg", ".mp3"):
            other.append((p, e or "(no extension)"))

# 1. Exact duplicates per song: same main file content (the .cdg for pairs, which identifies
#    the karaoke track; the .mp3 is checked too). Hash only files whose size occurs twice.
size_count = collections.Counter(size for p, size in files)
def digest(p):
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()
def song_key(kind, p):
    paths = [p] + ([os.path.splitext(p)[0] + ".mp3"] if kind == "cdg" else [])
    if any(size_count[os.path.getsize(x)] < 2 for x in paths):
        return None
    return tuple(digest(x) for x in paths)
groups = collections.defaultdict(list)
for kind, p, size, t in songs:
    k = song_key(kind, p)
    if k:
        groups[(kind, k)].append(p)
exact = [g for g in groups.values() if len(g) > 1]
in_exact = {p for g in exact for p in g}

# 2. Same YouTube id under different names.
by_id = collections.defaultdict(list)
for kind, p, size, t in songs:
    m = YT_ID.search(stem_ext(p)[0])
    if m:
        by_id[m.group(1)].append(p)
same_id = [ps for ps in by_id.values() if len(ps) > 1]

# 3. Same song (normalized title) more than once.
by_norm = collections.defaultdict(list)
for kind, p, size, t in songs:
    k = norm(t)
    if k:
        by_norm[k].append((kind, p, size))
versions = sorted([v for v in by_norm.values()
                   if len(v) > 1 and not all(p in in_exact for _, p, _ in v)],
                  key=lambda v: rel(v[0][1]).lower())

# 4. Names: probably junk, or a version that may have the original vocals.
suspicious, vocals = [], []
for kind, p, size, t in songs:
    if kind != "video":
        continue
    if JUNK.search(t):
        suspicious.append((p, "not a song by its name"))
    elif WITH_VOCALS.search(t) and not KARAOKE.search(t):
        vocals.append((p, "lyric/official video: may have the original vocals"))

# 5. Durations (optional).
durations = {}
if probe:
    for kind, p, size, t in songs:
        target = p if kind != "cdg" else os.path.splitext(p)[0] + ".mp3"
        if kind == "zip":
            continue
        try:
            out = subprocess.run(["ffprobe", "-v", "error", "-show_entries", "format=duration",
                                  "-of", "json", target], capture_output=True, text=True, timeout=30)
            durations[p] = float(json.loads(out.stdout)["format"]["duration"])
        except Exception:
            durations[p] = None
    for p, d in durations.items():
        if d is None:
            suspicious.append((p, "unreadable (ffprobe failed)"))
        elif d > 12 * 60:
            suspicious.append((p, f"very long: {d/60:.0f} min"))
        elif d < 60:
            suspicious.append((p, f"very short: {d:.0f} s"))

def mb(n):
    return f"{n/1e6:.1f} MB"

kinds = collections.Counter(k for k, *_ in songs)
total = sum(s for _, s in files)
print(f"# Song audit\n\n{len(files)} files, {total/1e9:.1f} GB; songs: "
      f"{kinds['cdg']} CD+G pairs, {kinds['video']} videos, {kinds['zip']} zips\n")

def section(title, rows):
    print(f"## {title} ({len(rows)})\n")
    if not rows:
        print("None.\n")
    for r in rows:
        print(r)
    print()

section("1. Exact duplicates (identical content; keep one, delete the others)",
        ["- " + " = ".join(f"`{rel(p)}`" for p in sorted(g, key=lambda x: ("'" not in x, x)))
         + (" (CD+G pair)" if g[0].endswith(".cdg") else "") for g in exact])
section("2. Same YouTube video under different names (keep one)",
        ["- " + " / ".join(f"`{rel(p)}`" for p in g) for g in same_id])
section("3. Same song more than once (look, maybe keep the best version)",
        ["- " + " / ".join(f"`{rel(p)}` ({k}, {mb(s)}"
                           + (f", {durations[p]/60:.1f} min" if durations.get(p) else "") + ")"
                           for k, p, s in v) for v in versions])
section("4. Incomplete pairs (not playable)", [f"- `{rel(p)}`: {why}" for p, why in orphans])
section("5. Probably junk (look, then delete)", [f"- `{rel(p)}`: {why}" for p, why in sorted(suspicious)])
section("5b. Lyric or official videos (listen and decide; may still be usable)",
        [f"- `{rel(p)}`" for p, why in sorted(vocals)])
section("6. Other files (not songs)", [f"- `{rel(p)}` ({e})" for p, e in sorted(other)])
section("7. Empty files", [f"- `{rel(p)}`" for p in sorted(empty)])
