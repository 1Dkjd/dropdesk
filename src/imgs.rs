//! Small image cache: a worker thread downloads and decodes Twitch CDN images; the UI turns them into
//! textures. Images are shrunk on decode, so a few dozen of them cost a couple of MB.

use crate::http::Http;
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};

const HOST: &str = "https://static-cdn.jtvnw.net/";
const MAX_SIDE: u32 = 160;

pub struct Images {
    ctx: egui::Context,
    want: Sender<String>,
    done: Receiver<(String, Option<ColorImage>)>,
    /// None while loading (or if it failed; we don't retry).
    map: HashMap<String, Option<TextureHandle>>,
}

impl Images {
    pub fn new(ctx: &egui::Context) -> Self {
        let (want, want_rx) = channel::<String>();
        let (done_tx, done) = channel();
        let c = ctx.clone();
        let _ = std::thread::Builder::new().name("images".into()).spawn(move || {
            let http = Http::new();
            for url in want_rx {
                let img = http.get_bytes(&url).ok().and_then(|b| decode(&b));
                if done_tx.send((url, img)).is_err() {
                    break;
                }
                c.request_repaint();
            }
        });
        Images { ctx: ctx.clone(), want, done, map: HashMap::new() }
    }

    /// The texture for `url` if it has arrived; otherwise queues the download and returns None.
    pub fn get(&mut self, url: &str) -> Option<&TextureHandle> {
        while let Ok((u, img)) = self.done.try_recv() {
            let tex = img.map(|i| self.ctx.load_texture(&u, i, TextureOptions::LINEAR));
            self.map.insert(u, tex);
        }
        if url.is_empty() || !url.starts_with(HOST) {
            return None;
        }
        if !self.map.contains_key(url) {
            self.map.insert(url.to_string(), None);
            let _ = self.want.send(url.to_string());
        }
        self.map.get(url).and_then(|t| t.as_ref())
    }
}

fn decode(bytes: &[u8]) -> Option<ColorImage> {
    let img = image::load_from_memory(bytes).ok()?;
    let img = if img.width() > MAX_SIDE || img.height() > MAX_SIDE { img.thumbnail(MAX_SIDE, MAX_SIDE) } else { img };
    let rgba = img.to_rgba8();
    Some(ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()))
}
