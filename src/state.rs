use crate::audio::{self, PlaybackSnapshot};
use crate::deezer::{
    AlbumSummary, ArtistPage, ArtistSummary, CollectionInfo, HomeFeed, HomeShelf, Lyrics,
    PlaylistSummary, SearchKind, SearchResults, Track, UserSession, default_flow_moods,
};
use crate::queue::{FlowRefill, PlaybackQueue};
use indexmap::IndexMap;
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::Arc;

pub(crate) const MAX_STREAM_REQUESTS: usize = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NavSection {
    Home,
    Channel(String, String),
    Loved,
    History,
    Playlists,
    Albums,
    Artists,
    PickArtists(u64, String),
    Playlist(String, String),
    Album(u64, String, String),
    Artist(u64, String),
    SmartTracklist(String, String),
    Radio(String, String),
    ArtistRadio(u64, String, String),
    TrackRadio(u64, String, String),
    Flow(String, String),
    Search(String, SearchKind),
}

impl NavSection {
    pub(crate) fn explore() -> Self {
        Self::Channel("channels/explore/explore-tab".into(), "Explore".into())
    }

    pub(crate) fn new_releases() -> Self {
        Self::Channel("channels/new".into(), "New releases".into())
    }
}

#[derive(Default)]
pub(crate) struct AuthState {
    pub(crate) session: Option<UserSession>,
    pub(crate) is_logging_in: bool,
    pub(crate) webview_busy: bool,
    pub(crate) login_error: Option<String>,
    pub(crate) logout_unconfirmed: bool,
}

#[derive(Default)]
pub(crate) struct ArtistPicker {
    pub results: Vec<ArtistSummary>,
    pub selected: IndexMap<u64, ArtistSummary>,
    pub reviewing: bool,
    pub remaining: usize,
    pub save_failed: bool,
}

impl ArtistPicker {
    pub fn visible(&self, index: usize) -> Option<&ArtistSummary> {
        if self.reviewing {
            self.selected.get_index(index).map(|(_, artist)| artist)
        } else {
            self.results.get(index)
        }
    }

    pub fn toggle(&mut self, artist: ArtistSummary) {
        if self.remaining != 0 {
            return;
        }
        self.save_failed = false;
        if self.selected.shift_remove(&artist.id).is_none() {
            self.selected.insert(artist.id, artist);
        }
        if self.selected.is_empty() {
            self.reviewing = false;
        }
    }
}

pub(crate) struct HistoryEntry {
    pub section: NavSection,
    pub offset: f32,
    pub filter: String,
    pub search: Option<Arc<SearchResults>>,
    pub artist_tab: usize,
    pub album_filter: usize,
    pub newest: bool,
    pub channel_offsets: FxHashMap<usize, usize>,
}

#[derive(Default)]
pub(crate) struct Suggestions {
    pub requests: crate::navigation::Navigation,
    pub query: String,
    pub tracks: Vec<Track>,
    pub selected: Option<usize>,
    pub loading: bool,
    pub failed: bool,
}

impl Suggestions {
    pub fn reset(&mut self, query: &str) {
        self.requests.cancel();
        self.query.clear();
        self.tracks.clear();
        self.selected = None;
        self.failed = false;
        let q = query.trim();
        self.loading = q.chars().nth(1).is_some();
        if self.loading {
            self.query.push_str(q);
        }
    }

    pub fn step(&mut self, down: bool) {
        let count = self.tracks.len();
        if count > 0 {
            self.selected = Some(match (self.selected, down) {
                (Some(i), true) => (i + 1) % count,
                (Some(i), false) => (i + count - 1) % count,
                (None, true) => 0,
                (None, false) => count - 1,
            });
        }
    }
}

pub(crate) struct LibraryState {
    pub suggestions: Suggestions,
    pub(crate) active_section: NavSection,
    pub(crate) nav_back: Vec<HistoryEntry>,
    pub(crate) nav_forward: Vec<HistoryEntry>,
    pub(crate) home_feed: HomeFeed,
    pub(crate) home_shelf_offsets: FxHashMap<usize, usize>,
    pub(crate) channel_shelves: Vec<HomeShelf>,
    pub(crate) channel_offsets: FxHashMap<usize, usize>,
    pub(crate) is_loading_home: bool,
    pub(crate) selected_flow_mood: usize,
    pub(crate) loading_playlists: bool,
    pub(crate) saving_playlist: bool,
    pub(crate) search: Arc<SearchResults>,
    pub(crate) collection: Option<Box<CollectionInfo>>,
    pub(crate) playlists: Vec<PlaylistSummary>,
    pub(crate) albums: Vec<AlbumSummary>,
    pub(crate) artists: Vec<ArtistSummary>,
    pub(crate) picker: ArtistPicker,
    pub(crate) artist_page: Option<Box<ArtistPage>>,
    pub(crate) artist_tab: usize,
    pub(crate) artist_album_sort_newest: bool,
    pub(crate) artist_album_filter: usize,
    pub(crate) artist_album_indices: Vec<usize>,
    pub(crate) tracks: Arc<Vec<Track>>,
    pub(crate) tracklist_seconds: u64,
    pub(crate) is_loading_tracks: bool,
    pub(crate) status_error: Option<String>,
    pub(crate) track_filter: String,
    pub(crate) filtered_tracks: Option<Arc<Vec<usize>>>,
    pub(crate) reset_track_filter_input: bool,
    pub(crate) liked_tracks: FxHashSet<String>,
    pub(crate) liked_albums: FxHashSet<u64>,
    pub(crate) liked_artists: FxHashSet<u64>,
    pub(crate) like_pulse: Option<(String, u64)>,
    pub(crate) like_pulse_seq: u64,
}

impl Default for LibraryState {
    fn default() -> Self {
        Self {
            active_section: NavSection::Home,
            suggestions: Suggestions::default(),
            nav_back: Vec::new(),
            nav_forward: Vec::new(),
            home_feed: HomeFeed {
                moods: default_flow_moods(),
                shelves: Vec::new(),
            },
            home_shelf_offsets: FxHashMap::default(),
            channel_shelves: Vec::new(),
            channel_offsets: FxHashMap::default(),
            is_loading_home: false,
            selected_flow_mood: 0,
            loading_playlists: false,
            saving_playlist: false,
            search: Arc::default(),
            collection: None,
            playlists: Vec::new(),
            albums: Vec::new(),
            artists: Vec::new(),
            picker: ArtistPicker::default(),
            artist_page: None,
            artist_tab: 0,
            artist_album_sort_newest: false,
            artist_album_filter: 0,
            artist_album_indices: Vec::new(),
            tracks: Arc::default(),
            tracklist_seconds: 0,
            is_loading_tracks: false,
            status_error: None,
            track_filter: String::new(),
            filtered_tracks: None,
            reset_track_filter_input: false,
            liked_tracks: FxHashSet::default(),
            liked_albums: FxHashSet::default(),
            liked_artists: FxHashSet::default(),
            like_pulse: None,
            like_pulse_seq: 0,
        }
    }
}

impl LibraryState {
    pub fn history_entry(&self, offset: f32) -> HistoryEntry {
        HistoryEntry {
            section: self.active_section.clone(),
            offset,
            filter: self.track_filter.clone(),
            search: matches!(self.active_section, NavSection::Search(..))
                .then(|| self.search.clone()),
            artist_tab: self.artist_tab,
            album_filter: self.artist_album_filter,
            newest: self.artist_album_sort_newest,
            channel_offsets: self.channel_offsets.clone(),
        }
    }

    pub fn artist_added(&mut self, id: u64, success: bool) {
        let picker = &mut self.picker;
        picker.remaining -= 1;
        if success {
            if let Some(artist) = picker.selected.shift_remove(&id)
                && self.liked_artists.insert(id)
            {
                self.artists.insert(0, artist);
            }
        } else {
            picker.save_failed = true;
        }
        if picker.remaining == 0 {
            picker.reviewing = !picker.selected.is_empty();
        }
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum PlayAction {
    Pause,
    WaitFlow,
    Retry {
        id: u64,
        track: Box<Track>,
        seek_secs: f32,
    },
    ToggleAudio,
    ResumeAudio,
    None,
}

#[derive(Default)]
pub(crate) enum LyricsStatus {
    #[default]
    Missing,
    Loading,
    Ready(Lyrics),
    Failed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PlayerView {
    #[default]
    Library,
    Cover,
    Lyrics,
}

#[derive(Default)]
pub(crate) struct LyricsState {
    track_id: String,
    pub status: LyricsStatus,
    pub active: Option<usize>,
    pub reading: bool,
}

impl LyricsState {
    // One request at a time; when it finishes we check the latest track again.
    pub fn begin_load(&mut self, view: PlayerView, track_id: &str) -> bool {
        if view != PlayerView::Lyrics
            || self.track_id == track_id
            || matches!(self.status, LyricsStatus::Loading)
        {
            return false;
        }
        track_id.clone_into(&mut self.track_id);
        self.status = LyricsStatus::Loading;
        self.active = None;
        self.reading = false;
        true
    }

    pub fn retry(&mut self) {
        if matches!(self.status, LyricsStatus::Failed) {
            self.track_id.clear();
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct EqSettings {
    pub enabled: bool,
    pub use_b: bool,
    pub profiles: [audio::equalizer::Profile; 2],
}

impl EqSettings {
    pub fn active(&self) -> Option<audio::equalizer::Profile> {
        self.enabled.then_some(self.profiles[self.use_b as usize])
    }
}

pub(crate) struct PlaybackState {
    pub(crate) view: PlayerView,
    pub(crate) equalizer: EqSettings,
    pub(crate) lyrics: LyricsState,
    pub(crate) queue: PlaybackQueue,
    pub(crate) snap: PlaybackSnapshot,
    pub(crate) active_flow_mood_id: Option<String>,
    pub(crate) is_loading_flow: bool,
    pub(crate) flow_request: u64,
    pub(crate) flow_refill: FlowRefill,
    pub(crate) restored: bool,
    pub(crate) volume: f32,
    pub(crate) volume_before_mute: f32,
    pub(crate) prefer_flac: bool,
    pub(crate) remember_queue: bool,
    pub(crate) preloaded_for: Option<(u64, u64)>,
    pub(crate) seeking_play: Option<u64>,
}

impl PlaybackState {
    pub(crate) fn new() -> Self {
        Self {
            view: PlayerView::Library,
            equalizer: EqSettings::default(),
            lyrics: LyricsState::default(),
            queue: PlaybackQueue::new(),
            snap: PlaybackSnapshot::default(),
            active_flow_mood_id: None,
            is_loading_flow: false,
            flow_request: 0,
            flow_refill: FlowRefill::default(),
            restored: false,
            volume: 0.8,
            volume_before_mute: 0.8,
            prefer_flac: true,
            remember_queue: true,
            preloaded_for: None,
            seeking_play: None,
        }
    }

    pub(crate) fn reset_for_logout(&mut self) -> u64 {
        let epoch = self.queue.reset_for_auth_change();
        self.view = PlayerView::Library;
        self.equalizer = EqSettings::default();
        self.lyrics = LyricsState::default();
        self.snap = PlaybackSnapshot::default();
        self.active_flow_mood_id = None;
        self.is_loading_flow = false;
        self.flow_request += 1;
        self.flow_refill = FlowRefill::default();
        self.restored = false;
        self.preloaded_for = None;
        self.seeking_play = None;
        epoch
    }

    pub(crate) fn select_paused(&mut self, play_id: u64, track: Track) {
        self.restored = true;
        self.snap = PlaybackSnapshot {
            play_id,
            duration_secs: track.duration_secs as f32,
            current_track: Some(Arc::new(track)),
            ..Default::default()
        };
    }

    pub(crate) fn should_preload_next(&self, snap: &PlaybackSnapshot, resolving: usize) -> bool {
        snap.is_playing
            && !snap.is_loading
            && snap.duration_secs > 5.0
            && (snap.duration_secs - snap.position_secs) <= 12.0
            && resolving < MAX_STREAM_REQUESTS
            && self.queue.is_current_play(snap.play_id)
            && self.preloaded_for != Some((snap.play_id, snap.boundary_cancels))
    }

    pub(crate) fn decide_play_action(&mut self, toggle: bool) -> PlayAction {
        if self.flow_refill.waiting || self.snap.is_playing {
            if toggle {
                PlayAction::Pause
            } else {
                PlayAction::None
            }
        } else if self.active_flow_mood_id.is_some()
            && self.snap.last_end_reason == Some(audio::TrackEndReason::NaturalEof)
            && self.queue.is_current_play(self.snap.play_id)
        {
            PlayAction::WaitFlow
        } else if (self.restored || self.snap.needs_reload)
            && let Some((id, track)) = self.queue.retry_current(self.snap.play_id)
        {
            PlayAction::Retry {
                id,
                track: Box::new(track),
                seek_secs: self.snap.position_secs,
            }
        } else if toggle {
            PlayAction::ToggleAudio
        } else {
            PlayAction::ResumeAudio
        }
    }

    pub(crate) fn reconcile_gapless_advances(
        &mut self,
        new_snap: &mut PlaybackSnapshot,
    ) -> (Vec<Arc<Track>>, bool) {
        let mut advanced = Vec::new();
        for adv in std::mem::take(&mut new_snap.gapless_advances) {
            if self
                .queue
                .commit_gapless_advance(adv.from_play_id, adv.to_play_id, &adv.track)
            {
                advanced.push(adv.track);
            } else if self.queue.is_current_play(adv.from_play_id) {
                // A queue edit crossed the output boundary before CancelPreload arrived.
                let resume = new_snap.is_playing || new_snap.finished_track.is_some();
                *new_snap = self.snap.clone();
                new_snap.is_playing = false;
                new_snap.position_secs = 0.;
                new_snap.last_end_reason = Some(audio::TrackEndReason::NaturalEof);
                new_snap.finished_track = resume.then_some(adv.from_play_id);
                return (advanced, true);
            }
        }
        (advanced, false)
    }
}

#[cfg(test)]
mod tests {
    use super::{PlayAction, PlaybackState};
    use crate::audio::{GaplessAdvance, PlaybackSnapshot, TrackEndReason};
    use crate::deezer::parse_gw_track;
    use serde_json::json;
    use std::sync::Arc;

    #[test]
    fn history_preserves_filter_scroll_and_search_without_copying_results() {
        use super::{LibraryState, NavSection, SearchKind};
        let mut lib = LibraryState {
            active_section: NavSection::Playlist("7".into(), "Mix".into()),
            track_filter: "Кино".into(),
            ..Default::default()
        };
        lib.nav_back.push(lib.history_entry(-820.5));
        lib.track_filter.clear();
        lib.active_section = NavSection::Search("songs".into(), SearchKind::Tracks);
        Arc::make_mut(&mut lib.search).query = "songs".into();
        let search = lib.history_entry(-123.);
        assert!(Arc::ptr_eq(search.search.as_ref().unwrap(), &lib.search));
        lib.nav_forward.push(search);
        Arc::make_mut(&mut lib.search).query = "new".into();
        assert_eq!(lib.nav_forward[0].search.as_ref().unwrap().query, "songs");
        assert_eq!(lib.nav_back[0].filter, "Кино");
        assert_eq!(lib.nav_back[0].offset, -820.5);
        lib = LibraryState::default();
        assert!(lib.nav_back.is_empty() && lib.nav_forward.is_empty());
    }

    #[test]
    fn equalizer_profiles_are_isolated_across_logout() {
        let mut pb = PlaybackState::new();
        pb.equalizer.enabled = true;
        pb.equalizer.profiles[0].bands[1].db = 4.;
        assert_eq!(pb.equalizer.active().unwrap().bands[1].db, 4.);
        pb.equalizer.use_b = true;
        assert_eq!(pb.equalizer.active().unwrap().bands[1].db, 0.);
        pb.reset_for_logout();
        assert_eq!(pb.equalizer, Default::default());
    }

    #[test]
    fn lyrics_load_only_when_open_and_follow_the_latest_track() {
        use super::PlayerView;
        let mut pb = PlaybackState::new();
        assert!(!pb.lyrics.begin_load(pb.view, "1"));
        pb.view = PlayerView::Cover;
        assert!(!pb.lyrics.begin_load(pb.view, "1"));
        pb.view = PlayerView::Lyrics;
        assert!(pb.lyrics.begin_load(pb.view, "1"));
        assert!(!pb.lyrics.begin_load(pb.view, "2"));
        pb.lyrics.status = super::LyricsStatus::Missing;
        assert!(pb.lyrics.begin_load(pb.view, "3"));
        pb.lyrics.status = super::LyricsStatus::Failed;
        assert!(!pb.lyrics.begin_load(pb.view, "3"));
        pb.lyrics.retry();
        assert!(pb.lyrics.begin_load(pb.view, "3"));
        pb.reset_for_logout();
        assert_eq!(pb.view, PlayerView::Library);
        assert!(pb.lyrics.track_id.is_empty());
    }

    #[test]
    fn artist_picker_preserves_picks_across_search_and_retries_only_failures() {
        let mut library = super::LibraryState::default();
        let artist = |id| super::ArtistSummary {
            id,
            name: format!("Artist {id}"),
            cover_key: String::new(),
            fans: 0,
        };
        let picker = &mut library.picker;
        picker.toggle(artist(1));
        picker.results = vec![artist(2)];
        picker.toggle(artist(2));
        picker.reviewing = true;
        assert_eq!(picker.visible(0).unwrap().id, 1);
        picker.remaining = 2;
        picker.toggle(artist(2));
        library.artist_added(1, true);
        library.artist_added(2, false);
        assert!(library.liked_artists.contains(&1));
        assert_eq!(library.artists.len(), 1);
        assert_eq!(library.picker.selected.len(), 1);
        assert_eq!(library.picker.visible(0).unwrap().id, 2);
        assert!(library.picker.save_failed);
        library.picker.toggle(artist(2));
        assert!(!library.picker.reviewing);
        assert!(library.picker.selected.is_empty());
    }

    #[test]
    fn gapless_preload_preserves_normal_seek_and_retriggers_after_boundary_cancel() {
        let mut pb = PlaybackState::new();
        let t1 = parse_gw_track(&json!({"SNG_ID": 1, "DURATION": 180})).unwrap();
        let (play_id, _) = pb.queue.select_from(&Arc::new(vec![t1]), 0).unwrap();

        let mut snap = PlaybackSnapshot {
            play_id,
            is_playing: true,
            duration_secs: 180.0,
            position_secs: 170.0,
            boundary_cancels: 0,
            ..Default::default()
        };
        assert!(pb.should_preload_next(&snap, 0));

        // Normal seek back into the last 12s leaves boundary_cancels == 0 -> keeps preload without re-downloading.
        pb.preloaded_for = Some((snap.play_id, snap.boundary_cancels));
        snap.position_secs = 172.0;
        assert!(!pb.should_preload_next(&snap, 0));

        // Seek on a queued gapless boundary increments boundary_cancels -> allows re-preloading Track 2.
        snap.boundary_cancels = 1;
        assert!(pb.should_preload_next(&snap, 0));
    }

    #[test]
    fn first_queued_track_waits_for_play() {
        let mut pb = PlaybackState::new();
        let track = parse_gw_track(&json!({"SNG_ID": 1, "DURATION": 180})).unwrap();
        let (id, first) = pb.queue.append(track.clone()).unwrap();
        pb.select_paused(id, first);
        assert_eq!(pb.snap.current_track.as_deref(), Some(&track));
        assert_eq!(pb.snap.duration_secs, 180.);
        assert!(!pb.snap.is_playing && !pb.snap.is_loading);
        assert!(matches!(pb.decide_play_action(true),
            PlayAction::Retry { track: selected, seek_secs: 0., .. } if *selected == track));
    }

    #[test]
    fn play_action_covers_retry_flow_wait_and_pause() {
        let t1 = parse_gw_track(&json!({"SNG_ID": 1, "DURATION": 180})).unwrap();
        let mut pb = PlaybackState::new();
        let (play_id, _) = pb.queue.select_from(&Arc::new(vec![t1]), 0).unwrap();

        pb.snap = PlaybackSnapshot {
            play_id,
            is_playing: true,
            ..Default::default()
        };
        assert_eq!(pb.decide_play_action(true), PlayAction::Pause);
        assert_eq!(pb.decide_play_action(false), PlayAction::None);

        pb.active_flow_mood_id = Some("chill".into());
        pb.snap = PlaybackSnapshot {
            play_id,
            last_end_reason: Some(TrackEndReason::NaturalEof),
            ..Default::default()
        };
        assert_eq!(pb.decide_play_action(true), PlayAction::WaitFlow);

        pb.active_flow_mood_id = None;
        pb.restored = true;
        pb.snap = PlaybackSnapshot {
            play_id,
            position_secs: 42.5,
            ..Default::default()
        };
        match pb.decide_play_action(true) {
            PlayAction::Retry {
                id,
                track,
                seek_secs,
            } => {
                assert_ne!(id, play_id);
                assert_eq!(track.id, "1");
                assert_eq!(seek_secs, 42.5);
            }
            other => panic!("expected Retry, got {other:?}"),
        }
    }

    #[test]
    fn gapless_reconcile_rolls_back_when_queue_edit_races_boundary() {
        let t1 = parse_gw_track(&json!({"SNG_ID": 1})).unwrap();
        let t2 = parse_gw_track(&json!({"SNG_ID": 2})).unwrap();
        let t3 = parse_gw_track(&json!({"SNG_ID": 3})).unwrap();
        let mut pb = PlaybackState::new();
        let (id1, _) = pb.queue.select_from(&Arc::new(vec![t1, t2]), 0).unwrap();
        let (_, id2, preloaded) = pb.queue.prepare_preload_next().unwrap();
        // Queue edited before gapless boundary crossed -> preloaded track is now stale.
        pb.queue.insert_next(t3);

        pb.snap = PlaybackSnapshot {
            play_id: id1,
            is_playing: true,
            ..Default::default()
        };
        let mut next = PlaybackSnapshot {
            play_id: id2,
            is_playing: true,
            gapless_advances: [GaplessAdvance {
                from_play_id: id1,
                to_play_id: id2,
                track: Arc::new(preloaded),
            }]
            .into(),
            ..Default::default()
        };
        let (advanced, rolled_back) = pb.reconcile_gapless_advances(&mut next);
        assert!(advanced.is_empty() && rolled_back);
        assert_eq!(next.play_id, id1);
        assert_eq!(next.finished_track, Some(id1));
        assert_eq!(next.last_end_reason, Some(TrackEndReason::NaturalEof));
    }
}
