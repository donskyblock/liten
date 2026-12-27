//! Draws every icon and some text to a PNG: `cargo run --example sheet -- out.png`

use liten_draw::*;

fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| "sheet.png".into());
    apply(&config::Config::load());
    let (text, mono) = (Text::load().expect("font"), Text::mono().expect("font"));
    let mut pixmap = tiny_skia::Pixmap::new(1100, 760).expect("size");
    let mut p = Sheet::from(pixmap.as_mut());
    let c = theme();
    clear(&mut p, c.window);
    for (i, name) in icon_names().enumerate() {
        let (x, y) = (50.0 + (i % 12) as f32 * 90.0, 36.0 + (i / 12) as f32 * 68.0);
        icon(&mut p, name, x - 14.0, y, 28.0, c.text);
        icon(&mut p, name, x + 18.0, y, 16.0, c.accent);
        text.centre(&mut p, name, x, y + 26.0, 11.0, c.muted, Weight::Regular);
    }
    for (i, px) in [11.0, 12.0, 13.0, 14.0, 18.0, 26.0].into_iter().enumerate() {
        text.draw(&mut p, "The quick brown fox 0123 — 你好 жук 😀", 20.0 + (i % 2) as f32 * 520.0, 620.0 + (i / 2) as f32 * 34.0, px, c.text);
    }
    text.bold(&mut p, "Bold heading", 20.0, 730.0, 18.0, c.text);
    mono.draw(&mut p, "fn main() { println!(\"{x:?}\"); }", 200.0, 730.0, 14.0, c.success);
    pixmap.save_png(&out).expect("write");
}
