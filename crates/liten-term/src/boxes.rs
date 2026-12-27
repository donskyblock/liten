//! Box drawing and block characters, drawn to fill the cell exactly. Fonts leave gaps between
//! lines, which shows in every full-screen terminal program.

use liten_draw::{alpha, round_rect, Rgba};
use liten_win::Sheet;

/// The arms of U+2500..=U+257F as left, right, up, down: 0 none, 1 light, 2 heavy, 3 double.
/// Made from the characters' Unicode names.
const ARMS: [&[u8; 64]; 8] = [
    // 2500..: plain and dashed lines, then the first corners
    b"1100220000110022110022000011002211002200001100220101020101020202",
    // 2510..: corners, then left tees
    b"1001200110022002011002100120022010102010102020200111021101210112",
    // 2520..
    b"0122022102120222101120111021101210222021201220221101210112012201",
    // 2530..: top, bottom tees and the first crossings
    b"1102210212022202111021101210221011202120122022201111211112112211",
    // 2540..
    b"1121111211222121122121121212222122122122122222221100220000110022",
    // 2550..: doubles
    b"3300003303010103030330011003300303100130033030101030303003110133",
    // 2560..
    b"0333301110333033330111033303331011303330331111333333010110011010",
    // 2570..: the last curve, diagonals (left to the font), and half lines
    b"0110000000000000100000100100000120000020020000021200001221000021",
];

/// Draws `c` into the cell at (x, y) and returns true, or returns false for ordinary characters.
pub fn draw(p: &mut Sheet, c: char, x: f32, y: f32, w: f32, h: f32, color: Rgba) -> bool {
    let code = c as u32;
    let mut fill = |x0: f32, y0: f32, x1: f32, y1: f32| {
        let (x0, y0, x1, y1) = (x0.round(), y0.round(), x1.round(), y1.round());
        round_rect(p, x + x0, y + y0, x1 - x0, y1 - y0, 0.0, color);
    };
    match code {
        0x2571..=0x2573 => return false,
        0x256d..=0x2570 => {
            // Rounded corners: the straight part, then a quarter of a circle.
            let r = (w / 2.0).min(h / 2.0).floor();
            let t = (h / 14.0).round().max(1.0);
            let (cx, cy) = ((w / 2.0 - t / 2.0).round(), (h / 2.0 - t / 2.0).round());
            let (right, down) = (matches!(code, 0x256d | 0x2570), matches!(code, 0x256d | 0x256e));
            if down { fill(cx, cy + r, cx + t, h) } else { fill(cx, 0.0, cx + t, cy + t - r) }
            if right { fill(cx + r, cy, w, cy + t) } else { fill(0.0, cy, cx + t - r, cy + t) }
            quarter(p, (x + cx, y + cy), r, t, right, down, color);
        }
        0x2500..=0x257f => {
            let i = (code - 0x2500) as usize;
            let arms: [u8; 4] = std::array::from_fn(|n| ARMS[i / 16][i % 16 * 4 + n] - b'0');
            lines(&mut fill, arms, w, h);
        }
        0x2580 => fill(0.0, 0.0, w, h / 2.0),
        0x2581..=0x2588 => fill(0.0, h - h * (code - 0x2580) as f32 / 8.0, w, h),
        0x2589..=0x258f => fill(0.0, 0.0, w * (0x2590 - code) as f32 / 8.0, h),
        0x2590 => fill(w / 2.0, 0.0, w, h),
        0x2591..=0x2593 => round_rect(p, x, y, w, h, 0.0, alpha(color, 64 * (code - 0x2590) as u8)),
        0x2594 => fill(0.0, 0.0, w, h / 8.0),
        0x2595 => fill(w * 7.0 / 8.0, 0.0, w, h),
        0x2596..=0x259f => {
            // Quarters as upper left, upper right, lower left, lower right.
            let set = [2, 1, 8, 11, 9, 14, 13, 4, 6, 7][(code - 0x2596) as usize];
            for (bit, qx, qy) in [(8, 0.0, 0.0), (4, 1.0, 0.0), (2, 0.0, 1.0), (1, 1.0, 1.0)] {
                if set & bit != 0 {
                    fill(qx * w / 2.0, qy * h / 2.0, (qx + 1.0) * w / 2.0, (qy + 1.0) * h / 2.0);
                }
            }
        }
        // The arrows of "powerline" prompts.
        0xe0b0 | 0xe0b2 => {
            for row in 0..h as usize {
                let reach = w * (1.0 - ((row as f32 + 0.5) / h * 2.0 - 1.0).abs());
                let (whole, rest) = (reach.floor(), (reach.fract() * 255.0) as u8);
                let at = |from: f32| if code == 0xe0b0 { x + from } else { x + w - from };
                let (from, tip) = if code == 0xe0b0 { (at(0.0), at(whole)) } else { (at(whole), at(whole) - 1.0) };
                round_rect(p, from, y + row as f32, whole, 1.0, 0.0, color);
                round_rect(p, tip, y + row as f32, 1.0, 1.0, 0.0, alpha(color, rest));
            }
        }
        _ => return false,
    }
    true
}

fn quarter(p: &mut Sheet, (cx, cy): (f32, f32), r: f32, t: f32, right: bool, down: bool, color: Rgba) {
    // Drawn as short dots along the curve, which is plenty at this size.
    let centre = (cx + if right { r } else { t - r }, cy + if down { r } else { t - r });
    let steps = (r * 3.0).max(4.0) as usize;
    for i in 0..=steps {
        let a = i as f32 / steps as f32 * std::f32::consts::FRAC_PI_2;
        let (dx, dy) = (a.cos() * (r - t / 2.0), a.sin() * (r - t / 2.0));
        let (px, py) = (centre.0 + if right { -dx } else { dx }, centre.1 + if down { -dy } else { dy });
        round_rect(p, px - t / 2.0, py - t / 2.0, t, t, t / 2.01, color);
    }
}

fn lines(fill: &mut impl FnMut(f32, f32, f32, f32), [left, right, up, down]: [u8; 4], w: f32, h: f32) {
    let light = (h / 14.0).round().max(1.0);
    let thick = |a: u8| if a == 2 { light * 2.0 } else { light };
    // The two strokes of a double line sit this far from the middle.
    let gap = light + 1.0;
    let (cx, cy) = ((w / 2.0 - light / 2.0).round(), (h / 2.0 - light / 2.0).round());
    // One arm reaching from the edge to where it meets the others. `side` is the pair of arms
    // across it, `opposite` the arm that continues it.
    let arm = |kind: u8, opposite: u8, side: (u8, u8), draw: &mut dyn FnMut(f32, f32, f32)| {
        let across = thick(side.0.max(side.1).min(2));
        match kind {
            0 => {}
            3 => {
                for (offset, near, far) in [(-gap, side.0, side.1), (gap, side.1, side.0)] {
                    // Stop inside a double corner on this side, or run to its outer edge.
                    let reach = if near == 3 { gap } else if far == 3 { -gap } else { 0.0 };
                    draw(offset, light, reach);
                }
            }
            _ => {
                let t = thick(kind);
                let reach = match side {
                    (3, 3) if opposite == 0 => gap,
                    (3, _) | (_, 3) => -gap,
                    _ => -(across - light) / 2.0,
                };
                draw(-((t - light) / 2.0).floor(), t, reach);
            }
        }
    };
    arm(right, left, (up, down), &mut |o, t, reach| fill(cx + reach, cy + o, w, cy + o + t));
    arm(left, right, (up, down), &mut |o, t, reach| fill(0.0, cy + o, cx + light - reach, cy + o + t));
    arm(down, up, (left, right), &mut |o, t, reach| fill(cx + o, cy + reach, cx + o + t, h));
    arm(up, down, (left, right), &mut |o, t, reach| fill(cx + o, 0.0, cx + o + t, cy + light - reach));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Which edges of the cell have ink: left, right, up, down.
    fn edges(c: char) -> [bool; 4] {
        let (w, h) = (9u32, 19u32);
        let mut p = tiny_skia::Pixmap::new(w, h).unwrap();
        assert!(draw(&mut p.as_mut().into(), c, 0.0, 0.0, w as f32, h as f32, [255; 4]));
        let on = |x: u32, y: u32| p.pixel(x, y).unwrap().alpha() > 0;
        [(0..h).any(|y| on(0, y)), (0..h).any(|y| on(w - 1, y)), (0..w).any(|x| on(x, 0)), (0..w).any(|x| on(x, h - 1))]
    }

    #[test]
    fn lines_reach_the_right_edges() {
        assert_eq!(edges('─'), [true, true, false, false]);
        assert_eq!(edges('┌'), [false, true, false, true]);
        assert_eq!(edges('┘'), [true, false, true, false]);
        assert_eq!(edges('├'), [false, true, true, true]);
        assert_eq!(edges('┤'), [true, false, true, true]);
        assert_eq!(edges('┴'), [true, true, true, false]);
        assert_eq!(edges('╋'), [true; 4]);
        assert_eq!(edges('╔'), [false, true, false, true]);
        assert_eq!(edges('╗'), [true, false, false, true]);
        assert_eq!(edges('╚'), [false, true, true, false]);
        assert_eq!(edges('╝'), [true, false, true, false]);
        assert_eq!(edges('╠'), [false, true, true, true]);
        assert_eq!(edges('╩'), [true, true, true, false]);
        assert_eq!(edges('╭'), [false, true, false, true]);
        assert_eq!(edges('╯'), [true, false, true, false]);
        assert_eq!(edges('╰'), [false, true, true, false]);
        assert_eq!(edges('╮'), [true, false, false, true]);
        assert_eq!(edges('█'), [true; 4]);
        assert_eq!(edges('╷'), [false, false, false, true]);
        assert_eq!(edges('╾'), [true, true, false, false]);
    }

    /// The table against the characters' official meaning, for the ones easiest to get wrong.
    #[test]
    fn arms_match_unicode() {
        let arms = |c: char| {
            let i = c as usize - 0x2500;
            String::from_utf8(ARMS[i / 16][i % 16 * 4..][..4].to_vec()).unwrap()
        };
        for (c, want) in [
            ('┏', "0202"), ('┓', "2002"), ('┗', "0220"), ('┛', "2020"), ('┠', "0122"), ('┡', "0221"), ('┣', "0222"), ('┫', "2022"),
            ('┭', "2101"), ('┳', "2202"), ('┻', "2220"), ('┼', "1111"), ('╋', "2222"), ('╂', "1122"), ('┿', "2211"), ('╃', "2121"),
            ('╊', "1222"), ('╒', "0301"), ('╖', "1003"), ('╘', "0310"), ('╜', "1030"), ('╟', "0133"), ('╡', "3011"), ('╢', "1033"),
            ('╤', "3301"), ('╥', "1103"), ('╧', "3310"), ('╨', "1130"), ('╪', "3311"), ('╫', "1133"), ('╬', "3333"), ('╼', "1200"), ('╿', "0021"),
        ] {
            assert_eq!(arms(c), want, "{c}");
        }
    }
}
