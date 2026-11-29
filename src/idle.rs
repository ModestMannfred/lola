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
    fn hotspot_screen_has_two_qrs_and_the_password() {
        let a = ass(&idle(Some(("lola", "abcdefgh23"))), 1024.0, 600.0);
        assert_eq!(a.matches("\\p1}m 0 0 l").count(), 2);
        assert!(a.contains("1. Join the Wi-Fi"));
        assert!(a.contains("lola  ·  abcdefgh23"));
        assert!(a.contains("2. Open lola"));
    }
}
