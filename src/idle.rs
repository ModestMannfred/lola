//! The idle screen: a QR code with the web address, drawn by mpv as an ASS overlay
//! (no image files, no extra libraries).

use qrcode::{Color, QrCode};

/// ASS events for mpv's `osd-overlay` command, for a canvas of `w` x `h` pixels.
pub fn ass(url: &str, songs: usize, status: &str, w: f64, h: f64) -> String {
    let mut out = Vec::new();
    let cx = w / 2.0;

    out.push(text(cx, h * 0.06, h * 0.08, "lola"));

    if let Ok(qr) = QrCode::new(url.as_bytes()) {
        let n = qr.width();
        let colors = qr.to_colors();
        let quiet = 2; // light border in modules
        let total = n + 2 * quiet;
        let module = ((h * 0.55) / total as f64).floor().max(1.0);
        let side = module * total as f64;
        let x0 = (cx - side / 2.0).round();
        let y0 = (h * 0.2).round();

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
        out.push(format!(
            "{{\\an7\\pos({x0},{y0})\\bord0\\shad0\\1c&H000000&\\p1}}{path}{{\\p0}}"
        ));
        let below = y0 + side + h * 0.04;
        out.push(text(cx, below, h * 0.05, "Scan to sing"));
        out.push(text(cx, below + h * 0.07, h * 0.045, url));
    } else {
        out.push(text(cx, h * 0.4, h * 0.05, url));
    }
    out.push(text(cx, h * 0.93, h * 0.03, &format!("{songs} songs  ·  {status}")));
    out.join("\n")
}

fn text(x: f64, y: f64, size: f64, s: &str) -> String {
    let s: String = s.chars().filter(|c| !matches!(c, '{' | '}' | '\\' | '\n')).collect();
    format!("{{\\an8\\pos({x},{y})\\fs{size}\\bord2\\shad0\\1c&HFFFFFF&\\3c&H000000&}}{s}")
}

#[cfg(test)]
mod tests {
    #[test]
    fn has_qr_and_url() {
        let a = super::ass("http://192.168.0.100:8080/", 3178, "YouTube OK", 1024.0, 600.0);
        assert!(a.contains("http://192.168.0.100:8080/"));
        assert!(a.contains("3178 songs  ·  YouTube OK"));
        assert!(a.contains("\\p1}m 0 0 l"));
        assert_eq!(a.lines().count(), 6);
    }
}
