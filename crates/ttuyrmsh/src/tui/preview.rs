//! Image previews in the conversation (`--previews`, off by default).
//! Measured in the roadmap (Experiments): affordable only from Teams'
//! reduced views, decoded one at a time, with only the previews on screen
//! kept. A preview comes from `imgpsh_thumbnail_sx` (about 360×270, 12 KB),
//! else `imgo` (800×600); the original is never fetched for it. The 📷 box
//! and the desktop viewer stay: a click on a preview opens the image.

use super::*;
use ratatui_image::picker::Picker;
use ratatui_image::protocol::Protocol;
use ratatui_image::{Image, Resize};
use std::collections::HashMap;

/// Previews kept beyond the ones on screen (scrolling back is instant).
const KEEP: usize = 6;
/// Biggest decode allowed (bytes of pixels): Teams' 800×600 is 1.4 MB.
const MAX_PIXELS_BYTES: u64 = 8 * 1024 * 1024;

pub(super) struct Previews {
    pub(super) on: bool,
    picker: Option<Picker>,
    /// url -> its preview, drawn at the frame `drawn`
    ready: HashMap<String, Ready>,
    /// asked for (url, cols, rows)
    pending: HashSet<(String, u16, u16)>,
    /// never again this session
    failed: HashSet<String>,
    /// one decode at a time
    gate: Arc<tokio::sync::Semaphore>,
    frame: u64,
}

struct Ready {
    cols: u16,
    rows: u16,
    proto: Protocol,
    drawn: u64,
}

impl Default for Previews {
    fn default() -> Self {
        Self { on: false, picker: None, ready: HashMap::new(), pending: HashSet::new(), failed: HashSet::new(), gate: Arc::new(tokio::sync::Semaphore::new(1)), frame: 0 }
    }
}

impl Previews {
    /// Asks the terminal how it draws images (before anything reads keys).
    /// One that draws none (Guake, GNOME Terminal, Ptyxis: their VTE can,
    /// but they leave it off) gets no previews, unless `blocks`: colored
    /// half blocks, coarse.
    pub(super) fn start(blocks: bool) -> Self {
        let picker = Picker::from_query_stdio().unwrap_or_else(|_| Picker::halfblocks());
        let graphics = picker.protocol_type() != ratatui_image::picker::ProtocolType::Halfblocks;
        let picker = if blocks && graphics { Picker::halfblocks() } else { picker };
        Self { on: graphics || blocks, picker: Some(picker), ..Self::default() }
    }

    /// "kitty", "sixel", "iTerm2" or "halfblocks", for the status line.
    pub(super) fn protocol(&self) -> String {
        match &self.picker {
            Some(_) if !self.on => "off: this terminal draws no images".into(),
            Some(p) => format!("{:?}", p.protocol_type()).to_lowercase(),
            None => String::new(),
        }
    }

    /// Asked for, but the terminal draws no images.
    pub(super) fn unavailable(&self) -> bool {
        self.picker.is_some() && !self.on
    }
}

/// The reduced view to fetch for a Teams image URL.
pub(super) fn thumbnail_url(url: &str) -> Option<String> {
    let (obj, _) = url.rsplit_once("/views/")?;
    Some(format!("{obj}/views/imgpsh_thumbnail_sx"))
}

impl App {
    /// Draws the previews whose room is wholly on screen; asks for the
    /// missing ones. `hits` are the conversation's, `start..end` the lines
    /// shown, `pad` the blank lines above them.
    pub(super) fn draw_previews(&mut self, f: &mut Frame, inner: Rect, hits: &[bubbles::Hit], start: usize, end: usize, pad: usize) {
        if !self.previews.on {
            return;
        }
        self.previews.frame += 1;
        let frame = self.previews.frame;
        // each preview's room: its rows, one hit each, one under the other
        let mut rooms: Vec<(String, usize, usize, usize, usize)> = Vec::new();
        for h in hits {
            let bubbles::Target::Preview(url) = &h.target else { continue };
            match rooms.last_mut() {
                Some((u, x0, x1, _, last)) if u == url && *x0 == h.x0 && *x1 == h.x1 && *last + 1 == h.line => *last = h.line,
                _ => rooms.push((url.clone(), h.x0, h.x1, h.line, h.line)),
            }
        }
        for (url, x0, x1, first, last) in rooms {
            if first < start || last >= end || x1 as u16 > inner.width {
                continue;
            }
            let rect = Rect::new(inner.x + x0 as u16, inner.y + (pad + first - start) as u16, (x1 - x0) as u16, (last - first + 1) as u16);
            match self.previews.ready.get_mut(&url) {
                Some(r) if r.cols == rect.width && r.rows == rect.height => {
                    r.drawn = frame;
                    f.render_widget(Image::new(&r.proto), rect);
                }
                _ => self.ask_preview(url, rect.width, rect.height),
            }
        }
        // what is not on screen goes, but the last few
        if self.previews.ready.len() > KEEP {
            let mut old: Vec<(u64, String)> = self.previews.ready.iter().filter(|(_, r)| r.drawn != frame).map(|(u, r)| (r.drawn, u.clone())).collect();
            old.sort();
            let extra = self.previews.ready.len().saturating_sub(KEEP).min(old.len());
            for (_, u) in old.into_iter().take(extra) {
                self.previews.ready.remove(&u);
            }
        }
    }

    fn ask_preview(&mut self, url: String, cols: u16, rows: u16) {
        let Some(picker) = self.previews.picker.clone() else { return };
        if self.previews.failed.contains(&url) || !self.previews.pending.insert((url.clone(), cols, rows)) {
            return;
        }
        let (b, tx, gate) = (self.backend.clone(), self.tx.clone(), self.previews.gate.clone());
        tokio::spawn(async move {
            let res = async {
                let session = {
                    let mut s = b.session.lock().await;
                    s.ensure_fresh(&b.http).await?;
                    s.clone()
                };
                let thumb = thumbnail_url(&url).unwrap_or_else(|| url.clone());
                let path = match media::fetch_image(&b.http, &session, &thumb).await {
                    Ok(p) => p,
                    Err(_) => media::fetch_image(&b.http, &session, &url).await?,
                };
                let _one = gate.acquire_owned().await?;
                tokio::task::spawn_blocking(move || -> Result<Protocol> {
                    let mut reader = image::ImageReader::open(&path)?.with_guessed_format()?;
                    let mut limits = image::Limits::default();
                    limits.max_alloc = Some(MAX_PIXELS_BYTES);
                    reader.limits(limits);
                    let img = reader.decode()?;
                    // the pixels go once the protocol is made
                    Ok(picker.new_protocol(img, ratatui::layout::Size::new(cols, rows), Resize::Fit(None))?)
                })
                .await?
            }
            .await;
            let _ = tx.send(Msg::Preview { url, cols, rows, res });
        });
    }

    pub(super) fn preview_ready(&mut self, url: String, cols: u16, rows: u16, res: Result<Protocol>) {
        self.previews.pending.remove(&(url.clone(), cols, rows));
        match res {
            Ok(proto) => {
                self.previews.ready.insert(url, Ready { cols, rows, proto, drawn: self.previews.frame });
            }
            // the 📷 box stays; a click still opens the image
            Err(_) => {
                self.previews.failed.insert(url);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reduced_view() {
        let u = "https://eu-prod.asyncgw.teams.microsoft.com/v1/objects/0-weu-d1-abc/views/imgo";
        assert_eq!(thumbnail_url(u).as_deref(), Some("https://eu-prod.asyncgw.teams.microsoft.com/v1/objects/0-weu-d1-abc/views/imgpsh_thumbnail_sx"));
        assert_eq!(thumbnail_url("https://media.giphy.com/x.gif"), None);
        // 4:3 would be 40×15: 12 rows at most, so 32 columns
        assert_eq!(bubbles::preview_cells(Some((800, 600)), 60), (32, 12));
        // a wide one: 40 columns, rows by its ratio (cells are tall)
        assert_eq!(bubbles::preview_cells(Some((608, 92)), 60), (40, 3));
        // a tall one: fewer columns
        assert_eq!(bubbles::preview_cells(Some((600, 1200)), 60), (12, bubbles::PREVIEW_ROWS));
        // a narrow pane
        assert_eq!(bubbles::preview_cells(Some((800, 600)), 20), (20, 8));
    }
}
