//! Screenshots the reader shows, decoded off the UI thread at the size they
//! are drawn and kept in a bounded cache.
//!
//! Lecture screenshots are full video frames (1920×1080 or larger). Handing
//! their paths to `img` decodes every one at full size, keeps the decoded
//! bitmap and its GPU texture for the rest of the session, and minifies a
//! 1920px texture into a 300px card without filtering, which shimmers on
//! slide text. Here the gallery asks for a thumbnail of the width it draws,
//! the viewer for the original, and the least recently drawn images are
//! released (bitmap and texture) once the cache exceeds its budget.
use crate::reader_ui::ReaderPage;
use gpui::{App, AppContext as _, Context, Entity, RenderImage};
use image::{DynamicImage, imageops::thumbnail};
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// Decoded bytes kept for thumbnails and originals together in the reader.
const BUDGET_BYTES: usize = 256 * 1024 * 1024;
/// Decoded bytes kept for Library, Home, and Task 16:9 covers (e.g. ~110 512px cards
/// or ~450 256px rows, vs. 800+ MB when decoding raw 1080p frames).
const COVER_BUDGET_BYTES: usize = 64 * 1024 * 1024;
/// Decodes running at once, at most this many; the rest wait, newest
/// request first.
const MAX_IN_FLIGHT: usize = 4;
/// How long a newly decoded image counts as arriving, for its fade-in.
const FRESH_FOR: Duration = Duration::from_millis(400);
/// Thumbnail widths are rounded up to this step so small resizes reuse them.
const WIDTH_STEP: u32 = 256;

/// The width an image is decoded at: a thumbnail bucket, or the original.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Size {
    Thumbnail(u32),
    Original,
}

impl Size {
    /// The thumbnail bucket for an image drawn `pixels` device pixels wide.
    pub(crate) fn thumbnail(pixels: f32) -> Self {
        let pixels = pixels.max(1.).ceil() as u32;
        Self::Thumbnail(pixels.div_ceil(WIDTH_STEP).max(1) * WIDTH_STEP)
    }
}

type Key = (PathBuf, Size);

/// What a caller can draw now.
#[derive(Clone)]
pub(crate) enum Loaded {
    Pending,
    /// The image, and whether it has only just arrived.
    Ready(Arc<RenderImage>, bool),
    Failed,
}

enum Entry {
    /// Waiting for a decode slot; `tick` is the last draw that wanted it.
    Queued {
        tick: u64,
    },
    Decoding,
    Ready {
        image: Arc<RenderImage>,
        bytes: usize,
        tick: u64,
        loaded: Instant,
    },
    Failed,
}

#[derive(Default)]
pub(crate) struct ReaderImages {
    entries: HashMap<Key, Entry>,
    queue: VecDeque<Key>,
    in_flight: usize,
    bytes: usize,
    /// Advanced once per reader frame; entries remember when they were drawn.
    tick: u64,
    /// Bumped by `clear` so decodes started for an earlier note are dropped.
    generation: u64,
}

impl ReaderImages {
    /// Marks the start of a reader frame.
    pub(crate) fn next_frame(&mut self) {
        self.tick += 1;
    }

    /// The image at `size`, starting its decode when it is not cached.
    pub(crate) fn get(&mut self, path: &Path, size: Size, cx: &mut Context<ReaderPage>) -> Loaded {
        let tick = self.tick;
        let key = (path.to_path_buf(), size);
        match self.entries.get_mut(&key) {
            Some(Entry::Ready {
                image,
                tick: used,
                loaded,
                ..
            }) => {
                *used = tick;
                return Loaded::Ready(image.clone(), loaded.elapsed() < FRESH_FOR);
            }
            Some(Entry::Failed) => return Loaded::Failed,
            Some(Entry::Decoding) => return Loaded::Pending,
            Some(Entry::Queued { tick: wanted }) => {
                *wanted = tick;
                // Newest wishes are decoded first.
                if let Some(position) = self.queue.iter().position(|queued| *queued == key) {
                    self.queue.remove(position);
                }
                self.queue.push_back(key);
            }
            None => {
                self.entries.insert(key.clone(), Entry::Queued { tick });
                self.queue.push_back(key);
            }
        }
        self.pump(cx);
        Loaded::Pending
    }

    /// Whether decoding `path` at `size` has failed.
    pub(crate) fn failed(&self, path: &Path, size: Size) -> bool {
        matches!(
            self.entries.get(&(path.to_path_buf(), size)),
            Some(Entry::Failed)
        )
    }

    /// A ready image at any size, preferring the original, without decoding.
    pub(crate) fn any_ready(&mut self, path: &Path) -> Option<Arc<RenderImage>> {
        let tick = self.tick;
        let mut best: Option<(&mut Entry, u32)> = None;
        for ((candidate, size), entry) in self.entries.iter_mut() {
            if candidate != path || !matches!(entry, Entry::Ready { .. }) {
                continue;
            }
            let rank = match size {
                Size::Original => u32::MAX,
                Size::Thumbnail(width) => *width,
            };
            if best.as_ref().is_none_or(|(_, best)| rank > *best) {
                best = Some((entry, rank));
            }
        }
        match best {
            Some((
                Entry::Ready {
                    image, tick: used, ..
                },
                _,
            )) => {
                *used = tick;
                Some(image.clone())
            }
            _ => None,
        }
    }

    /// Releases everything, as when another note opens.
    pub(crate) fn clear(&mut self, cx: &mut App) {
        let released = self
            .entries
            .drain()
            .filter_map(|(_, entry)| match entry {
                Entry::Ready { image, .. } => Some(image),
                _ => None,
            })
            .collect::<Vec<_>>();
        let freed = !released.is_empty();
        release(released, cx);
        if freed {
            // After the images above are dropped: the allocator keeps freed
            // bitmap pages dirty for reuse, so leaving a note would otherwise
            // hold its last screenshots' worth of memory indefinitely.
            cx.defer(|_| return_freed_memory());
        }
        self.queue.clear();
        self.bytes = 0;
        self.generation += 1;
        // Decodes in flight finish into the void; their slots free then.
    }

    fn pump(&mut self, cx: &mut Context<ReaderPage>) {
        let slots = std::thread::available_parallelism()
            .map_or(2, |cores| cores.get() / 2)
            .clamp(2, MAX_IN_FLIGHT);
        while self.in_flight < slots {
            let Some(key) = self.queue.pop_back() else {
                return;
            };
            // A wish from frames ago belongs to a card scrolled away.
            if let Some(Entry::Queued { tick }) = self.entries.get(&key)
                && *tick + 2 < self.tick
            {
                self.entries.remove(&key);
                continue;
            }
            self.entries.insert(key.clone(), Entry::Decoding);
            self.in_flight += 1;
            let generation = self.generation;
            let decode = cx.background_spawn({
                let (path, size) = key.clone();
                async move { decode(&path, size) }
            });
            cx.spawn(async move |this, cx| {
                let result = decode.await;
                let _ = this.update(cx, |reader, cx| {
                    let images = &mut reader.images;
                    images.finish(key, generation, result, cx);
                    images.pump(cx);
                    reader.reader_image_loaded(cx);
                });
            })
            .detach();
        }
    }

    fn finish(&mut self, key: Key, generation: u64, result: Option<RenderImage>, cx: &mut App) {
        self.in_flight = self.in_flight.saturating_sub(1);
        if generation != self.generation {
            // Decoded for a note `clear` has since released.
            return;
        }
        let entry = match result {
            Some(image) => {
                let bytes = image.as_bytes(0).map_or(0, <[u8]>::len);
                self.bytes += bytes;
                Entry::Ready {
                    image: Arc::new(image),
                    bytes,
                    tick: self.tick,
                    loaded: Instant::now(),
                }
            }
            None => Entry::Failed,
        };
        self.entries.insert(key, entry);
        self.evict(cx);
    }

    /// Drops the least recently drawn images until the cache fits its
    /// budget, never one drawn in the current or previous frame.
    fn evict(&mut self, cx: &mut App) {
        while self.bytes > BUDGET_BYTES {
            let oldest = self
                .entries
                .iter()
                .filter_map(|(key, entry)| match entry {
                    Entry::Ready { tick, .. } if *tick + 1 < self.tick => Some((key, *tick)),
                    _ => None,
                })
                .min_by_key(|(_, tick)| *tick)
                .map(|(key, _)| key.clone());
            let Some(key) = oldest else {
                return;
            };
            if let Some(Entry::Ready { image, bytes, .. }) = self.entries.remove(&key) {
                self.bytes = self.bytes.saturating_sub(bytes);
                release(vec![image], cx);
            }
        }
    }

    #[cfg(test)]
    fn ready_count(&self) -> usize {
        self.entries
            .values()
            .filter(|entry| matches!(entry, Entry::Ready { .. }))
            .count()
    }
}

enum CoverEntry {
    Queued,
    Decoding,
    Ready {
        image: Arc<RenderImage>,
        bytes: usize,
        used_tick: AtomicU64,
    },
    Failed,
}

enum CoverLookup {
    Ready(Arc<RenderImage>),
    Pending,
    SchedulePump,
}

/// Bounded, off-UI-thread thumbnail cache for Library cards, Task rows, and Home covers.
///
/// Cache hits read strictly through `Entity::read` (updating LRU ticks atomically) so
/// GPUI Fast retained views and virtual list rows are never invalidated during draw.
/// Misses queue into a mutex and schedule one deferred pump outside the render pass.
pub(crate) struct CoverImages {
    entries: HashMap<Key, CoverEntry>,
    queue: VecDeque<Key>,
    pending_requests: Mutex<Vec<Key>>,
    pump_scheduled: AtomicBool,
    access_tick: AtomicU64,
    in_flight: usize,
    bytes: usize,
    budget_bytes: usize,
    generation: u64,
}

impl Default for CoverImages {
    fn default() -> Self {
        Self::with_budget(COVER_BUDGET_BYTES)
    }
}

impl CoverImages {
    pub(crate) fn with_budget(budget_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            queue: VecDeque::new(),
            pending_requests: Mutex::new(Vec::new()),
            pump_scheduled: AtomicBool::new(false),
            access_tick: AtomicU64::new(1),
            in_flight: 0,
            bytes: 0,
            budget_bytes,
            generation: 0,
        }
    }

    /// Returns a ready scaled cover without mutating the entity, or queues a deferred
    /// off-thread decode when missing.
    pub(crate) fn get(
        entity: &Entity<Self>,
        path: &Path,
        size: Size,
        cx: &mut App,
    ) -> Option<Arc<RenderImage>> {
        match entity.read(cx).peek_or_queue(path, size) {
            CoverLookup::Ready(image) => Some(image),
            CoverLookup::Pending => None,
            CoverLookup::SchedulePump => {
                let entity = entity.clone();
                cx.defer(move |cx| {
                    entity.update(cx, |covers, cx| covers.drain_and_pump(cx));
                });
                None
            }
        }
    }

    fn peek_or_queue(&self, path: &Path, size: Size) -> CoverLookup {
        let key = (path.to_path_buf(), size);
        match self.entries.get(&key) {
            Some(CoverEntry::Ready {
                image, used_tick, ..
            }) => {
                let tick = self.access_tick.fetch_add(1, Ordering::Relaxed) + 1;
                used_tick.store(tick, Ordering::Relaxed);
                CoverLookup::Ready(image.clone())
            }
            Some(CoverEntry::Queued | CoverEntry::Decoding | CoverEntry::Failed) => {
                CoverLookup::Pending
            }
            None => {
                let mut pending = self
                    .pending_requests
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if !pending.contains(&key) {
                    pending.push(key);
                }
                drop(pending);
                if !self.pump_scheduled.swap(true, Ordering::AcqRel) {
                    CoverLookup::SchedulePump
                } else {
                    CoverLookup::Pending
                }
            }
        }
    }

    /// Invalidates cached covers inside `dir` (for example after a note is regenerated in place).
    pub(crate) fn invalidate_under(&mut self, dir: &Path, cx: &mut Context<Self>) {
        let mut released = Vec::new();
        self.entries.retain(|(path, _), entry| {
            if !path.starts_with(dir) {
                return true;
            }
            if let CoverEntry::Ready { image, bytes, .. } = entry {
                self.bytes = self.bytes.saturating_sub(*bytes);
                released.push(image.clone());
            }
            false
        });
        self.queue.retain(|(path, _)| !path.starts_with(dir));
        let freed = !released.is_empty();
        release(released, cx);
        if freed {
            cx.notify();
        }
    }

    fn drain_and_pump(&mut self, cx: &mut Context<Self>) {
        self.pump_scheduled.store(false, Ordering::Release);
        let requested = {
            let mut pending = self
                .pending_requests
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            std::mem::take(&mut *pending)
        };
        for key in requested {
            if self.entries.contains_key(&key) {
                continue;
            }
            self.entries.insert(key.clone(), CoverEntry::Queued);
            self.queue.push_back(key);
        }
        self.pump(cx);
    }

    fn pump(&mut self, cx: &mut Context<Self>) {
        let slots = std::thread::available_parallelism()
            .map_or(2, |cores| cores.get() / 2)
            .clamp(2, MAX_IN_FLIGHT);
        while self.in_flight < slots {
            let Some(key) = self.queue.pop_back() else {
                return;
            };
            if !matches!(self.entries.get(&key), Some(CoverEntry::Queued)) {
                continue;
            }
            self.entries.insert(key.clone(), CoverEntry::Decoding);
            self.in_flight += 1;
            let generation = self.generation;
            let decode_task = cx.background_spawn({
                let (path, size) = key.clone();
                async move { decode(&path, size) }
            });
            cx.spawn(async move |this, cx| {
                let result = decode_task.await;
                let _ = this.update(cx, |covers, cx| {
                    covers.finish(key, generation, result, cx);
                    covers.pump(cx);
                });
            })
            .detach();
        }
    }

    fn finish(
        &mut self,
        key: Key,
        generation: u64,
        result: Option<RenderImage>,
        cx: &mut Context<Self>,
    ) {
        self.in_flight = self.in_flight.saturating_sub(1);
        if generation != self.generation {
            return;
        }
        let tick = self.access_tick.fetch_add(1, Ordering::Relaxed) + 1;
        let entry = match result {
            Some(image) => {
                let bytes = image.as_bytes(0).map_or(0, <[u8]>::len);
                self.bytes += bytes;
                CoverEntry::Ready {
                    image: Arc::new(image),
                    bytes,
                    used_tick: AtomicU64::new(tick),
                }
            }
            None => CoverEntry::Failed,
        };
        self.entries.insert(key, entry);
        self.evict(cx);
        cx.notify();
    }

    fn evict(&mut self, cx: &mut App) {
        while self.bytes > self.budget_bytes {
            let oldest = self
                .entries
                .iter()
                .filter_map(|(key, entry)| match entry {
                    CoverEntry::Ready { used_tick, .. } => {
                        Some((key, used_tick.load(Ordering::Relaxed)))
                    }
                    _ => None,
                })
                .min_by_key(|(_, tick)| *tick)
                .map(|(key, _)| key.clone());
            let Some(key) = oldest else {
                return;
            };
            if let Some(CoverEntry::Ready { image, bytes, .. }) = self.entries.remove(&key) {
                self.bytes = self.bytes.saturating_sub(bytes);
                release(vec![image], cx);
            }
        }
    }

    #[cfg(test)]
    fn ready_count(&self) -> usize {
        self.entries
            .values()
            .filter(|entry| matches!(entry, CoverEntry::Ready { .. }))
            .count()
    }
}

/// Frees decoded images and their GPU textures. `App::drop_image` only
/// reaches windows in the app's window map, and a window being updated
/// (the reader's own, whenever it navigates or clears inside a window
/// update) is taken out of that map until the update ends, so the drop
/// runs once the current effect cycle has returned every window.
fn release(images: Vec<Arc<RenderImage>>, cx: &mut App) {
    if images.is_empty() {
        return;
    }
    cx.defer(move |cx| {
        for image in images {
            cx.drop_image(image, None);
        }
    });
}

/// Returns the allocator's cached free pages to the system.
fn return_freed_memory() {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
        }
        // SAFETY: a null zone asks every zone to release what it can; goal 0
        // means as much as possible. It only frees unused pages.
        unsafe {
            malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
        }
    }
}

/// Decodes `path` and scales it to `size` with a filter that keeps slide text
/// legible, as the BGRA frame GPUI uploads.
fn decode(path: &Path, size: Size) -> Option<RenderImage> {
    let image = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    // Area averaging keeps slide text legible and, unlike the filtered
    // resizers, needs no full-size floating-point intermediate: those
    // transient buffers (tens of MB per frame) were what the allocator kept
    // cached after the reader closed.
    let mut data = match size {
        Size::Thumbnail(width) if width < image.width() => {
            let height = ((image.height() as u64 * width as u64) / image.width() as u64).max(1);
            let height = height as u32;
            match &image {
                DynamicImage::ImageRgb8(rgb) => {
                    DynamicImage::ImageRgb8(thumbnail(rgb, width, height)).into_rgba8()
                }
                DynamicImage::ImageRgba8(rgba) => thumbnail(rgba, width, height),
                other => thumbnail(&other.to_rgba8(), width, height),
            }
        }
        _ => image.into_rgba8(),
    };
    for pixel in data.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some(RenderImage::new([image::Frame::new(data)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnail_widths_round_up_to_shared_buckets() {
        assert_eq!(Size::thumbnail(1.), Size::Thumbnail(256));
        assert_eq!(Size::thumbnail(256.), Size::Thumbnail(256));
        assert_eq!(Size::thumbnail(257.), Size::Thumbnail(512));
        assert_eq!(Size::thumbnail(780.5), Size::Thumbnail(1024));
    }

    #[test]
    fn decoding_scales_to_the_bucket_and_keeps_the_aspect_ratio() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("frame.png");
        image::RgbaImage::from_pixel(1920, 1080, image::Rgba([10, 20, 30, 255]))
            .save(&path)
            .unwrap();
        let thumb = decode(&path, Size::Thumbnail(512)).unwrap();
        assert_eq!(thumb.size(0).width.0, 512);
        assert_eq!(thumb.size(0).height.0, 288);
        // BGRA, as GPUI uploads it.
        assert_eq!(&thumb.as_bytes(0).unwrap()[..4], &[30, 20, 10, 255]);
        let original = decode(&path, Size::Original).unwrap();
        assert_eq!(original.size(0).width.0, 1920);
        // A bucket wider than the image keeps its pixels.
        assert_eq!(
            decode(&path, Size::Thumbnail(4096))
                .unwrap()
                .size(0)
                .width
                .0,
            1920
        );
        assert!(decode(&dir.path().join("missing.png"), Size::Original).is_none());
        // A JPEG cut before its image data cannot be decoded.
        let jpeg = dir.path().join("frame.jpg");
        image::RgbImage::from_pixel(64, 36, image::Rgb([200, 100, 50]))
            .save(&jpeg)
            .unwrap();
        let bytes = std::fs::read(&jpeg).unwrap();
        let scan = bytes.windows(2).position(|w| w == [0xff, 0xda]).unwrap();
        std::fs::write(&jpeg, &bytes[..scan]).unwrap();
        assert!(decode(&jpeg, Size::thumbnail(256.)).is_none());
    }

    /// Draws its image while `shown`, and keeps it alive either way.
    struct Painted {
        image: Arc<RenderImage>,
        shown: bool,
    }

    impl gpui::Render for Painted {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            use gpui::{ParentElement as _, Styled as _};
            gpui::div().size(gpui::px(64.)).children(
                self.shown
                    .then(|| gpui::img(self.image.clone()).size(gpui::px(64.))),
            )
        }
    }

    #[gpui::test]
    fn clearing_inside_a_window_update_releases_that_windows_textures(
        cx: &mut gpui::TestAppContext,
    ) {
        let mut images = ReaderImages::default();
        let key = (PathBuf::from("frame.jpg"), Size::Original);
        let image = cx.update(|cx| {
            images.in_flight += 1;
            let frame = image::RgbaImage::new(32, 32);
            images.finish(
                key.clone(),
                images.generation,
                Some(RenderImage::new([image::Frame::new(frame)])),
                cx,
            );
            images.any_ready(&key.0).unwrap()
        });
        let window = cx.add_window(|_, _| Painted {
            image: image.clone(),
            shown: true,
        });
        cx.run_until_parked();
        let painted = window
            .update(cx, |_, window, _| window.has_image_atlas_entry(&image))
            .unwrap();
        assert!(painted);
        // The reader clears its cache while its own window is being updated.
        window.update(cx, |_, _, cx| images.clear(cx)).unwrap();
        cx.run_until_parked();
        // The engine keeps a texture the window still draws...
        let kept_while_drawn = window
            .update(cx, |_, window, _| window.has_image_atlas_entry(&image))
            .unwrap();
        assert!(kept_while_drawn);
        // ...and frees it on the first frame without it. The view still holds the
        // image, and one small frame is under the atlas budget, so only the release
        // reaching this window frees it.
        window
            .update(cx, |view, _, cx| {
                view.shown = false;
                cx.notify();
            })
            .unwrap();
        cx.run_until_parked();
        let still_painted = window
            .update(cx, |_, window, _| window.has_image_atlas_entry(&image))
            .unwrap();
        assert!(!still_painted);
    }

    #[gpui::test]
    fn eviction_keeps_recent_images_and_releases_old_ones(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let mut images = ReaderImages::default();
            let frame = || {
                RenderImage::new([image::Frame::new(image::RgbaImage::new(
                    4096, 4096, // 64 MiB each
                ))])
            };
            for index in 0..6 {
                images.next_frame();
                images.next_frame();
                images.in_flight += 1;
                images.finish(
                    (PathBuf::from(format!("{index}.jpg")), Size::Original),
                    images.generation,
                    Some(frame()),
                    cx,
                );
            }
            assert!(images.bytes <= BUDGET_BYTES);
            assert_eq!(images.ready_count(), 4);
            assert!(images.any_ready(Path::new("5.jpg")).is_some());
            assert!(images.any_ready(Path::new("0.jpg")).is_none());
            images.clear(cx);
            assert_eq!(images.ready_count(), 0);
            assert_eq!(images.bytes, 0);
        });
    }

    #[gpui::test]
    fn cover_images_downscale_serve_hits_read_only_and_evict_lru(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path_a = dir.path().join("a.png");
        let path_b = dir.path().join("b.png");
        let path_c = dir.path().join("c.png");
        for path in [&path_a, &path_b, &path_c] {
            image::RgbaImage::from_pixel(1024, 576, image::Rgba([20, 40, 60, 255]))
                .save(path)
                .unwrap();
        }
        // Each 256×144 BGRA thumbnail is 147,456 bytes; a 320 KiB budget holds at most 2.
        let covers = cx.new(|_| CoverImages::with_budget(320 * 1024));

        // First lookup queues decode without blocking; after executor parks, it is Ready & scaled.
        let first = cx.update(|cx| CoverImages::get(&covers, &path_a, Size::Thumbnail(256), cx));
        assert!(first.is_none());
        cx.run_until_parked();
        let ready_a = cx
            .update(|cx| CoverImages::get(&covers, &path_a, Size::Thumbnail(256), cx))
            .expect("cover a should be ready");
        assert_eq!(ready_a.size(0).width.0, 256);
        assert_eq!(ready_a.size(0).height.0, 144);

        // Load cover b, then touch cover a read-only so b becomes LRU, then load cover c.
        assert!(
            cx.update(|cx| CoverImages::get(&covers, &path_b, Size::Thumbnail(256), cx))
                .is_none()
        );
        cx.run_until_parked();
        assert!(
            cx.update(|cx| CoverImages::get(&covers, &path_a, Size::Thumbnail(256), cx))
                .is_some()
        );
        assert!(
            cx.update(|cx| CoverImages::get(&covers, &path_c, Size::Thumbnail(256), cx))
                .is_none()
        );
        cx.run_until_parked();

        cx.update(|cx| {
            let cache = covers.read(cx);
            assert!(cache.bytes <= 320 * 1024);
            assert_eq!(cache.ready_count(), 2);
            assert!(
                cache
                    .entries
                    .contains_key(&(path_a.clone(), Size::Thumbnail(256)))
            );
            assert!(
                cache
                    .entries
                    .contains_key(&(path_c.clone(), Size::Thumbnail(256)))
            );
            assert!(
                !cache
                    .entries
                    .contains_key(&(path_b.clone(), Size::Thumbnail(256)))
            );
        });
    }
}
