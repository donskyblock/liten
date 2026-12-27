//! Line icons on a 24 unit grid, stored as small path strings and drawn at any size.
//!
//! Commands are those of SVG paths (M L H V C Q Z, lower case for relative) plus two of our own:
//! `O cx cy r` is a circle and `R x y w h r` a rounded rectangle. A leading `!` fills the shape
//! instead of stroking it.

use tiny_skia::{LineCap, LineJoin, Path, PathBuilder, Stroke, Transform};

use crate::{paint_of, Rgba, Sheet};

const ICONS: &[(&str, &str)] = &[
    ("home", "M4 11L12 4l8 7M6 9.5V20h12V9.5M10 20v-6h4v6"),
    ("desktop", "R3 4 18 12 2M9 20h6M12 16v4"),
    ("displays", "R2.5 4.5 13 9.5 2M9 14v4M6 18.500h6M18.500 8.500h1q2 0 2 2v6q0 2-2 2h-4"),
    ("document", "M6 3h8l4 4v14H6zM14 3v4h4M9 12h6M9 16h6"),
    ("file", "M6 3h8l4 4v14H6zM14 3v4h4"),
    ("file-plus", "M6 3h8l4 4v14H6zM14 3v4h4M12 11v6M9 14h6"),
    ("download", "M12 4v11M7.5 11l4.5 4.5L16.5 11M5 20h14"),
    ("upload", "M12 16V5M7.5 9L12 4.5L16.5 9M5 20h14"),
    ("music", "M9 18V6l10-2v12O6.5 18 2.5O16.5 16 2.5"),
    ("image", "R3 5 18 14 2.5O8.5 10 1.6M4 17l5-4 3.5 3 3-3L20.500 17.500"),
    ("video", "R3 6 12 12 2.5M15 11l6-3.500v9L15 13"),
    ("trash", "M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v5M14 11v5"),
    ("drive", "R3 13 18 7 2M5 13l2.500-8h9L19 13M7 16.500h.1M11 16.500h.1"),
    ("computer", "R4 5 16 11 2M2 20h20"),
    ("folder", "M3 7q0-2 2-2h4l2.500 2.500H19q2 0 2 2V17q0 2-2 2H5q-2 0-2-2z"),
    ("folder-plus", "M3 7q0-2 2-2h4l2.500 2.500H19q2 0 2 2V17q0 2-2 2H5q-2 0-2-2zM12 10.500v5M9.500 13h5"),
    ("search", "O10.5 10.5 6.5M15.500 15.500L20.500 20.500"),
    ("grid", "R4 4 6.5 6.5 1.5R13.5 4 6.5 6.5 1.5R4 13.5 6.5 6.5 1.5R13.5 13.5 6.5 6.5 1.5"),
    ("list", "M9 6h11M9 12h11M9 18h11M4.500 6h.1M4.500 12h.1M4.500 18h.1"),
    ("left", "M14.500 6L8.500 12l6 6"),
    ("right", "M9.500 6L15.500 12l-6 6"),
    ("up", "M6 14.500L12 8.500l6 6"),
    ("down", "M6 9.500L12 15.500l6-6"),
    ("arrow-up", "M12 20V5M6 11l6-6 6 6"),
    ("arrow-left", "M20 12H5M11 6l-6 6 6 6"),
    ("arrow-right", "M4 12h15M13 6l6 6-6 6"),
    ("close", "M6.500 6.500l11 11M17.500 6.500l-11 11"),
    ("plus", "M12 5v14M5 12h14"),
    ("minus", "M5 12h14"),
    ("check", "M5 12.500l4.500 4.500L19 7.500"),
    ("star", "M12 3.500l2.600 5.400 5.900.8-4.300 4.100 1 5.900L12 16.900 6.800 19.700l1-5.900L3.500 9.700l5.900-.8z"),
    ("clock", "O12 12 8.5M12 7v5l3.500 2"),
    ("gear", "M10.2 5.6L10.4 2.7L13.6 2.7L13.8 5.6L15.3 6.3L17.4 4.3L19.7 6.6L17.7 8.7L18.4 10.2L21.3 10.4L21.3 13.6L18.4 13.8L17.7 15.3L19.7 17.4L17.4 19.7L15.3 17.7L13.8 18.4L13.6 21.3L10.4 21.3L10.2 18.4L8.7 17.7L6.6 19.7L4.3 17.4L6.3 15.3L5.6 13.8L2.7 13.6L2.7 10.4L5.6 10.2L6.3 8.7L4.3 6.6L6.6 4.3L8.7 6.3zO12 12 2.8"),
    ("wifi", "M3 9.500q9-7.500 18 0M6.300 13.200q5.700-4.500 11.400 0M9.400 16.700q2.600-2 5.200 0M12 19.800h.1"),
    ("wifi-off", "M3 9.500q3-2.500 6.500-3.200M14 6.200q3.700.7 7 3.300M6.300 13.200q1.700-1.400 3.700-1.900M9.400 16.700q2.600-2 5.200 0M12 19.800h.1M4 4l16 16"),
    ("wired", "R9 3 6 5 1R3 16 6 5 1R15 16 6 5 1M12 8v4M6 16v-4h12v4"),
    ("bluetooth", "M7 7.500l10 9L12 21V3l5 4.500-10 9"),
    ("volume", "M4 9.500h3.500L12 5.500v13L7.500 14.500H4zM15.500 9q2.500 3 0 6M18 6.500q5 5.500 0 11"),
    ("volume-low", "M4 9.500h3.500L12 5.500v13L7.500 14.500H4zM15.500 9q2.500 3 0 6"),
    ("volume-off", "M4 9.500h3.500L12 5.500v13L7.500 14.500H4zM16 9.500l5 5M21 9.500l-5 5"),
    ("sun", "O12 12 4M12 3v2M12 19v2M3 12h2M19 12h2M5.600 5.600L7 7M17 17l1.400 1.400M18.400 5.600L17 7M7 17l-1.400 1.400"),
    ("moon", "M19.500 14.500q-8 2.500-10-10-7 3.500-4.500 10 4 7.500 11.500 4 2-1.500 3-4z"),
    ("cup", "M4.500 9.500H16V15q0 4.500-4.500 4.500H9Q4.500 19.500 4.500 15zM16 11h2q2.500 0 2.500 2.500T18 16h-2M7.500 3.500v2.500M10.250 3.500v2.500M13 3.500v2.500"),
    ("lock", "R5 11 14 9 2M8 11V8q0-4 4-4t4 4v3M12 14.500v2"),
    ("power", "M12 3v8M7.500 6q-5 4-2.500 9.500 3.500 5.500 9.500 4 7-2.500 5-9.500-.7-2.300-3-4"),
    ("restart", "M19.500 12q0 7.500-7.500 7.500T4.500 12 12 4.500q3.500 0 6 2.500M18.500 3v4.500H14"),
    ("logout", "M10 4H5v16h5M9.500 12H20M16 8l4 4-4 4"),
    ("camera", "M4 8q0-1.500 1.500-1.500H8L9.500 4.500h5L16 6.500h2.500Q20 6.500 20 8v9.500q0 1.500-1.500 1.500h-13Q4 19 4 17.500zO12 12.7 3.4"),
    ("bell", "M6 17q1.500-2 1.500-6 0-5.500 4.500-5.500t4.500 5.500q0 4 1.500 6zM10 20h4M12 3.500v2"),
    ("bell-off", "M8 6.700q1.500-1.200 4-1.200 4.500 0 4.500 5.500 0 2 .4 3.500M14.500 17H6q1.500-2 1.500-6M10 20h4M4 4l16 16"),
    ("terminal", "R3 4 18 16 2.5M7 9l3 3-3 3M12.500 15.500H17"),
    ("edit", "M4 20l1-4.500L16 4.500l3.500 3.500L8.500 19zM13.500 7l3.500 3.500"),
    ("copy", "R8 8 12 12 2M5 16H4V6q0-2 2-2h10v1"),
    ("cut", "O6.5 17.5 2.7O17.5 17.5 2.7M8.200 15.500L16 4M15.800 15.500L8 4"),
    ("paste", "R5 5 14 16 2R9 3 6 4 1M9 12h6M9 16h4"),
    ("eye", "M2.500 12Q12 2 21.500 12 12 22 2.500 12zO12 12 2.8"),
    ("eye-off", "M9 6.300q7-2 12.500 5.700-1.500 2-3.500 3.500M14.500 17.700Q7 19.500 2.500 12q1.500-2 3.500-3.500M4 4l16 16"),
    ("info", "O12 12 8.5M12 11v5M12 7.800h.1"),
    ("warning", "M12 4L21 19.500H3zM12 10v4.500M12 17h.1"),
    ("keyboard", "R2.5 6 19 12 2M6.500 10h.1M10 10h.1M13.500 10h.1M17 10h.1M7.500 14h9"),
    ("palette", "M12 3.500q-8.500.5-8.500 8.500 .5 8.500 8.500 8.500 2.500-.5 1.500-3 -.5-2.500 2-2.500h2.500q2.500-.5 2.500-4Q19.500 4 12 3.500zM8 10h.1M12 7.500h.1M16 10h.1"),
    ("play", "!M8 5l11 7-11 7z"),
    ("pause", "!R6.5 5 4 14 1R13.5 5 4 14 1"),
    ("next", "!M6 5.500l9 6.500-9 6.500zR16 5.5 2.5 13 1"),
    ("previous", "!M18 5.500L9 12l9 6.500zR5.5 5.5 2.5 13 1"),
    ("rotate", "M4.500 12q0-7.500 7.500-7.500T19.500 12 12 19.500q-3 0-5.500-2M5 4v4.500h4.500"),
    ("zoom-in", "O10.5 10.5 6.5M15.500 15.500L20.500 20.500M10.500 7.500v6M7.500 10.500h6"),
    ("zoom-out", "O10.5 10.5 6.5M15.500 15.500L20.500 20.500M7.500 10.500h6"),
    ("expand", "M4 9V4h5M15 4h5v5M20 15v5h-5M9 20H4v-5"),
    ("tiling", "R3.5 4 17 16 2M13 4v16M13 12h7.500"),
    ("floating", "R3.5 4 12 10 2M18 9h1q1.500 0 1.500 1.500V18q0 2-2 2H11q-1.500 0-1.500-1.500"),
    ("eject", "M12 5l7 9H5zM5 18.500h14"),
    ("link", "M10 14l4-4M9 8l2-2q3.500-3 6.500 0t0 6.500l-2 2M15 16l-2 2q-3.500 3-6.500 0t0-6.500l2-2"),
    ("archive", "R3 4 18 5 1.500M5 9v11h14V9M10 13h4"),
    ("external", "M13 4h7v7M20 4l-9 9M17 14v6H4V7h6"),
    ("undo", "M4 9h10.500q5 0 5 5t-5 5H8M8 4.500L3.500 9 8 13.500"),
    ("redo", "M20 9H9.500q-5 0-5 5t5 5H16M16 4.500L20.500 9 16 13.500"),
    ("mouse", "R6 3 12 18 6M12 7v3.500"),
    ("dock", "R3 4 18 16 2.5M7 16h10"),
    ("save", "M4 6q0-2 2-2h10l4 4v10q0 2-2 2H6q-2 0-2-2zM8 4v5h7V4M8 20v-6h8v6"),
    ("leaf", "M5 19Q4 6 19.500 5 20 18 9 17.500M5 19q2-7 8.500-9"),
    ("bolt", "!M13 3L6 13.500h4.500L10 21l8-11.500h-5z"),
    ("gauge", "M4.500 18q-3-6 1-10.500 6.500-6 13 0 4 4.500 1 10.500M12 14l3.500-4.500"),
    ("window", "R3 4 18 16 2.5M3 9h18"),
    ("windows", "R3.5 4 7 7 1.5R13.5 4 7 5 1.5R3.5 14 7 6 1.5R13.5 12 7 8 1.5"),
    ("pin", "M9 4h6l-1 6 3 3.500H7L10 10zM12 13.500V20.500"),
    ("tab", "M3 19V9q0-2 2-2h5l2 3h9v9zM15 4v3M13.500 5.500h3"),
    ("sort", "M7 5v14M3.500 15.500L7 19l3.500-3.500M13 6h8M13 11h6M13 16h4"),
    ("calculator", "R5 3 14 18 2.5M8.500 7.500h7M8.500 12h.1M12 12h.1M15.500 12h.1M8.500 16h.1M12 16h.1M15.500 16h.1"),
    ("history", "M4.500 12q0-7.500 7.500-7.500T19.500 12 12 19.500q-4 0-6-3M4 7v5h4.500M12 8v4.500l3 1.500"),
    ("menu", "M12 5.500h.1M12 12h.1M12 18.500h.1"),
    ("globe", "O12 12 8.5M3.500 12h17M12 3.500q-7 8.500 0 17M12 3.500q7 8.500 0 17"),
    ("run", "M5 5l7 7-7 7M13 19h7"),
    ("tray", "M4 13l2.500-8h11L20 13v6H4zM4 13h5l1.500 2.500h3L15 13h5"),
    ("code", "M8.500 7L3.500 12l5 5M15.500 7l5 5-5 5"),
    ("replace", "M4 7h13M13.500 3.500L17 7l-3.500 3.500M20 17H7M10.500 13.500L7 17l3.500 3.500"),
    ("mic", "R9 3 6 11 3M5.500 11q0 6.500 6.500 6.500t6.500-6.500M12 17.500V21"),
    ("mic-off", "R9 3 6 11 3M5.500 11q0 6.500 6.500 6.500t6.500-6.500M12 17.500V21M4 4l16 16"),
    ("phone", "R7 3 10 18 2.5M11 18h2"),
    ("headphones", "M4 15v-3q0-8 8-8t8 8v3R3.5 14 4 6 1.5R16.5 14 4 6 1.5"),
];

fn numbers(text: &str) -> Vec<f32> {
    let mut out = Vec::new();
    let mut start = None;
    let mut dot = false;
    for (i, c) in text.char_indices().chain([(text.len(), ' ')]) {
        let fresh = !(c.is_ascii_digit() || (c == '.' && !dot));
        if fresh || start.is_none() {
            if let Some(s) = start.take() {
                out.extend(text[s..i].parse::<f32>());
            }
            dot = false;
            if c.is_ascii_digit() || c == '-' || c == '.' {
                start = Some(i);
            }
        }
        dot |= c == '.';
    }
    out
}

fn parse(text: &str) -> Option<Path> {
    let mut b = PathBuilder::new();
    let (mut x, mut y) = (0.0f32, 0.0f32);
    let mut control = (0.0f32, 0.0f32);
    let mut start = (0.0f32, 0.0f32);
    let bytes: Vec<usize> = text.char_indices().filter(|(_, c)| c.is_ascii_alphabetic()).map(|(i, _)| i).chain([text.len()]).collect();
    for pair in bytes.windows(2) {
        let command = text[pair[0]..].chars().next()?;
        let n = numbers(&text[pair[0] + 1..pair[1]]);
        let relative = command.is_ascii_lowercase();
        let (mut at, size) = (0, match command.to_ascii_uppercase() {
            'M' | 'L' | 'T' => 2,
            'H' | 'V' => 1,
            'Q' => 4,
            'C' => 6,
            'O' => 3,
            'R' => 5,
            _ => {
                b.close();
                (x, y) = start;
                continue;
            }
        });
        while at + size <= n.len() {
            let v = &n[at..at + size];
            let (ox, oy) = if relative { (x, y) } else { (0.0, 0.0) };
            match command.to_ascii_uppercase() {
                'M' if at == 0 => {
                    (x, y) = (ox + v[0], oy + v[1]);
                    start = (x, y);
                    b.move_to(x, y);
                }
                'M' | 'L' => {
                    (x, y) = (ox + v[0], oy + v[1]);
                    b.line_to(x, y);
                }
                'H' => {
                    x = ox + v[0];
                    b.line_to(x, y);
                }
                'V' => {
                    y = oy + v[0];
                    b.line_to(x, y);
                }
                'Q' => {
                    control = (ox + v[0], oy + v[1]);
                    (x, y) = (ox + v[2], oy + v[3]);
                    b.quad_to(control.0, control.1, x, y);
                }
                'T' => {
                    control = (2.0 * x - control.0, 2.0 * y - control.1);
                    (x, y) = (ox + v[0], oy + v[1]);
                    b.quad_to(control.0, control.1, x, y);
                }
                'C' => {
                    b.cubic_to(ox + v[0], oy + v[1], ox + v[2], oy + v[3], ox + v[4], oy + v[5]);
                    (x, y) = (ox + v[4], oy + v[5]);
                }
                'O' => b.push_circle(v[0], v[1], v[2]),
                _ => b.push_path(&crate::rounded(v[0], v[1], v[2], v[3], v[4])?),
            }
            if !matches!(command.to_ascii_uppercase(), 'Q' | 'T') {
                control = (x, y);
            }
            at += size;
        }
    }
    b.finish()
}

pub fn icon_names() -> impl Iterator<Item = &'static str> {
    ICONS.iter().map(|i| i.0)
}

/// Draws an icon centred on (x, y). An unknown name draws nothing.
pub fn icon(p: &mut Sheet, name: &str, x: f32, y: f32, size: f32, color: Rgba) {
    let Some((_, text)) = ICONS.iter().find(|i| i.0 == name) else { return };
    let (filled, text) = text.strip_prefix('!').map_or((false, *text), |t| (true, t));
    let Some(path) = parse(text) else { return };
    let scale = size / 24.0;
    let t = Transform::from_scale(scale, scale).post_translate(x - size / 2.0, y - size / 2.0);
    if filled {
        p.fill_at(&path, &paint_of(color), t);
    } else {
        // Small icons need proportionally heavier lines.
        let width = (1.75f32).max(1.25 / scale);
        let stroke = Stroke { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
        p.stroke_at(&path, &paint_of(color), &stroke, t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_parses_and_stays_on_the_grid() {
        for (name, text) in ICONS {
            let path = parse(text.trim_start_matches('!')).unwrap_or_else(|| panic!("{name} does not parse"));
            let b = path.bounds();
            assert!(b.left() >= 0.0 && b.top() >= 0.0 && b.right() <= 24.0 && b.bottom() <= 24.0, "{name}: {b:?}");
        }
        assert_eq!(numbers("1.5.5-3 .25"), [1.5, 0.5, -3.0, 0.25]);
    }
}
