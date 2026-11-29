//! The idle screen: QR code(s) and the web address, drawn by mpv as an ASS overlay
//! (no image files, no extra libraries).
//!
//! Normally one QR code opens the web page. In hotspot mode a second one comes first:
//! it joins the phone to lola's Wi-Fi.

use qrcode::{Color, QrCode};

pub struct Idle {
    pub url: String,
    pub songs: usize,
    /// Status line, e.g. "YouTube OK".
    pub status: String,
    /// Hotspot SSID and password while lola runs its own Wi-Fi.
    pub join: Option<(String, String)>,
}

/// ASS events for mpv's `osd-overlay` command, for a canvas of `w` x `h` pixels.
pub fn ass(idle: &Idle, w: f64, h: f64) -> String {
    let mut out = Vec::new();
    let cx = w / 2.0;
    out.push(text(cx, h * 0.06, h * 0.08, "lola"));

    match &idle.join {
        None => {
            let top = h * 0.2;
            let side = qr(&mut out, &idle.url, cx, top, h * 0.55);
            let below = top + side + h * 0.04;
            out.push(text(cx, below, h * 0.05, "Scan to sing"));
            out.push(text(cx, below + h * 0.07, h * 0.045, &idle.url));
        }
        Some((ssid, password)) => {
            let size = (h * 0.45).min(w * 0.38);
            let (left, right) = (w * 0.28, w * 0.72);
            let top = h * 0.2;
            let s1 = qr(&mut out, &crate::wifi::join_qr_text(ssid, password), left, top, size);
            let s2 = qr(&mut out, &idle.url, right, top, size);
            let below = top + s1.max(s2) + h * 0.04;
            out.push(text(left, below, h * 0.045, "1. Join the Wi-Fi"));
            out.push(text(left, below + h * 0.065, h * 0.04, &format!("{ssid}  ·  {password}")));
            out.push(text(right, below, h * 0.045, "2. Open lola"));
            out.push(text(right, below + h * 0.065, h * 0.04, &idle.url));
        }
    }
    out.push(text(cx, h * 0.93, h * 0.03, &format!("{} songs  ·  {}", idle.songs, idle.status)));
    out.join("\n")
}

/// Draws a QR code centred on `cx` with its top at `top`, at most `max` pixels square.
/// Returns the side length actually used.
fn qr(out: &mut Vec<String>, data: &str, cx: f64, top: f64, max: f64) -> f64 {
    let Ok(code) = QrCode::new(data.as_bytes()) else {
        out.push(text(cx, top, max * 0.08, data));
        return max * 0.1;
    };
    let n = code.width();
    let colors = code.to_colors();
    let quiet = 2; // light border, in modules
    let total = n + 2 * quiet;
    let module = (max / total as f64).floor().max(1.0);
    let side = module * total as f64;
    let x0 = (cx - side / 2.0).round();
    let y0 = top.round();

    // Light square, then one drawing with all dark modules.
    out.push(format!(
        "{{\\an7\\pos({x0},{y0})\\bord0\\shad0\\1c&HFFFFFF&\\p1}}m 0 0 l {side} 0 {side} {side} 0 {side}{{\\p0}}"
    ));
    let mut path = String::new();
    for (i, c) in colors.iter().enumerate() {
        if *c != Color::Dark {
            continue;
        }
        let x = ((i % n + quiet) as f64) * module;
        let y = ((i / n + quiet) as f64) * module;
        let (x1, y1) = (x + module, y + module);
        path.push_str(&format!("m {x} {y} l {x1} {y} {x1} {y1} {x} {y1} "));
    }
    out.push(format!("{{\\an7\\pos({x0},{y0})\\bord0\\shad0\\1c&H000000&\\p1}}{path}{{\\p0}}"));
    side
}

/// Overlay while a song plays, so guests who arrive later can still join: only the address,
/// bottom left (a QR code at this size was too small for phones to read on the 7" LCD).
/// `margin_left` is the black bar left of the picture. CD+G is almost square, so on a 16:9
/// screen the bar is wide enough for the address on two lines, larger, covering nothing.
/// Videos fill the screen: one line, small and semi-transparent in the corner.
pub fn playing(url: &str, h: f64, margin_left: f64) -> String {
    let host = url.trim_start_matches("http://").trim_end_matches('/');
    let pad = 6.0;
    let corner = h * 0.028;
    let (first, second) = split_host(host);
    let longest = first.len().max(second.len()) as f64;
    let font = ((margin_left - 2.0 * pad) / (0.6 * longest)).min(h * 0.06);
    if font >= corner {
        let s = |t: &str| t.chars().filter(|c| !matches!(c, '{' | '}' | '\\' | '\n')).collect::<String>();
        let x = margin_left / 2.0;
        return format!(
            "{{\\an2\\pos({x},{})\\fs{font}\\bord1.5\\shad0\\1c&HFFFFFF&\\3c&H000000&}}{}\\N{}",
            h - pad,
            s(first),
            s(second)
        );
    }
    // \an1: anchored bottom-left; alpha &H70& lets the picture show through.
    small_text(pad, h - pad, corner, host, 1, "&H70&")
}

/// Splits an address at the dot nearest its middle, keeping the dot on the first line:
/// "192.168.0.83" → ("192.168.", "0.83").
fn split_host(host: &str) -> (&str, &str) {
    let mid = host.len() / 2;
    match host
        .match_indices('.')
        .map(|(i, _)| i + 1)
        .min_by_key(|&i| (i.abs_diff(mid), std::cmp::Reverse(i))) // tie: shorter second line
    {
        Some(i) if i < host.len() => host.split_at(i),
        _ => (host, ""),
    }
}

/// What happens when the score lands, `t` frames (50 ms) after landing.
pub struct Burst {
    pub t: u32,
    /// Confetti exploding from the centre: `count` pieces in `waves` waves (0.4 s apart).
    pub count: usize,
    pub waves: u32,
    /// Rotten vegetables thrown at the screen instead (the booing below 30).
    pub vegetables: bool,
}

/// The score screen, one animation frame: a dark backdrop over whatever is underneath, a soft
/// spotlight behind the number, the singer, the number (rolling or final, in `color`), the comment,
/// and after landing the confetti burst.
pub fn score(singer: &str, number: u32, comment: &str, color: &str, w: f64, h: f64, burst: Option<Burst>) -> String {
    let clean = |t: &str| t.chars().filter(|c| !matches!(c, '{' | '}' | '\\' | '\n')).collect::<String>();
    let (cx, cy) = (w / 2.0, h * 0.47);
    let mut out = vec![format!(
        "{{\\an7\\pos(0,0)\\bord0\\shad0\\1c&H1A1114&\\alpha&H10&\\p1}}m 0 0 l {w} 0 {w} {h} 0 {h}{{\\p0}}"
    )];
    // Spotlight: stacked translucent discs, brightest in the middle.
    for (r, alpha) in [(0.46, "E8"), (0.38, "E0"), (0.30, "D8"), (0.22, "D0")] {
        out.push(format!(
            "{{\\an5\\pos({cx},{cy})\\bord0\\shad0\\1c&HB8DCFF&\\alpha&H{alpha}&\\p1}}{}{{\\p0}}",
            circle(h * r)
        ));
    }
    if let Some(b) = burst {
        if b.vegetables {
            out.extend(vegetables(b.t, w, h));
        } else {
            out.extend(confetti(&b, cx, cy, w, h));
        }
    }
    if !singer.is_empty() {
        out.push(text(cx, h * 0.12, h * 0.07, &clean(singer)));
    }
    out.push(format!(
        "{{\\an5\\pos({cx},{cy})\\fs{}\\bord4\\shad0\\1c&H{color}&\\3c&H000000&}}{number}",
        h * 0.38
    ));
    if !comment.is_empty() {
        out.push(text(cx, h * 0.72, h * 0.08, &clean(comment)));
    }
    out.join("\n")
}

/// Each piece flies out from the centre in its own direction and speed, slows down (air drag),
/// falls (gravity) and spins; pieces that left the screen are not drawn.
fn confetti(b: &Burst, cx: f64, cy: f64, w: f64, h: f64) -> Vec<String> {
    const COLORS: [&str; 6] = ["A25FFF", "40D8FF", "FFD040", "70E060", "FFFFFF", "FF8A5F"];
    const DRAG: f64 = 0.93; // speed kept per frame
    let scale = h / 600.0;
    let mut out = Vec::new();
    for i in 0..b.count as u64 {
        let wave = (i % b.waves as u64) as u32;
        let Some(t) = b.t.checked_sub(wave * 8) else { continue };
        let t = t as f64;
        let r = mix(i + 1000 * wave as u64);
        let angle = (r % 3600) as f64 / 3600.0 * std::f64::consts::TAU;
        let speed = (10.0 + ((r >> 12) % 220) as f64 / 10.0) * scale; // px per frame at the start
        let dist = speed * (1.0 - DRAG.powf(t)) / (1.0 - DRAG);
        let x = cx + angle.cos() * dist;
        let y = cy + angle.sin() * dist + 0.45 * scale * t * t;
        if y > h + 20.0 || x < -20.0 || x > w + 20.0 {
            continue;
        }
        let spin = ((r >> 24) % 360) as f64 + t * (8.0 + ((r >> 34) % 12) as f64);
        let color = COLORS[((r >> 44) % COLORS.len() as u64) as usize];
        let (pw, ph) = ((5.0 * scale).max(3.0), (10.0 * scale).max(6.0));
        out.push(format!(
            "{{\\an5\\pos({x:.0},{y:.0})\\frz{spin:.0}\\bord0\\shad0\\1c&H{color}&\\p1}}m 0 0 l {pw:.0} 0 {pw:.0} {ph:.0} 0 {ph:.0}{{\\p0}}"
        ));
    }
    out
}

/// Rotten tomatoes and cabbages thrown from below at the screen, one every 0.2 s: they fly in an
/// arc, grow as they come closer, and splat, leaving a blotch for the rest of the display.
fn vegetables(t: u32, w: f64, h: f64) -> Vec<String> {
    const THROWS: u64 = 14;
    const FLIGHT: f64 = 9.0; // frames in the air
    let scale = h / 600.0;
    let (mut splats, mut flying) = (Vec::new(), Vec::new());
    for i in 0..THROWS {
        let r = mix(i + 5000);
        let launch = (i * 4) as f64;
        let p = (t as f64 - launch) / FLIGHT;
        if p < 0.0 {
            continue;
        }
        let tomato = !r.is_multiple_of(3); // two tomatoes for every cabbage
        let (fill, rim) = if tomato { ("2828C8", "141470") } else { ("3C9050", "1E4A28") };
        let tx = (0.12 + ((r >> 8) % 760) as f64 / 1000.0) * w;
        let ty = (0.12 + ((r >> 20) % 700) as f64 / 1000.0) * h;
        let size = if tomato { 16.0 } else { 22.0 } * scale;
        if p >= 1.0 {
            // Splat: an irregular blob with a few drops around it.
            let mut blob = String::new();
            for k in 0..10u64 {
                let a = k as f64 / 10.0 * std::f64::consts::TAU;
                let rr = size * (1.6 + ((r >> (k * 3)) % 10) as f64 / 10.0);
                let (x, y) = (a.cos() * rr, a.sin() * rr);
                blob.push_str(&format!("{} {x:.0} {y:.0} ", if k == 0 { "m" } else { "l" }));
            }
            splats.push(format!(
                "{{\\an5\\pos({tx:.0},{ty:.0})\\bord2\\shad0\\1c&H{fill}&\\3c&H{rim}&\\alpha&H30&\\p1}}{blob}{{\\p0}}"
            ));
            for d in 0..4u64 {
                let a = ((r >> (40 + d * 4)) % 360) as f64 / 360.0 * std::f64::consts::TAU;
                let dist = size * (2.8 + d as f64 * 0.6);
                let (x, y) = (tx + a.cos() * dist, ty + a.sin() * dist);
                splats.push(format!(
                    "{{\\an5\\pos({x:.0},{y:.0})\\bord0\\shad0\\1c&H{fill}&\\alpha&H40&\\p1}}{}{{\\p0}}",
                    circle(size * 0.3)
                ));
            }
        } else {
            // In the air: from below the screen to the target in an arc, growing as it comes closer.
            let x0 = ((r >> 32) % 1000) as f64 / 1000.0 * w;
            let x = x0 + (tx - x0) * p;
            let y = (h + 40.0) + (ty - h - 40.0) * p - (std::f64::consts::PI * p).sin() * h * 0.25;
            let grow = 0.5 + 0.8 * p;
            let mut v = format!(
                "{{\\an5\\pos({x:.0},{y:.0})\\frz{:.0}\\bord2\\shad0\\1c&H{fill}&\\3c&H{rim}&\\p1}}{}{{\\p0}}",
                p * 400.0,
                circle(size * grow)
            );
            if tomato {
                v.push_str(&format!(
                    "\n{{\\an5\\pos({x:.0},{:.0})\\bord0\\shad0\\1c&H30A040&\\p1}}m 0 0 l 6 -4 12 0 6 3{{\\p0}}",
                    y - size * grow
                ));
            }
            flying.push(v);
        }
    }
    splats.extend(flying); // flying vegetables in front of the splats
    splats
}

/// A circle of radius `r` as an ASS drawing (four Bézier arcs), centred on its origin.
fn circle(r: f64) -> String {
    let k = 0.5523 * r;
    format!(
        "m {r:.1} 0 b {r:.1} {k:.1} {k:.1} {r:.1} 0 {r:.1} b {:.1} {r:.1} {:.1} {k:.1} {:.1} 0 \
         b {:.1} {:.1} {:.1} {:.1} 0 {:.1} b {k:.1} {:.1} {r:.1} {:.1} {r:.1} 0",
        -k, -r, -r, -r, -k, -k, -r, -r, -r, -k
    )
}

/// A cheap, fixed pseudo-random number per confetti piece (splitmix64 finaliser).
fn mix(i: u64) -> u64 {
    let mut z = i.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(0x632B_E59B_D9B4_E019);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn small_text(x: f64, y: f64, size: f64, s: &str, align: u8, alpha: &str) -> String {
    let s: String = s.chars().filter(|c| !matches!(c, '{' | '}' | '\\' | '\n')).collect();
    format!(
        "{{\\an{align}\\pos({x},{y})\\fs{size}\\bord1.5\\shad0\\1c&HFFFFFF&\\3c&H000000&\\alpha{alpha}}}{s}"
    )
}

fn text(x: f64, y: f64, size: f64, s: &str) -> String {
    let s: String = s.chars().filter(|c| !matches!(c, '{' | '}' | '\\' | '\n')).collect();
    format!("{{\\an8\\pos({x},{y})\\fs{size}\\bord2\\shad0\\1c&HFFFFFF&\\3c&H000000&}}{s}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idle(join: Option<(&str, &str)>) -> Idle {
        Idle {
            url: "http://192.168.0.100:8080/".into(),
            songs: 3178,
            status: "YouTube OK".into(),
            join: join.map(|(s, p)| (s.into(), p.into())),
        }
    }

    #[test]
    fn normal_screen_has_one_qr() {
        let a = ass(&idle(None), 1024.0, 600.0);
        assert!(a.contains("http://192.168.0.100:8080/"));
        assert!(a.contains("3178 songs  ·  YouTube OK"));
        assert_eq!(a.matches("\\p1}m 0 0 l").count(), 1);
        assert_eq!(a.lines().count(), 6);
    }

    #[test]
    fn playing_overlay_is_only_the_address() {
        let url = "http://192.168.0.83/";
        assert_eq!(split_host("192.168.0.83"), ("192.168.", "0.83"));
        assert_eq!(split_host("lola.local"), ("lola.", "local"));
        assert_eq!(split_host("lola"), ("lola", ""));
        // CD+G on a 1024x600 screen: bars of ~95 px; two lines centred in the left bar.
        let cdg = playing(url, 600.0, 95.5);
        assert!(cdg.contains("192.168.\\N0.83"), "{cdg}");
        assert!(cdg.contains("\\an2\\pos(47.75,"), "centred in the left bar: {cdg}");
        assert!(!cdg.contains("\\p1"), "no QR code");
        // Bigger than the corner text.
        let fs: f64 = cdg.split("\\fs").nth(1).unwrap().split('\\').next().unwrap().parse().unwrap();
        assert!(fs > 600.0 * 0.028, "font {fs}");
        // A video fills the screen: one line, bottom left, semi-transparent.
        let video = playing(url, 600.0, 0.0);
        assert!(video.contains("\\an1") && video.contains("192.168.0.83") && video.contains("\\alpha&H70&"));
    }

    #[test]
    fn score_screen() {
        let pieces = |s: &str| s.matches("\\p1}m 0 0 l ").count() - 1; // minus the backdrop
        // Rolling: white number, no comment, no confetti.
        let r = score("Alice", 63, "", "FFFFFF", 1024.0, 600.0, None);
        assert!(r.contains("Alice") && r.contains("}63") && r.contains("\\1c&HFFFFFF&\\3c"));
        assert_eq!(pieces(&r), 0, "no confetti while rolling");
        assert!(r.starts_with("{\\an7\\pos(0,0)"), "covers the screen first");
        assert_eq!(r.matches("\\1c&HB8DCFF&").count(), 4, "spotlight");
        // Landed with a burst: all pieces start in the centre, then spread out.
        let at = |t| score("Alice", 87, "Great job!", "A25FFF", 1024.0, 600.0,
                           Some(Burst { t, count: 45, waves: 1, vegetables: false }));
        let start = at(0);
        assert!(start.contains("Great job!") && start.contains("&HA25FFF&"));
        assert_eq!(pieces(&start), 45);
        assert_eq!(start.matches("\\pos(512,282)\\frz").count(), 45, "all from the centre");
        assert!(at(6).matches("\\pos(512,282)\\frz").count() < 5, "spread out after 0.3 s");
        // Much later everything has fallen off the screen.
        assert_eq!(pieces(&at(120)), 0);
        // Two waves: the second starts 8 frames later.
        let three = score("A", 99, "", "40D8FF", 1024.0, 600.0,
                          Some(Burst { t: 4, count: 300, waves: 3, vegetables: false }));
        assert_eq!(pieces(&three), 100, "only the first wave so far");
        // Tobi: vegetables fly, then splat and stay; no confetti.
        let veg = |t| score("Tobi", 17, "Ouch!", "3030B0", 1024.0, 600.0,
                            Some(Burst { t, count: 0, waves: 1, vegetables: true }));
        assert!(veg(2).contains("&H2828C8&") || veg(2).contains("&H3C9050&"), "first one in the air");
        let late = veg(99);
        assert!(late.matches("\\alpha&H30&").count() == 14, "all 14 splats on the screen");
        assert!(!late.contains("\\frz"), "nothing flying any more");
    }

    #[test]
    fn hotspot_screen_has_two_qrs_and_the_password() {
        let a = ass(&idle(Some(("lola", "abcdefgh23"))), 1024.0, 600.0);
        assert_eq!(a.matches("\\p1}m 0 0 l").count(), 2);
        assert!(a.contains("1. Join the Wi-Fi"));
        assert!(a.contains("lola  ·  abcdefgh23"));
        assert!(a.contains("2. Open lola"));
    }
}
