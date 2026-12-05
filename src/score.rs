//! The random karaoke score shown after a song that was sung to the end. Just for fun: it does
//! not listen to anyone. Our own formula (no code from pikaraoke), deliberately generous:
//! a normal distribution around 81 with a standard deviation of 9.5, rounded, with a floor of
//! 40 and a cap of 100. Everything at or above 100 becomes exactly 100, so "perfect" happens
//! now and then. The test below samples it 100,000 times and checks the targets:
//! mean 78–82, at most 5 % below 60, 2–3 % perfect, nothing below the floor.

/// Where the drum roll's hit sits in every score clip; the rolling number must land then.
pub const ROLL_SECS: f64 = 2.4;

const MEAN: f64 = 81.0;
const SD: f64 = 9.5;
const FLOOR: u32 = 40;

/// A small random generator (splitmix64), seeded from /dev/urandom. Good enough for scores.
pub struct Rng(u64);

impl Rng {
    pub fn new() -> Rng {
        use std::io::Read;
        let mut b = [0u8; 8];
        let seed = std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut b))
            .map(|_| u64::from_le_bytes(b))
            .unwrap_or_else(|_| {
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64)
            });
        Rng(seed)
    }

    #[cfg(test)]
    pub fn seeded(seed: u64) -> Rng {
        Rng(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in (0, 1).
    pub fn unit(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }

    /// Standard normal (Box–Muller).
    fn normal(&mut self) -> f64 {
        let (u1, u2) = (self.unit(), self.unit());
        (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
    }
}

pub fn score(rng: &mut Rng) -> u32 {
    let s = (MEAN + SD * rng.normal()).round();
    (s.max(FLOOR as f64).min(100.0)) as u32
}

/// The score for this singer: Tobi always lands below 30 and so gets booed (easter egg);
/// everyone else gets the generous distribution above, never below 40.
pub fn score_for(singer: &str, rng: &mut Rng) -> u32 {
    if is_tobi(singer) { 5 + (rng.next_u64() % 25) as u32 } else { score(rng) }
}

/// The crowd reaction when the score lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cheer {
    /// 40–74: polite golf applause.
    Golf,
    /// 75–89: applause.
    Medium,
    /// 90–100: a cheering crowd.
    Big,
    /// Below 30: booing. Only reachable by Tobi (see [`score_for`]); everyone else has a floor of 40.
    Boo,
}

impl Cheer {
    pub const ALL: [Cheer; 4] = [Cheer::Golf, Cheer::Medium, Cheer::Big, Cheer::Boo];

    pub fn file_name(self) -> &'static str {
        match self {
            Cheer::Golf => "score-golf.ogg",
            Cheer::Medium => "score-medium.ogg",
            Cheer::Big => "score-big.ogg",
            Cheer::Boo => "score-boo.ogg",
        }
    }

    /// The clips are built into the binary (CC0, see assets/sounds/README.md). Each one is the
    /// drum roll with its hit at [`ROLL_SECS`], then the crowd reaction.
    fn bytes(self) -> &'static [u8] {
        match self {
            Cheer::Golf => include_bytes!("../assets/sounds/score-golf.ogg"),
            Cheer::Medium => include_bytes!("../assets/sounds/score-medium.ogg"),
            Cheer::Big => include_bytes!("../assets/sounds/score-big.ogg"),
            Cheer::Boo => include_bytes!("../assets/sounds/score-boo.ogg"),
        }
    }

    /// Confetti pieces that burst out when the score lands, and in how many waves.
    pub fn confetti(self) -> (usize, u32) {
        match self {
            Cheer::Golf | Cheer::Boo => (0, 1),
            Cheer::Medium => (45, 1),
            Cheer::Big => (300, 3),
        }
    }

    /// Colour of the landed number (ASS, BGR): plain for golf, pink, gold, dull red for Tobi.
    pub fn color(self) -> &'static str {
        match self {
            Cheer::Golf => "D8D8D8",
            Cheer::Medium => "A25FFF",
            Cheer::Big => "40D8FF",
            Cheer::Boo => "3030B0",
        }
    }
}

/// The crowd reaction follows the score alone: a 25 is booed whoever sang it.
pub fn cheer(score: u32) -> Cheer {
    match score {
        90.. => Cheer::Big,
        75..=89 => Cheer::Medium,
        30..=74 => Cheer::Golf,
        _ => Cheer::Boo,
    }
}

/// "Tobi", "TOBIAS", "Tobi & Anna": yes. "Tobiano": no (whole words only).
pub fn is_tobi(singer: &str) -> bool {
    singer
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| w.eq_ignore_ascii_case("tobi") || w.eq_ignore_ascii_case("tobias"))
}

/// Writes the built-in clips into `dir` (a scratch directory) and returns it.
/// Each file is written under a temporary name and renamed into place (atomic), so another lola
/// writing the same directory at the same time (e.g. parallel tests) never lets mpv see half a file.
pub fn install_sounds(dir: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    std::fs::create_dir_all(dir)?;
    for c in Cheer::ALL {
        let target = dir.join(c.file_name());
        if std::fs::read(&target).is_ok_and(|b| b == c.bytes()) {
            continue;
        }
        let tmp = dir.join(format!(".{}.{}", c.file_name(), std::process::id()));
        std::fs::write(&tmp, c.bytes())?;
        std::fs::rename(&tmp, &target)?;
    }
    Ok(dir.to_path_buf())
}

/// A number for the rolling display before the score lands (any plausible score).
pub fn rolling(rng: &mut Rng) -> u32 {
    50 + (rng.next_u64() % 51) as u32
}

/// A short comment for the screen, matching the score (and the booing for Tobi); picked at
/// random within its range.
pub fn comment(score: u32, cheer: Cheer, rng: &mut Rng) -> &'static str {
    let choices: &[&'static str] = if cheer == Cheer::Boo {
        &["Ouch!", "Please stop.", "Don't quit your day job!", "The neighbours called.", "Was that a cat?"]
    } else {
        match score {
        100 => &["Perfect!", "Flawless!", "A star is born!"],
        95..=99 => &["Superstar!", "Standing ovation!", "Encore! Encore!"],
        90..=94 => &["Brilliant!", "Amazing!", "Goosebumps!"],
        85..=89 => &["Great job!", "Crowd pleaser!", "Nailed it!"],
        75..=84 => &["Nice one!", "Well sung!", "Good stuff!"],
        // The golf-clap range: deliberately "meh".
        _ => &["Meh.", "Well, that happened.", "Could've been worse.", "Sure. Why not.", "It had its moments."],
        }
    };
    choices[(rng.next_u64() % choices.len() as u64) as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distribution_meets_the_targets() {
        let n = 100_000;
        let mut rng = Rng::seeded(42);
        let mut scores: Vec<u32> = (0..n).map(|_| score(&mut rng)).collect();
        let mean = scores.iter().map(|&s| s as f64).sum::<f64>() / n as f64;
        let below_60 = scores.iter().filter(|&&s| s < 60).count() as f64 / n as f64;
        let perfect = scores.iter().filter(|&&s| s == 100).count() as f64 / n as f64;
        scores.sort_unstable();
        let median = scores[n / 2];
        let (min, max) = (scores[0], scores[n - 1]);
        println!("mean {mean:.1}, median {median}, below 60 {:.1} %, perfect {:.1} %, min {min}, max {max}",
                 below_60 * 100.0, perfect * 100.0);
        assert!((78.0..=82.0).contains(&mean), "mean {mean}");
        assert!((78..=83).contains(&median), "median {median}");
        assert!(below_60 <= 0.05, "below 60: {below_60}");
        assert!((0.02..=0.03).contains(&perfect), "perfect: {perfect}");
        assert!(min >= FLOOR && max <= 100);
    }

    #[test]
    fn different_seeds_differ() {
        let a: Vec<u32> = (0..20).scan(Rng::seeded(1), |r, _| Some(score(r))).collect();
        let b: Vec<u32> = (0..20).scan(Rng::seeded(2), |r, _| Some(score(r))).collect();
        assert_ne!(a, b);
    }

    #[test]
    fn cheers() {
        assert_eq!(cheer(100), Cheer::Big);
        assert_eq!(cheer(90), Cheer::Big);
        assert_eq!(cheer(89), Cheer::Medium);
        assert_eq!(cheer(75), Cheer::Medium);
        assert_eq!(cheer(74), Cheer::Golf);
        assert_eq!(cheer(30), Cheer::Golf);
        assert_eq!(cheer(29), Cheer::Boo);
        // Tobi is booed because his score is always below 30.
        let mut rng = Rng::seeded(3);
        for name in ["Tobi", "tobias", "TOBI", "Tobi & Anna", "Anna+Tobias"] {
            assert!(is_tobi(name), "{name}");
            assert_eq!(cheer(score_for(name, &mut rng)), Cheer::Boo, "{name}");
        }
        for name in ["Tobiano", "Tobit", "Anna"] {
            assert!(!is_tobi(name), "{name}");
            assert_ne!(cheer(score_for(name, &mut rng)), Cheer::Boo, "{name}");
        }
        let dir = tempfile::tempdir().unwrap();
        install_sounds(dir.path()).unwrap();
        for c in Cheer::ALL {
            assert!(std::fs::metadata(dir.path().join(c.file_name())).unwrap().len() > 10_000);
        }
    }

    #[test]
    fn comments_match_the_score() {
        let mut rng = Rng::seeded(7);
        let top: std::collections::HashSet<_> =
            (0..200).map(|_| comment(100, Cheer::Big, &mut rng)).collect();
        assert!(top.len() > 1, "some variety");
        assert!(top.iter().all(|c| ["Perfect!", "Flawless!", "A star is born!"].contains(c)));
        assert!(["Great job!", "Crowd pleaser!", "Nailed it!"].contains(&comment(85, Cheer::Medium, &mut rng)));
        let meh = ["Meh.", "Well, that happened.", "Could've been worse.", "Sure. Why not.", "It had its moments."];
        assert!(meh.contains(&comment(41, Cheer::Golf, &mut rng)));
        assert!(meh.contains(&comment(74, Cheer::Golf, &mut rng)));
        assert!(["Nice one!", "Well sung!", "Good stuff!"].contains(&comment(75, Cheer::Medium, &mut rng)));
        let boo = comment(17, Cheer::Boo, &mut rng);
        assert!(["Ouch!", "Please stop.", "Don't quit your day job!", "The neighbours called.", "Was that a cat?"]
            .contains(&boo));
        // Tobi always below 30, everyone else at or above the floor.
        for _ in 0..1000 {
            assert!((5..30).contains(&score_for("Tobi", &mut rng)));
            assert!(score_for("Ann", &mut rng) >= FLOOR);
        }
        for _ in 0..1000 {
            assert!((50..=100).contains(&rolling(&mut rng)));
        }
    }
}
