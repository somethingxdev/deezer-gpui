use crate::BackendEvent;
use crate::deezer::{DeezerClient, index_and_prune_cover_cache, parse_cover_key};
use futures::channel::mpsc::UnboundedSender;
use gpui_kit::{
    App, AppContext as _, Entity, ImageCache, ImageCacheError, ImageCacheItem, RenderImage,
    Resource, Window, hash,
};
use indexmap::IndexMap;
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

const COVER_WORKER_COUNT: usize = 3;
const MAX_CACHED_COVERS: usize = 500;
const MAX_GPU_IMAGES: usize = 192;
const COVER_PRUNE_BATCH: usize = 25;
pub(crate) const MAX_COVERS_IN_FLIGHT: usize = 12;

/// Single app-wide bounded LRU GPU texture cache so scrolling `uniform_list` never
/// destroys and re-decodes visible artwork while still capping VRAM usage.
pub(crate) struct CoverImageCache {
    entries: IndexMap<u64, ImageCacheItem, FxBuildHasher>,
    max_entries: usize,
}

impl CoverImageCache {
    pub(crate) fn new(cx: &mut App) -> Entity<Self> {
        let entity = cx.new(|_| Self {
            entries: IndexMap::with_hasher(FxBuildHasher),
            max_entries: MAX_GPU_IMAGES,
        });
        cx.observe_release(&entity, |cache, cx| {
            for (_, item) in std::mem::take(&mut cache.entries) {
                if let Some(Ok(image)) = item.get() {
                    cx.drop_image(image, None);
                }
            }
        })
        .detach();
        entity
    }

    pub(crate) fn remove_path(&mut self, path: &Path, window: &mut Window, cx: &mut App) {
        let key = hash(&Resource::Path(path.into()));
        if let Some((_, item)) = self.entries.shift_remove_entry(&key)
            && let Some(Ok(image)) = item.get()
        {
            cx.drop_image(image, Some(window));
        }
    }

    pub(crate) fn clear(&mut self, window: &mut Window, cx: &mut App) {
        for (_, item) in std::mem::take(&mut self.entries) {
            if let Some(Ok(image)) = item.get() {
                cx.drop_image(image, Some(window));
            }
        }
    }
}

impl ImageCache for CoverImageCache {
    fn load(
        &mut self,
        resource: &Resource,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        let key = hash(resource);
        if let Some(pos) = self.entries.get_index_of(&key) {
            let last = self.entries.len() - 1;
            if pos < last {
                self.entries.move_index(pos, last);
            }
            return self.entries[last].use_image(window);
        }
        while self.entries.len() >= self.max_entries {
            if let Some((_, old)) = self.entries.shift_remove_index(0)
                && let Some(Ok(image)) = old.get()
            {
                cx.drop_image(image, Some(window));
            }
        }
        let item = ImageCacheItem::new(resource, cx);
        let result = item.use_image(window);
        self.entries.insert(key, item);
        result
    }
}

/// Tracks in-flight cover fetches and exponential retry cooldowns after failures
/// so 404/offline covers never trigger an infinite re-fetch storm.
pub(crate) struct CoverFetchTracker {
    in_flight: FxHashSet<String>,
    retry_state: FxHashMap<String, (u32, Instant)>,
    max_in_flight: usize,
}

impl CoverFetchTracker {
    pub(crate) fn new(max_in_flight: usize) -> Self {
        Self {
            in_flight: FxHashSet::default(),
            retry_state: FxHashMap::default(),
            max_in_flight,
        }
    }

    pub(crate) fn in_flight_len(&self) -> usize {
        self.in_flight.len()
    }

    fn retry_delay_for_attempt(attempt: u32) -> Duration {
        let shift = attempt.saturating_sub(1).min(3);
        Duration::from_secs(15 << shift)
    }

    pub(crate) fn try_schedule(&mut self, cover_id: &str, now: Instant) -> bool {
        if self.in_flight.len() >= self.max_in_flight
            || self.in_flight.contains(cover_id)
            || parse_cover_key(cover_id.strip_prefix("thumb/").unwrap_or(cover_id)).is_none()
        {
            return false;
        }
        if let Some((_, retry_at)) = self.retry_state.get(cover_id)
            && now < *retry_at
        {
            return false;
        }
        self.in_flight.insert(cover_id.to_string());
        true
    }

    pub(crate) fn on_done(&mut self, cover_id: &str, succeeded: bool, now: Instant) {
        self.in_flight.remove(cover_id);
        if succeeded {
            self.retry_state.remove(cover_id);
        } else {
            let attempts = self
                .retry_state
                .get(cover_id)
                .map(|(n, _)| n.saturating_add(1))
                .unwrap_or(1);
            if attempts == 1
                && self.retry_state.len() >= MAX_CACHED_COVERS
                && let Some((id, _)) = self.retry_state.iter().min_by_key(|(_, (_, at))| *at)
            {
                self.retry_state.remove(&id.clone());
            }
            let delay = Self::retry_delay_for_attempt(attempts);
            self.retry_state
                .insert(cover_id.to_string(), (attempts, now + delay));
        }
    }
}

pub(crate) enum CoverTask {
    Fetch(String),
    Touch(Vec<String>),
}

fn touch_covers(files: &mut IndexMap<String, PathBuf>, keys: &[String]) {
    let last = files.len().saturating_sub(1);
    for key in keys {
        if let Some(pos) = files.get_index_of(key)
            && pos < last
        {
            files.move_index(pos, last);
        }
    }
}

fn record_cover(files: &mut IndexMap<String, PathBuf>, cover_id: &str, path: &Path) -> Vec<String> {
    if let Some(pos) = files.get_index_of(cover_id) {
        let last = files.len() - 1;
        files[pos] = path.to_owned();
        if pos < last {
            files.move_index(pos, last);
        }
    } else {
        files.insert(cover_id.to_owned(), path.to_owned());
    }
    if files.len() <= MAX_CACHED_COVERS {
        return Vec::new();
    }
    files
        .drain(..COVER_PRUNE_BATCH)
        .map(|(id, path)| {
            if let Err(error) = fs::remove_file(path)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!(%error, "cover_eviction_failed");
            }
            id
        })
        .collect()
}

pub(crate) fn start_cover_workers(client: Arc<DeezerClient>, tx: UnboundedSender<BackendEvent>) {
    let files: IndexMap<String, PathBuf> = index_and_prune_cover_cache(MAX_CACHED_COVERS)
        .into_iter()
        .collect();
    let index = files.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    let files = Arc::new(Mutex::new(files));
    let (work_tx, work_rx) = mpsc::channel::<CoverTask>();
    let shared_rx = Arc::new(Mutex::new(work_rx));
    let mut started = false;
    for idx in 0..COVER_WORKER_COUNT {
        let rx = shared_rx.clone();
        let client = client.clone();
        let tx = tx.clone();
        let files = files.clone();
        match thread::Builder::new()
            .name(format!("cover-worker-{idx}"))
            .spawn(move || {
                while let Some(task) = rx.lock().ok().and_then(|rx| rx.recv().ok()) {
                    match task {
                        CoverTask::Touch(keys) => {
                            if let Ok(mut files) = files.lock() {
                                touch_covers(&mut files, &keys);
                            }
                        }
                        CoverTask::Fetch(cover_id) => {
                            let path = client.ensure_cover_cached(&cover_id);
                            // Publish evictions in the same order as the disk changes.
                            let Ok(mut files) = files.lock() else { break };
                            let evicted = path
                                .as_deref()
                                .map(|p| record_cover(&mut files, &cover_id, p))
                                .unwrap_or_default();
                            if tx
                                .unbounded_send(BackendEvent::CoverFetchDone {
                                    cover_id,
                                    path,
                                    evicted,
                                })
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                }
            }) {
            Ok(_) => started = true,
            Err(error) => tracing::warn!(%error, "cover_worker_start_failed"),
        }
    }
    let _ = tx.unbounded_send(BackendEvent::CoversIndexed {
        index,
        pool: started.then_some(work_tx),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cover_fetch_tracker_bounds_in_flight_and_applies_retry_backoff() {
        let mut tracker = CoverFetchTracker::new(2);
        let t0 = Instant::now();

        assert!(!tracker.try_schedule("thumb/../bad", t0));
        assert!(tracker.try_schedule("c1", t0));
        assert!(!tracker.try_schedule("c1", t0)); // duplicate in-flight
        assert!(tracker.try_schedule("c2", t0));
        assert!(!tracker.try_schedule("c3", t0)); // capped at max_in_flight = 2

        // c1 fails -> must NOT be immediately retried (prevents retry storm on 404/offline)
        tracker.on_done("c1", false, t0);
        assert!(!tracker.try_schedule("c1", t0));
        assert!(!tracker.try_schedule("c1", t0 + Duration::from_secs(14)));

        // After 15s backoff expires, retry is allowed
        let t1 = t0 + Duration::from_secs(15);
        assert!(tracker.try_schedule("c1", t1));

        // Second failure doubles backoff to 30s
        tracker.on_done("c1", false, t1);
        assert!(!tracker.try_schedule("c1", t1 + Duration::from_secs(29)));
        let t2 = t1 + Duration::from_secs(30);
        assert!(tracker.try_schedule("c1", t2));

        // Success clears backoff state
        tracker.on_done("c1", true, t2);
        assert!(tracker.try_schedule("c3", t2));
        assert!(tracker.retry_state.is_empty());
    }

    #[test]
    fn cover_retries_stay_bounded_offline() {
        let mut tracker = CoverFetchTracker::new(1);
        let now = Instant::now();
        for i in 0..=MAX_CACHED_COVERS {
            let id = format!("thumb/artist:{i}");
            assert!(tracker.try_schedule(&id, now));
            tracker.on_done(&id, false, now);
        }
        assert_eq!(tracker.retry_state.len(), MAX_CACHED_COVERS);
    }

    #[test]
    fn cover_501_evicts_old_files_and_returns_their_keys() {
        let dir = tempfile::tempdir().unwrap();
        let mut files = IndexMap::new();
        for i in 0..=MAX_CACHED_COVERS {
            let id = i.to_string();
            let path = dir.path().join(format!("{id}_500.jpg"));
            fs::write(&path, []).unwrap();
            let evicted = record_cover(&mut files, &id, &path);
            if i < MAX_CACHED_COVERS {
                assert!(evicted.is_empty());
            } else {
                assert_eq!(evicted.len(), COVER_PRUNE_BATCH);
                assert_eq!(evicted[0], "0");
                assert_eq!(files.len() + evicted.len(), MAX_CACHED_COVERS + 1);
            }
        }
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), files.len());
        assert!(files.values().all(|path| path.exists()));
    }

    #[test]
    fn touching_active_covers_protects_them_from_eviction() {
        let dir = tempfile::tempdir().unwrap();
        let mut files = IndexMap::new();
        for i in 0..MAX_CACHED_COVERS {
            let id = i.to_string();
            let path = dir.path().join(format!("{id}_500.jpg"));
            fs::write(&path, []).unwrap();
            assert!(record_cover(&mut files, &id, &path).is_empty());
        }
        touch_covers(&mut files, &["0".into(), "1".into()]);
        let extra = dir.path().join("extra_500.jpg");
        fs::write(&extra, []).unwrap();
        let evicted = record_cover(&mut files, "extra", &extra);
        assert_eq!(evicted.len(), COVER_PRUNE_BATCH);
        assert!(!evicted.iter().any(|id| id == "0" || id == "1"));
        assert!(dir.path().join("0_500.jpg").exists());
        assert!(dir.path().join("1_500.jpg").exists());
    }
}
