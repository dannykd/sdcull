//! Preview loading: a small prioritised work queue drained by background threads calling
//! `scan::preview_bytes`, and bounded caches of decoded pictures (`Pixels`) for the UI.
//!
//! The view declares what it wants (`want_big`, `want_thumb`) while it builds; requests are
//! deduplicated against what's cached, queued or failed. Big previews are re-prioritised on
//! every build (current shot first, then the next few), thumbnails are newest-first and capped.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex};

use rune::{AppHandle, ImageCache, Pixels};

use crate::model::Photo;
use crate::scan;

use super::state::State;

/// Long-edge pixels for the main preview.
pub const BIG_PX: u32 = 2400;
/// Long-edge pixels for thumbnails.
pub const THUMB_PX: u32 = 240;
/// Decoded big previews kept around (current, a few ahead, one behind).
const BIG_CAP: usize = 7;
/// Decoded thumbnails kept around.
const THUMB_CAP: usize = 500;
/// Queued (not yet started) thumbnail requests; older ones fall off.
const THUMB_QUEUE_CAP: usize = 240;
const WORKERS: usize = 3;

type Key = (String, u32);

struct Req {
    photo: Photo,
    px: u32,
}

#[derive(Default)]
struct Queue {
    big: VecDeque<Req>,
    thumbs: VecDeque<Req>,
    /// Queued or in flight.
    pending: HashSet<Key>,
    /// Bumped by `clear` so results from a previous card are dropped.
    generation: u64,
}

#[derive(Default)]
struct Shared {
    q: Mutex<Queue>,
    cv: Condvar,
}

#[derive(Default)]
pub struct Previews {
    big: HashMap<String, Pixels>,
    big_order: Vec<String>,
    thumbs: HashMap<String, Pixels>,
    thumb_order: VecDeque<String>,
    failed: HashSet<Key>,
    cache: Option<ImageCache>,
    shared: Option<Arc<Shared>>,
}

impl Previews {
    pub fn set_cache(&mut self, cache: ImageCache) {
        self.cache = Some(cache);
    }

    /// Starts the worker threads. Without this (tests, headless scenes) nothing is ever loaded.
    pub fn start(&mut self, handle: AppHandle<State>) {
        if self.shared.is_some() {
            return;
        }
        let shared = Arc::new(Shared::default());
        for i in 0..WORKERS {
            let (shared, handle) = (shared.clone(), handle.clone());
            std::thread::Builder::new()
                .name(format!("sdcull-preview-{i}"))
                .spawn(move || worker(&shared, &handle))
                .ok();
        }
        self.shared = Some(shared);
    }

    /// Forget everything (a different card was opened).
    pub fn clear(&mut self) {
        self.big.clear();
        self.big_order.clear();
        self.thumbs.clear();
        self.thumb_order.clear();
        self.failed.clear();
        if let Some(sh) = &self.shared {
            let mut q = sh.q.lock().unwrap_or_else(|e| e.into_inner());
            q.big.clear();
            q.thumbs.clear();
            q.pending.clear();
            q.generation += 1;
        }
    }

    pub fn big(&self, id: &str) -> Option<&Pixels> {
        self.big.get(id)
    }

    pub fn thumb(&self, id: &str) -> Option<&Pixels> {
        self.thumbs.get(id)
    }

    /// The sharpest picture we have for `id`.
    pub fn best(&self, id: &str) -> Option<&Pixels> {
        self.big(id).or_else(|| self.thumb(id))
    }

    /// No preview could be produced for `id` (and there's no thumbnail to stand in).
    pub fn failed(&self, id: &str) -> bool {
        self.failed.contains(&(id.to_owned(), BIG_PX)) && !self.thumbs.contains_key(id)
    }

    pub fn thumb_failed(&self, id: &str) -> bool {
        self.failed.contains(&(id.to_owned(), THUMB_PX))
    }

    /// Replace the big-preview queue with `photos` (highest priority first), minus what's cached.
    pub fn want_big<'a>(&self, photos: impl IntoIterator<Item = &'a Photo>) {
        let Some(sh) = &self.shared else { return };
        let mut q = sh.q.lock().unwrap_or_else(|e| e.into_inner());
        for old in std::mem::take(&mut q.big) {
            q.pending.remove(&(old.photo.id, old.px));
        }
        for p in photos {
            let key = (p.id.clone(), BIG_PX);
            if self.big.contains_key(&p.id) || self.failed.contains(&key) || q.pending.contains(&key) {
                continue;
            }
            q.pending.insert(key);
            q.big.push_back(Req { photo: p.clone(), px: BIG_PX });
        }
        if !q.big.is_empty() {
            sh.cv.notify_all();
        }
    }

    /// Ask for a thumbnail (newest requests first).
    pub fn want_thumb(&self, p: &Photo) {
        if self.thumbs.contains_key(&p.id) {
            return;
        }
        let Some(sh) = &self.shared else { return };
        let key = (p.id.clone(), THUMB_PX);
        if self.failed.contains(&key) {
            return;
        }
        let mut q = sh.q.lock().unwrap_or_else(|e| e.into_inner());
        if !q.pending.insert(key) {
            return;
        }
        q.thumbs.push_front(Req { photo: p.clone(), px: THUMB_PX });
        while q.thumbs.len() > THUMB_QUEUE_CAP {
            if let Some(old) = q.thumbs.pop_back() {
                q.pending.remove(&(old.photo.id, old.px));
            }
        }
        sh.cv.notify_one();
    }

    /// Insert already-decoded pixels (scenes and tests).
    pub fn insert(&mut self, id: &str, px: u32, pixels: Pixels, near: &dyn Fn(&str) -> usize) {
        if px >= BIG_PX {
            if self.big.insert(id.to_owned(), pixels).is_none() {
                self.big_order.push(id.to_owned());
            }
            while self.big_order.len() > BIG_CAP {
                // Evict the shot farthest from where the user is.
                let (i, _) = self
                    .big_order
                    .iter()
                    .enumerate()
                    .max_by_key(|(_, k)| near(k))
                    .expect("non-empty");
                let k = self.big_order.swap_remove(i);
                self.big.remove(&k);
            }
        } else {
            if self.thumbs.insert(id.to_owned(), pixels).is_none() {
                self.thumb_order.push_back(id.to_owned());
            }
            while self.thumb_order.len() > THUMB_CAP {
                if let Some(k) = self.thumb_order.pop_front() {
                    self.thumbs.remove(&k);
                }
            }
        }
    }

    /// A worker finished `id` at `px`.
    fn loaded(&mut self, generation: u64, id: String, px: u32, bytes: Option<Vec<u8>>, near: &dyn Fn(&str) -> usize) -> bool {
        let Some(sh) = &self.shared else { return false };
        {
            let mut q = sh.q.lock().unwrap_or_else(|e| e.into_inner());
            if q.generation != generation {
                return false;
            }
            q.pending.remove(&(id.clone(), px));
        }
        match (bytes, &self.cache) {
            (Some(bytes), Some(cache)) => {
                // Decoding happens on the image cache's own workers; the pixels fill in when done.
                let image = cache.load_scaled(bytes, px as f32 / 2.0, 2.0);
                self.insert(&id, px, image.pixels().clone(), near);
            }
            _ => {
                self.failed.insert((id, px));
            }
        }
        true
    }
}

fn worker(shared: &Shared, handle: &AppHandle<State>) {
    loop {
        let (req, generation) = {
            let mut q = shared.q.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(r) = q.big.pop_front().or_else(|| q.thumbs.pop_front()) {
                    break (r, q.generation);
                }
                q = shared.cv.wait(q).unwrap_or_else(|e| e.into_inner());
            }
        };
        let bytes = scan::preview_bytes(&req.photo, req.px);
        let (id, px) = (req.photo.id, req.px);
        handle.update_if(move |s, _| {
            let State { previews, index_of, cur, .. } = s;
            let cur = *cur;
            let near = |k: &str| index_of.get(k).map_or(usize::MAX, |&i| i.abs_diff(cur));
            previews.loaded(generation, id, px, bytes, &near)
        });
    }
}
