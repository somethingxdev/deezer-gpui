use crate::{
    NavSection, PlaybackQueue, PlaybackSnapshot, Track, audio::TrackEndReason, queue::Repeat,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_PAGES: usize = 64;

#[derive(Serialize, Deserialize)]
pub struct SavedPlayer {
    pub volume: f32,
    #[serde(default)]
    pub equalizer: crate::state::EqSettings,
    #[serde(default = "enabled")]
    pub prefer_flac: bool,
    #[serde(default = "enabled")]
    pub remember_queue: bool,
    #[serde(default)]
    pub flow_mood: Option<String>,
    #[serde(default)]
    repeat: Repeat,
    #[serde(default)]
    order: Option<Vec<usize>>,
    tracks: Arc<Vec<Track>>,
    index: Option<usize>,
    position_secs: f32,
}

fn enabled() -> bool {
    true
}

impl SavedPlayer {
    pub fn capture(
        queue: &PlaybackQueue,
        snap: &PlaybackSnapshot,
        volume: f32,
        prefer_flac: bool,
        remember_queue: bool,
        flow_mood: Option<&str>,
        equalizer: crate::state::EqSettings,
    ) -> Self {
        let (tracks, index) = if remember_queue {
            (queue.tracks().clone(), queue.current_source_index())
        } else {
            (Arc::default(), None)
        };
        let position_secs = if remember_queue
            && queue.is_current_play(snap.play_id)
            && snap.last_end_reason != Some(TrackEndReason::NaturalEof)
        {
            snap.position_secs
        } else {
            0.0
        };
        Self {
            volume,
            equalizer,
            prefer_flac,
            remember_queue,
            flow_mood: remember_queue
                .then(|| flow_mood.map(str::to_owned))
                .flatten(),
            repeat: queue.repeat,
            order: queue.order().map(|order| order[..tracks.len()].to_vec()),
            tracks,
            index,
            position_secs,
        }
    }

    pub fn restore(self, queue: &mut PlaybackQueue) -> Option<PlaybackSnapshot> {
        queue.repeat = self.repeat;
        let selected = self
            .index
            .filter(|_| self.remember_queue)
            .and_then(|idx| queue.select_from(&self.tracks, idx));
        if let Some(order) = self.order {
            queue.restore_order(order);
        }
        let (play_id, track) = selected?;
        let duration_secs = track.duration_secs as f32;
        let position_secs = if (0.0..duration_secs).contains(&self.position_secs) {
            self.position_secs
        } else {
            0.0
        };
        Some(PlaybackSnapshot {
            play_id,
            current_track: Some(Arc::new(track)),
            duration_secs,
            position_secs,
            ..Default::default()
        })
    }
}

pub fn account_dir(user_id: u64) -> Option<PathBuf> {
    Some(
        dirs::data_local_dir()?
            .join("deezer-gpui")
            .join(user_id.to_string()),
    )
}

pub fn autologin_path() -> Option<PathBuf> {
    Some(dirs::data_local_dir()?.join("deezer-gpui/autologin.json"))
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct UiPrefs {
    #[serde(default)]
    pub light_theme: bool,
}

pub fn load_ui_prefs() -> UiPrefs {
    dirs::data_local_dir()
        .map(|d| d.join("deezer-gpui/ui.json"))
        .and_then(|p| read(&p))
        .unwrap_or_default()
}

pub fn save_ui_prefs(prefs: &UiPrefs) {
    if let Some(path) = dirs::data_local_dir().map(|d| d.join("deezer-gpui/ui.json"))
        && save(&path, prefs).is_err()
    {
        tracing::warn!("ui_prefs_save_failed");
    }
}

pub fn autologin_allowed(path: &Path) -> bool {
    // Older installations only have a keyring entry.
    matches!(path.try_exists(), Ok(false)) || read(path) == Some(true)
}

pub fn block_autologin(path: &Path) -> io::Result<fs::File> {
    // std::fs::rename can replace an open marker on Windows while a keyring write is pending.
    let (marker, pending) = stage(path, &false)?.keep()?;
    if let Err(err) = fs::rename(&pending, path) {
        let _ = fs::remove_file(pending);
        return Err(err);
    }
    Ok(marker)
}

pub fn enable_autologin(mut marker: fs::File) -> io::Result<()> {
    // A logout in another instance replaces the file. Only update our own five-byte marker.
    io::Seek::rewind(&mut marker)?;
    io::Write::write_all(&mut marker, b"true\n")
}

pub fn page_path(dir: &Path, section: &NavSection) -> Option<PathBuf> {
    let name = match section {
        NavSection::Loved => "loved.json".to_owned(),
        NavSection::Playlist(id, _) => format!("playlist-{}.json", id.parse::<u64>().ok()?),
        NavSection::Album(id, ..) => format!("album-{id}.json"),
        _ => return None,
    };
    Some(dir.join("pages").join(name))
}

pub fn read<T: DeserializeOwned>(path: &Path) -> Option<T> {
    if fs::metadata(path).ok()?.len() > MAX_FILE_BYTES {
        return None;
    }
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn stage(path: &Path, data: &(impl Serialize + ?Sized)) -> io::Result<tempfile::NamedTempFile> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("missing parent"))?;
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    let bytes = serde_json::to_vec(data)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(io::Error::other("file too large"));
    }
    io::Write::write_all(&mut tmp, &bytes)?;
    Ok(tmp)
}

pub fn save(path: &Path, data: &(impl Serialize + ?Sized)) -> io::Result<()> {
    stage(path, data)?.persist(path)?;
    Ok(())
}

#[derive(Default, Clone)]
pub struct CacheRequest {
    cancelled: Arc<Mutex<bool>>,
}

impl CacheRequest {
    pub fn invalidate(&mut self) {
        *self.cancelled.lock().unwrap_or_else(|e| e.into_inner()) = true;
        *self = Self::default();
    }

    pub fn current(&self) -> bool {
        self.cancelled.lock().is_ok_and(|cancelled| !*cancelled)
    }

    pub fn save(&self, path: &Path, data: &(impl Serialize + ?Sized)) -> io::Result<bool> {
        if !self.current() {
            return Ok(false);
        }
        let tmp = stage(path, data)?;
        // Only the final atomic rename must be serialized with navigation.
        let cancelled = self
            .cancelled
            .lock()
            .map_err(|_| io::Error::other("cache lock"))?;
        if *cancelled {
            return Ok(false);
        }
        tmp.persist(path)?;
        Ok(true)
    }
}

pub fn cache_page(path: &Path, tracks: &[Track], request: &CacheRequest) {
    // Let a committed eviction finish before the next worker replaces a page.
    static WRITER: Mutex<()> = Mutex::new(());
    let _writer = WRITER.lock().unwrap_or_else(|e| e.into_inner());
    match request.save(path, tracks) {
        Ok(true) => {}
        Ok(false) => return,
        Err(_) => {
            tracing::warn!("page_cache_write_failed");
            return;
        }
    }
    let Some(entries) = path.parent().and_then(|dir| fs::read_dir(dir).ok()) else {
        return;
    };
    let mut pages: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension()? != "json" {
                return None;
            }
            Some((entry.metadata().ok()?.modified().ok()?, path))
        })
        .collect();
    if pages.len() > MAX_PAGES {
        pages.sort_unstable();
        let excess = pages.len() - MAX_PAGES;
        for (_, old) in pages.into_iter().filter(|(_, p)| p != path).take(excess) {
            let _ = fs::remove_file(old);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deezer::parse_gw_track;
    use serde_json::json;

    #[test]
    fn replay_restores_duplicate_index_and_position_without_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("player.json");
        let a = parse_gw_track(&json!({"SNG_ID":1,"DURATION":100,"TRACK_TOKEN":"secret",
            "MEDIA":[{"HREF":"https://private"}]}))
        .unwrap();
        let b = parse_gw_track(&json!({"SNG_ID":2})).unwrap();
        let mut queue = PlaybackQueue::new();
        let (play_id, _) = queue
            .select_from(&Arc::new(vec![a.clone(), a, b]), 1)
            .unwrap();
        let mut snap = PlaybackSnapshot {
            play_id,
            position_secs: 42.5,
            ..Default::default()
        };
        save(
            &path,
            &SavedPlayer::capture(
                &queue,
                &snap,
                0.35,
                false,
                true,
                Some("chill"),
                Default::default(),
            ),
        )
        .unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("secret") && !text.contains("private"));
        let saved: SavedPlayer = read(&path).unwrap();
        assert_eq!(saved.volume, 0.35);
        assert_eq!(saved.flow_mood.as_deref(), Some("chill"));
        let mut restored = PlaybackQueue::new();
        let s = saved.restore(&mut restored).unwrap();
        assert!(!s.is_playing && !s.is_loading);
        assert_eq!(s.position_secs, 42.5);
        assert_eq!(s.current_track.unwrap().id, "1");
        assert_eq!(restored.next_track().unwrap().1.id, "2");
        snap.last_end_reason = Some(TrackEndReason::NaturalEof);
        save(
            &path,
            &SavedPlayer::capture(&queue, &snap, 0.0, true, true, None, Default::default()),
        )
        .unwrap();
        assert_eq!(read::<SavedPlayer>(&path).unwrap().position_secs, 0.0);
    }

    #[test]
    fn saved_shuffle_restores_the_exact_order_and_can_forget_tracks() {
        let tracks =
            [1, 1, 2, 3].map(|id| parse_gw_track(&json!({"SNG_ID":id,"DURATION":100})).unwrap());
        let mut q = PlaybackQueue::new();
        let (play_id, _) = q.select_from(&Arc::new(Vec::from(tracks)), 1).unwrap();
        q.repeat = Repeat::All;
        q.restore_order(vec![3, 0, 1, 2]);
        let snap = PlaybackSnapshot {
            play_id,
            position_secs: 42.,
            ..Default::default()
        };
        let mut eq = crate::state::EqSettings {
            enabled: true,
            use_b: true,
            ..Default::default()
        };
        eq.profiles[1].bands[0].db = 3.5;
        for remember in [true, false] {
            let bytes = serde_json::to_vec(&SavedPlayer::capture(
                &q,
                &snap,
                0.6,
                false,
                remember,
                Some("focus"),
                eq,
            ))
            .unwrap();
            let saved: SavedPlayer = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(saved.equalizer, eq);
            assert!(!saved.prefer_flac);
            assert_eq!(saved.remember_queue, remember);
            assert_eq!(saved.flow_mood.as_deref(), remember.then_some("focus"));
            let mut restored = PlaybackQueue::new();
            let state = saved.restore(&mut restored);
            assert_eq!(restored.repeat, Repeat::All);
            if remember {
                assert_eq!(state.unwrap().position_secs, 42.);
                assert_eq!(restored.order(), q.order());
                assert_eq!(restored.position(), Some(2));
                assert_eq!(restored.next_track().unwrap().1.id, "2");
            } else {
                assert!(state.is_none());
                assert_eq!(restored.len(), 0);
                assert_eq!(restored.order(), Some([].as_slice()));
            }
        }
    }

    #[test]
    fn legacy_state_and_malformed_order_fall_back_to_source_order() {
        let track = parse_gw_track(&json!({"SNG_ID":1})).unwrap();
        let mut old =
            json!({"tracks": [track, track], "index":1, "position_secs":0., "volume":0.5});
        for order in [
            None,
            Some(json!([0, 0])),
            Some(json!([2, 0])),
            Some(json!([])),
        ] {
            if let Some(order) = order {
                old["order"] = order;
            }
            let saved: SavedPlayer = serde_json::from_value(old.clone()).unwrap();
            assert!(saved.prefer_flac && saved.remember_queue);
            assert_eq!(saved.equalizer.active(), None);
            let mut q = PlaybackQueue::new();
            saved.restore(&mut q).unwrap();
            assert_eq!(q.position(), Some(1));
            assert_eq!(q.order(), None);
        }
    }

    #[test]
    fn full_size_queue_shares_tracks_and_restores_the_last_duplicate() {
        let track = parse_gw_track(&json!({"SNG_ID":7, "DURATION":180})).unwrap();
        let tracks = Arc::new(vec![track; 20_000]);
        let mut queue = PlaybackQueue::new();
        queue.select_from(&tracks, 19_999).unwrap();
        let saved = SavedPlayer::capture(
            &queue,
            &PlaybackSnapshot::default(),
            0.8,
            true,
            true,
            None,
            Default::default(),
        );
        assert!(Arc::ptr_eq(&tracks, &saved.tracks));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("player.json");
        save(&path, &saved).unwrap();
        read::<SavedPlayer>(&path)
            .unwrap()
            .restore(&mut queue)
            .unwrap();
        assert_eq!(queue.current_source_index(), Some(19_999));
        assert!(queue.next_track().is_none());
    }

    #[test]
    fn eviction_keeps_the_just_written_page() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..MAX_PAGES {
            fs::write(dir.path().join(format!("playlist-{i}.json")), "[]").unwrap();
        }
        let path = dir.path().join("loved.json");
        cache_page(&path, &[], &CacheRequest::default());
        assert!(path.exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), MAX_PAGES);
    }

    #[test]
    fn pages_are_separate_and_invalid_files_are_cache_misses() {
        let dir = tempfile::tempdir().unwrap();
        let page = NavSection::Playlist("42".into(), "x".into());
        let path = page_path(dir.path(), &page).unwrap();
        let track =
            parse_gw_track(&json!({"SNG_ID":7,"ALB_ID":"42","TRACK_TOKEN":"secret"})).unwrap();
        let mut request = CacheRequest::default();
        let stale = request.clone();
        request.invalidate();
        cache_page(&path, &[track], &request);
        cache_page(&path, &[], &stale);
        let tracks: Arc<Vec<Track>> = read(&path).unwrap();
        assert_eq!(tracks[0].album_id, Some(42));
        assert!(tracks[0].track_token.is_empty());
        assert_ne!(
            path,
            page_path(
                dir.path(),
                &NavSection::Album(42, "x".into(), String::new())
            )
            .unwrap()
        );
        assert!(
            page_path(
                dir.path(),
                &NavSection::Playlist("../".into(), String::new())
            )
            .is_none()
        );
        assert!(
            page_path(
                dir.path(),
                &NavSection::Search("query".into(), crate::deezer::SearchKind::Tracks)
            )
            .is_none()
        );
        fs::write(&path, b"[").unwrap();
        assert!(read::<Vec<Track>>(&path).is_none());
    }
}
