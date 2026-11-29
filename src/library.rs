//! The song library: scans the songs directory and searches it.
//!
//! Supported songs:
//! - video files (`.mp4`, `.webm`, `.mkv`), e.g. YouTube downloads
//! - CD+G pairs: `Name.cdg` next to `Name.mp3`
//! - zipped CD+G pairs: `Name.zip` holding one `.cdg` and one `.mp3`
//!
//! Song ids are paths relative to the songs directory, so they stay stable across rescans.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Video,
    Cdg,
    Zip,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Song {
    /// Path relative to the songs directory (of the `.cdg` for CD+G pairs).
    pub id: String,
    pub title: String,
    pub kind: Kind,
    #[serde(skip)]
    pub path: PathBuf,
    /// The `.mp3` of a CD+G pair.
    #[serde(skip)]
    pub audio: Option<PathBuf>,
    /// YouTube video id from pikaraoke's `Title---<id>` naming, if any.
    #[serde(skip)]
    pub youtube_id: Option<String>,
    #[serde(skip)]
    search_key: String,
}

#[derive(Debug, Default)]
pub struct Library {
    songs: Vec<Song>,
    by_id: HashMap<String, usize>,
    by_youtube_id: HashMap<String, usize>,
}

const VIDEO_EXTS: &[&str] = &["mp4", "webm", "mkv"];

impl Library {
    pub fn scan(root: &Path) -> std::io::Result<Library> {
        let mut files = Vec::new();
        walk(root, &mut files)?;

        // Index mp3s by their path without extension, to pair them with .cdg files.
        let mp3s: HashMap<PathBuf, PathBuf> = files
            .iter()
            .filter(|p| ext_lower(p).as_deref() == Some("mp3"))
            .map(|p| (p.with_extension(""), p.clone()))
            .collect();

        let mut songs = Vec::new();
        for path in &files {
            let Some(ext) = ext_lower(path) else { continue };
            let (kind, audio) = match ext.as_str() {
                e if VIDEO_EXTS.contains(&e) => (Kind::Video, None),
                "cdg" => match mp3s.get(&path.with_extension("")) {
                    Some(mp3) => (Kind::Cdg, Some(mp3.clone())),
                    None => continue, // CD+G without audio is not playable
                },
                "zip" => (Kind::Zip, None),
                _ => continue,
            };
            let Ok(rel) = path.strip_prefix(root) else { continue };
            let Some(id) = rel.to_str() else { continue }; // skip non-UTF-8 names
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(id);
            let title = title_from_stem(stem);
            songs.push(Song {
                id: id.to_string(),
                search_key: normalize(&title),
                title,
                kind,
                path: path.clone(),
                audio,
                youtube_id: youtube_id_from_stem(stem).map(String::from),
            });
        }
        songs.sort_by(|a, b| a.search_key.cmp(&b.search_key).then(a.id.cmp(&b.id)));
        let by_id = songs.iter().enumerate().map(|(i, s)| (s.id.clone(), i)).collect();
        let by_youtube_id = songs
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.youtube_id.clone().map(|y| (y, i)))
            .collect();
        Ok(Library { songs, by_id, by_youtube_id })
    }

    pub fn len(&self) -> usize {
        self.songs.len()
    }

    pub fn get(&self, id: &str) -> Option<&Song> {
        self.by_id.get(id).map(|&i| &self.songs[i])
    }

    /// The song downloaded from this YouTube video, if it is in the library.
    pub fn by_youtube_id(&self, video_id: &str) -> Option<&Song> {
        self.by_youtube_id.get(video_id).map(|&i| &self.songs[i])
    }

    /// The song whose file is `path`.
    pub fn by_path(&self, path: &Path) -> Option<&Song> {
        self.songs.iter().find(|s| s.path == path)
    }

    /// Songs whose title contains every word of `query` (case-insensitive).
    /// An empty query returns the start of the alphabetical list.
    pub fn search(&self, query: &str, limit: usize) -> Vec<&Song> {
        let terms: Vec<String> = normalize(query).split_whitespace().map(String::from).collect();
        self.songs
            .iter()
            .filter(|s| terms.iter().all(|t| s.search_key.contains(t.as_str())))
            .take(limit)
            .collect()
    }
}

/// Collects files below `dir`. Only an unreadable top directory is an error; unreadable
/// subdirectories (e.g. ext4's root-only `lost+found`) and entries are skipped with a warning.
fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') || name == "lost+found" {
            continue;
        }
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            if let Err(e) = walk(&entry.path(), out) {
                tracing::warn!("skipping {}: {e}", entry.path().display());
            }
        } else if ft.is_file() {
            out.push(entry.path());
        }
    }
    Ok(())
}

fn ext_lower(p: &Path) -> Option<String> {
    p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase())
}

/// Display title from a file stem: drops pikaraoke's `---<YouTube id>` suffix and a leading
/// karaoke-disc code like `LEGBL001-03 - ` (disc and track number of a karaoke CD).
/// File names are never changed; this is only what people see and search.
pub fn title_from_stem(stem: &str) -> String {
    let title = match stem.rsplit_once("---") {
        Some((head, id)) if is_youtube_id(id) && !head.trim().is_empty() => head,
        _ => stem,
    };
    let title = title.trim();
    strip_disc_code(title).unwrap_or(title).to_string()
}

/// `LEGBL001-03 - Grease - Summer Nights` → `Grease - Summer Nights`. A code is 2–6 letters,
/// digits, `-` or `_`, more digits, then ` - `; anything else is left alone.
fn strip_disc_code(t: &str) -> Option<&str> {
    let (code, rest) = t.split_once(" - ")?;
    let letters = code.bytes().take_while(u8::is_ascii_alphabetic).count();
    let tail = &code[letters..];
    let (disc, track) = tail.split_once(['-', '_'])?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let rest = rest.trim();
    ((2..=6).contains(&letters) && digits(disc) && digits(track) && !rest.is_empty()).then_some(rest)
}

/// The `<id>` of a `Title---<id>` stem.
pub fn youtube_id_from_stem(stem: &str) -> Option<&str> {
    match stem.rsplit_once("---") {
        Some((head, id)) if is_youtube_id(id) && !head.trim().is_empty() => Some(id),
        _ => None,
    }
}

pub fn is_youtube_id(s: &str) -> bool {
    s.len() == 11 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn normalize(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles() {
        assert_eq!(
            title_from_stem("a-ha - Take On Me (Karaoke Version)---bC4ER15Hj10"),
            "a-ha - Take On Me (Karaoke Version)"
        );
        assert_eq!(title_from_stem("ABBA - Fernando"), "ABBA - Fernando");
        // "---" followed by something that is not an 11-char id stays
        assert_eq!(title_from_stem("A---B"), "A---B");
        assert_eq!(title_from_stem("---bC4ER15Hj10"), "---bC4ER15Hj10");
        // Karaoke-disc codes
        assert_eq!(title_from_stem("LEGBL001-03 - Grease - Summer Nights"), "Grease - Summer Nights");
        assert_eq!(title_from_stem("EKI11-07 - Gwen Stefani"), "Gwen Stefani");
        assert_eq!(title_from_stem("SF123_04 - Abba - Waterloo"), "Abba - Waterloo");
        // Not codes: left alone
        assert_eq!(title_from_stem("UB40 - Red Red Wine"), "UB40 - Red Red Wine");
        assert_eq!(title_from_stem("AC-DC - Thunderstruck"), "AC-DC - Thunderstruck");
        assert_eq!(title_from_stem("A1 - Like A Rose"), "A1 - Like A Rose");
        assert_eq!(title_from_stem("LEGBL001-03 - "), "LEGBL001-03 -");
    }

    #[test]
    fn scan_and_search() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        for f in [
            "ABBA - Fernando.cdg",
            "ABBA - Fernando.mp3",
            "Lonely.cdg", // no mp3: skipped
            "a-ha - Take On Me---bC4ER15Hj10.mp4",
            "Queen - Bohemian Rhapsody.zip",
            "song.mp4.part",
            "dont_sing_this",
            ".hidden.mp4",
        ] {
            std::fs::write(d.join(f), b"x").unwrap();
        }
        std::fs::create_dir(d.join("sub")).unwrap();
        std::fs::write(d.join("sub/Nested Song.webm"), b"x").unwrap();
        // An unreadable folder (like ext4's lost+found) must not stop the scan.
        std::fs::create_dir(d.join("locked")).unwrap();
        std::fs::write(d.join("locked/Hidden.mp4"), b"x").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(d.join("locked"), std::fs::Permissions::from_mode(0o000)).unwrap();

        let lib = Library::scan(d).unwrap();
        let titles: Vec<_> = lib.search("", 100).iter().map(|s| s.title.as_str()).collect();
        assert_eq!(
            titles,
            ["a-ha - Take On Me", "ABBA - Fernando", "Nested Song", "Queen - Bohemian Rhapsody"]
        );

        let abba = lib.get("ABBA - Fernando.cdg").unwrap();
        assert_eq!(abba.kind, Kind::Cdg);
        assert_eq!(abba.audio.as_deref(), Some(d.join("ABBA - Fernando.mp3").as_path()));
        assert_eq!(lib.get("sub/Nested Song.webm").unwrap().kind, Kind::Video);
        assert_eq!(lib.get("Queen - Bohemian Rhapsody.zip").unwrap().kind, Kind::Zip);
        assert_eq!(lib.by_youtube_id("bC4ER15Hj10").unwrap().title, "a-ha - Take On Me");
        assert!(lib.by_youtube_id("xxxxxxxxxxx").is_none());
        assert!(lib.by_path(&d.join("sub/Nested Song.webm")).is_some());

        let hits: Vec<_> = lib.search("take ME", 10).iter().map(|s| s.id.as_str()).collect();
        assert_eq!(hits, ["a-ha - Take On Me---bC4ER15Hj10.mp4"]);
        assert!(lib.search("aha", 10).is_empty()); // words, not fuzzy
        assert_eq!(lib.search("a ha take", 10).len(), 1);
        assert_eq!(lib.search("ha", 10).len(), 2); // a-ha, rhapsody: substring match
        // Unlock again, so the temporary directory can be removed.
        std::fs::set_permissions(d.join("locked"), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}
