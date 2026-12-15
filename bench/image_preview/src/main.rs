//! The inline image previews experiment (docs/ROADMAP.md, Experiments):
//! what one preview costs. Decodes an image file, makes the protocol
//! ratatui-image would draw it with, draws it once off screen, and prints
//! the process's resident memory at each step (from /proc/self/status).
//!
//!     image_preview make DIR                  synthetic test images (no real data)
//!     image_preview FILE PROTOCOL COLS ROWS   halfblocks | sixel | kitty | iterm2
//!     image_preview baseline                  the same program without an image
//!
//! Prints one JSON line: rss_kb at start, after decoding, after the
//! protocol, after drawing, after dropping the pixels; peak (VmHWM).

use ratatui::backend::TestBackend;
use ratatui::layout::{Rect, Size};
use ratatui::Terminal;

fn status(key: &str) -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .unwrap_or_default()
        .lines()
        .find(|l| l.starts_with(key))
        .and_then(|l| l.split_whitespace().nth(1)?.parse().ok())
        .unwrap_or(0)
}

fn rss() -> u64 {
    status("VmRSS:")
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("make") => make(&args[1]),
        Some("baseline") => {
            let mut t = Terminal::new(TestBackend::new(80, 24)).unwrap();
            t.draw(|f| f.render_widget(ratatui::widgets::Paragraph::new("x"), f.area())).unwrap();
            println!("{{\"baseline\":true,\"rss_kb\":{},\"peak_kb\":{}}}", rss(), status("VmHWM:"));
        }
        Some(file) => run(file, &args[1], args[2].parse().unwrap(), args[3].parse().unwrap()),
        None => eprintln!("usage: image_preview make DIR | FILE PROTOCOL COLS ROWS | baseline"),
    }
}

/// A phone-sized photo (4032×3024) and a reduced one (800×600), as JPEG:
/// gradients and noise, so they do not compress to nothing.
fn make(dir: &str) {
    for (name, w, h) in [("photo.jpg", 4032u32, 3024u32), ("reduced.jpg", 800, 600)] {
        let mut seed = 7u32;
        let img = image::RgbImage::from_fn(w, h, |x, y| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let n = (seed >> 24) as u8 / 4;
            image::Rgb([(x * 255 / w) as u8 ^ n, (y * 255 / h) as u8, ((x + y) % 256) as u8 / 2 + n])
        });
        let path = std::path::Path::new(dir).join(name);
        img.save(&path).unwrap();
        println!("{} {}", path.display(), std::fs::metadata(&path).unwrap().len());
    }
}

fn run(file: &str, protocol: &str, cols: u16, rows: u16) {
    use ratatui_image::picker::{Picker, ProtocolType};
    use ratatui_image::{FontSize, Image, Resize};
    let start = rss();
    let bytes = std::fs::read(file).unwrap();
    let img = image::load_from_memory(&bytes).unwrap();
    drop(bytes);
    let (w, h) = (img.width(), img.height());
    let decoded = rss();
    #[allow(deprecated)]
    let mut picker = Picker::from_fontsize(FontSize::new(8, 16));
    picker.set_protocol_type(match protocol {
        "sixel" => ProtocolType::Sixel,
        "kitty" => ProtocolType::Kitty,
        "iterm2" => ProtocolType::Iterm2,
        _ => ProtocolType::Halfblocks,
    });
    let t0 = std::time::Instant::now();
    // the pixels move into the protocol, which keeps only what it needs
    let proto = picker.new_protocol(img, Size::new(cols, rows), Resize::Fit(None)).unwrap();
    let encode_ms = t0.elapsed().as_millis();
    let made = rss();
    let mut term = Terminal::new(TestBackend::new(cols, rows)).unwrap();
    term.draw(|f| f.render_widget(Image::new(&proto), Rect::new(0, 0, cols, rows))).unwrap();
    let drawn = rss();
    drop(term);
    drop(proto);
    let dropped = rss();
    println!(
        "{{\"file\":\"{}\",\"px\":\"{w}x{h}\",\"protocol\":\"{protocol}\",\"cells\":\"{cols}x{rows}\",\"encode_ms\":{encode_ms},\"rss_kb\":{{\"start\":{start},\"decoded\":{decoded},\"protocol\":{made},\"drawn\":{drawn},\"dropped\":{dropped}}},\"peak_kb\":{}}}",
        std::path::Path::new(file).file_name().unwrap().to_string_lossy(),
        status("VmHWM:")
    );
}
