#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(target_os = "windows")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

mod audio;
mod covers;
mod crypto;
mod deezer;
mod diagnostics;
mod format;
mod media;
mod navigation;
mod platform;
mod queue;
mod state;
mod storage;
mod ui;
mod webview_login;

use crate::audio::{AudioController, PlaybackSnapshot};
use crate::covers::{CoverFetchTracker, CoverImageCache, MAX_COVERS_IN_FLIGHT};
use crate::deezer::{
    AlbumSummary, ArtistSummary, DeezerClient, HomeFeed, PlaylistSummary, StreamInfo, Track,
    UserSession,
};
use crate::media::{MediaAction, MediaControls};
use crate::platform::{CRED_URL, CredOp, GpuiCredBackend, process_credential_ops};
use crate::queue::{FlowRefill, PlaybackQueue, PrevStep, Repeat};
use crate::state::{
    AuthState, LibraryState, LyricsStatus, MAX_STREAM_REQUESTS, NavSection, PlayAction,
    PlaybackState, PlayerView,
};
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui_kit::component::{
    ActiveTheme as _, WindowExt as _, h_flex,
    input::{InputEvent, InputState},
    slider::{SliderEvent, SliderState},
    v_flex,
};
use gpui_kit::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::io::Read;
use std::ops::Range;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, atomic::Ordering};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
actions!(reezer, [Quit, Close, Hide, Minimize]);

struct StreamRequest {
    play_id: u64,
    preload_for: Option<u64>,
    track: Arc<Track>,
}

enum BackendEvent {
    LoginOk {
        epoch: u64,
        session: UserSession,
        saved: Option<Box<storage::SavedPlayer>>,
        arl_to_persist: Option<String>,
    },
    LoginErr {
        epoch: u64,
        error: String,
    },
    WebViewClosed {
        epoch: u64,
        arl: Option<String>,
    },
    PlaylistsLoaded {
        epoch: u64,
        playlists: Result<Vec<PlaylistSummary>, String>,
        cached: bool,
    },
    PlaylistSaved {
        epoch: u64,
        result: Result<deezer::PlaylistSaved, String>,
    },
    HomeFeedLoaded {
        epoch: u64,
        feed: Result<HomeFeed, String>,
    },
    Page {
        request: storage::CacheRequest,
        result: Result<navigation::Page, String>,
        intermediate: bool,
    },
    FlowTracksReady {
        epoch: u64,
        request_id: u64,
        mood_id: String,
        refill: bool,
        tracks: Result<Vec<Track>, String>,
    },
    CoversIndexed {
        index: FxHashMap<String, PathBuf>,
        pool: Option<std::sync::mpsc::Sender<covers::CoverTask>>,
    },
    CoverFetchDone {
        cover_id: String,
        path: Option<PathBuf>,
        evicted: Vec<String>,
    },
    StreamReady(StreamRequest, Result<StreamInfo, String>),
    LyricsLoaded {
        epoch: u64,
        result: Result<Option<deezer::Lyrics>, ()>,
    },
    MediaAction(MediaAction),
    FavoritesLoaded {
        epoch: u64,
        tracks: Option<FxHashSet<String>>,
        albums: Option<Vec<AlbumSummary>>,
        artists: Option<Vec<ArtistSummary>>,
    },
    TrackLikeDone {
        epoch: u64,
        track_id: String,
        liked: bool,
        error: Option<String>,
    },
    PlaylistLikeDone {
        epoch: u64,
        summary: PlaylistSummary,
        liked: bool,
        error: Option<String>,
    },
    AlbumLikeDone {
        epoch: u64,
        album: AlbumSummary,
        liked: bool,
        error: Option<String>,
    },
    ArtistLikeDone {
        epoch: u64,
        artist: ArtistSummary,
        liked: bool,
        error: Option<String>,
    },
    ArtistAdded {
        epoch: u64,
        id: u64,
        success: bool,
    },
}

pub(crate) struct DeezerApp {
    client: Arc<DeezerClient>,
    pub(crate) audio: AudioController,
    resolving: usize,
    pending_play: Option<StreamRequest>,
    tx: UnboundedSender<BackendEvent>,
    cred_tx: UnboundedSender<CredOp>,
    credentials: Option<Task<()>>,
    media_controls: Option<MediaControls>,
    webview_child: Arc<Mutex<Option<Child>>>,
    navigation: navigation::Navigation,
    library_request: storage::CacheRequest,

    // Domain state (pure Rust structs in src/state.rs)
    pub(crate) auth: AuthState,
    pub(crate) library: LibraryState,
    pub(crate) playback: PlaybackState,

    // Cover cache (in-memory index of disk-cached JPEGs + bounded worker pool + GPU LRU cache)
    pub(crate) covers: FxHashMap<String, PathBuf>,
    pub(crate) cover_tracker: CoverFetchTracker,
    pub(crate) cover_pool: Option<std::sync::mpsc::Sender<covers::CoverTask>>,
    pub(crate) image_cache: Entity<CoverImageCache>,

    // Window / GPUI UI controls
    pub(crate) light_theme: bool,
    pub(crate) sidebar_collapsed: bool,
    pub(crate) queue_open: bool,
    mini_window: Option<AnyWindowHandle>,
    pub(crate) queue_scroll: UniformListScrollHandle,
    pub(crate) page_scroll: UniformListScrollHandle,
    pub(crate) arl_input: Entity<InputState>,
    pub(crate) search_input: Entity<InputState>,
    pub(crate) artist_input: Entity<InputState>,
    pub(crate) track_filter_input: Entity<InputState>,
    pub(crate) seek_slider: Entity<SliderState>,
    pub(crate) volume_slider: Entity<SliderState>,
    pub(crate) seek_focus: FocusHandle,
    sidebar: Entity<Pane>,
    content: Entity<Pane>,
    pub(crate) player: Entity<Pane>,

    _subscriptions: Vec<Subscription>,
}

impl DeezerApp {
    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.auth.logout_unconfirmed) {
            self.auth.login_error = Some(
                "Auto-login may still be enabled. Close the window again to quit anyway.".into(),
            );
            cx.notify();
            return;
        }
        // Drain queued writes/deletes while the GPUI context is still available.
        let Some(done) = self.credentials.take() else {
            return;
        };
        self.close_mini(cx);
        self.cred_tx.close_channel();
        let handle = window.window_handle();
        cx.spawn(async move |_, cx| {
            let timeout = cx.background_executor().timer(Duration::from_secs(2));
            if matches!(
                futures::future::select(done, timeout).await,
                futures::future::Either::Right(_)
            ) {
                tracing::warn!("credential_shutdown_timeout");
            }
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        })
        .detach();
    }

    fn new(window: &mut Window, cx: &mut Context<Self>, smoke_test: bool) -> Self {
        let client = Arc::new(DeezerClient::new().expect("Failed to initialize TLS client"));
        let audio = AudioController::new();
        let playback = PlaybackState::new();
        let (tx, mut rx) = unbounded::<BackendEvent>();
        let (cred_tx, cred_rx) = unbounded::<CredOp>();

        if !smoke_test {
            let index_tx = tx.clone();
            let cover_client = Arc::new(client.fresh_session_client());
            cx.background_executor()
                .spawn(async move { covers::start_cover_workers(cover_client, index_tx) })
                .detach();
        }

        // Keep credential writes and deletes in FIFO order.
        let cred_epoch = playback.queue.auth_epoch_handle();
        let credentials = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let backend = GpuiCredBackend { cx: cx.clone() };
            process_credential_ops(
                cred_rx,
                move || cred_epoch.load(Ordering::SeqCst),
                backend,
                storage::autologin_path().as_deref(),
                |result| {
                    if result.is_err() {
                        tracing::warn!("credential_operation_failed");
                    }
                    let _ = this.update(cx, |app, cx| {
                        if app.auth.session.is_none() {
                            app.auth.logout_unconfirmed &= result.is_err();
                            app.auth.login_error = result.err();
                        } else if let Err(msg) = result {
                            app.library.status_error = Some(msg);
                        } else {
                            return;
                        }
                        cx.notify();
                    });
                },
            )
            .await;
        });
        let owner = cx.weak_entity();
        #[cfg(target_os = "macos")]
        {
            let handle = window.window_handle();
            let app = owner.clone();
            let cx: &mut App = cx;
            // GPUI borrows the active window until the keyboard action returns.
            let close = move |target: AnyWindowHandle, cx: &mut App| {
                let app = app.clone();
                cx.defer(move |cx| {
                    let _ = target.update(cx, |_, window, cx| {
                        if target.window_id() == handle.window_id() {
                            let _ = app.update(cx, |app, cx| app.request_close(window, cx));
                        } else {
                            window.remove_window();
                        }
                    });
                });
            };
            let quit = close.clone();
            cx.on_action(move |_: &Quit, cx| quit(handle, cx));
            cx.on_action(move |_: &Close, cx| {
                close(cx.active_window().unwrap_or(handle), cx);
            });
            cx.on_action(|_: &Hide, cx| cx.hide());
            cx.on_action(move |_: &Minimize, cx| {
                let active = cx.active_window().unwrap_or(handle);
                cx.defer(move |cx| {
                    let _ = active.update(cx, |_, window, _| window.minimize_window());
                });
            });
            cx.bind_keys([
                KeyBinding::new("cmd-q", Quit, None),
                KeyBinding::new("cmd-w", Close, None),
                KeyBinding::new("cmd-h", Hide, None),
                KeyBinding::new("cmd-m", Minimize, None),
            ]);
            cx.set_menus([
                Menu::new("Reezer").items([
                    MenuItem::action("Hide Reezer", Hide),
                    MenuItem::separator(),
                    MenuItem::action("Quit Reezer", Quit),
                ]),
                Menu::new("Window").items([MenuItem::action("Minimize", Minimize)]),
            ]);
            cx.on_window_closed(move |cx, id| {
                if id == handle.window_id() {
                    cx.quit();
                }
            })
            .detach();
        }
        window.on_window_should_close(cx, move |window, cx| {
            owner
                .update(cx, |app, cx| app.request_close(window, cx))
                .is_err()
        });

        let media_controls = if smoke_test {
            None
        } else {
            let media_tx = tx.clone();
            MediaControls::new(window, cx, move |action| {
                let _ = media_tx.unbounded_send(BackendEvent::MediaAction(action));
            })
        };

        let arl_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Paste ARL token")
                .masked(true)
        });
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Tracks, artists, albums, playlists")
        });
        let artist_input = cx.new(|cx| InputState::new(window, cx).placeholder("Search artists"));
        let track_filter_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search tracks"));
        let seek_slider = cx.new(|_| {
            SliderState::new()
                .min(0.0)
                .max(1000.0)
                .step(1.0)
                .default_value(0.0)
        });
        let volume_slider = cx.new(|_| {
            SliderState::new()
                .min(0.0)
                .max(100.0)
                .step(1.0)
                .default_value(80.0)
        });

        let mut subs = Vec::new();

        subs.push(cx.subscribe_in(
            &arl_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.submit_arl(window, cx);
                }
            },
        ));

        subs.push(cx.subscribe_in(
            &search_input,
            window,
            |this, state, event: &InputEvent, window, cx| match event {
                InputEvent::Change | InputEvent::Focus
                    if this.auth.session.is_some() && state.focus_handle(cx).is_focused(window) =>
                {
                    this.suggest_tracks(&state.read(cx).value(), cx);
                }
                InputEvent::Blur => this.suggest_tracks("", cx),
                InputEvent::PressEnter { .. } => {
                    this.submit_search(this.library.suggestions.selected, window, cx);
                }
                _ => {}
            },
        ));

        subs.push(cx.subscribe_in(
            &artist_input,
            window,
            |this, state, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.search_picker(state.read(cx).value().trim().to_owned(), cx);
                }
            },
        ));

        subs.push(cx.subscribe_in(
            &track_filter_input,
            window,
            |this, state, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    let next = state.read(cx).value().to_string();
                    if this.library.track_filter != next {
                        this.library.track_filter = next;
                        this.page_scroll = UniformListScrollHandle::new();
                        this.refresh_track_filter();
                        cx.notify();
                    }
                }
            },
        ));

        subs.push(cx.subscribe(
            &seek_slider,
            |this, _state, event: &SliderEvent, cx| match event {
                SliderEvent::Change(_) => {
                    this.playback
                        .seeking_play
                        .get_or_insert(this.playback.snap.play_id);
                    App::notify(cx, this.player.entity_id());
                }
                SliderEvent::Release(val) => {
                    let Some(id) = this.playback.seeking_play.take() else {
                        return;
                    };
                    let dur = this.playback.snap.duration_secs;
                    if dur <= 0.0
                        || id != this.playback.snap.play_id
                        || !this.playback.queue.is_current_play(id)
                    {
                        return;
                    }
                    let target = ((val.end() / 1000.0).clamp(0.0, 1.0) * dur) as f64;
                    this.seek(Duration::from_secs_f64(target));
                    App::notify(cx, this.player.entity_id());
                }
            },
        ));

        subs.push(cx.subscribe(
            &volume_slider,
            |this, _state, event: &SliderEvent, cx| match event {
                SliderEvent::Change(val) | SliderEvent::Release(val) => {
                    this.playback.volume = (val.end() / 100.0).clamp(0.0, 1.0);
                    if this.playback.volume > 0.0 {
                        this.playback.volume_before_mute = this.playback.volume;
                    }
                    this.audio.set_volume(this.playback.volume);
                    App::notify(cx, this.player.entity_id());
                }
            },
        ));

        // Listen for backend events, coalescing bursts into a single window update.
        let win_handle = Window::window_handle(window);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            while let Some(first) = rx.next().await {
                let mut batch = vec![first];
                while let Ok(ev) = rx.try_recv() {
                    batch.push(ev);
                }
                if !matches!(
                    cx.update_window(win_handle, |_, window, cx| {
                        this.update(cx, |app, cx| {
                            let mut notify = false;
                            for ev in batch {
                                notify |= app.handle_event(ev, window, cx);
                            }
                            if notify {
                                cx.notify();
                            }
                        })
                    }),
                    Ok(Ok(()))
                ) {
                    break;
                }
            }
        })
        .detach();

        // Adaptive playback progress, gapless preload & auto-next ticker:
        // 100 ms while playing/loading, 400 ms while paused or logged out.
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut active = true;
            loop {
                let delay = if active {
                    Duration::from_millis(100)
                } else {
                    Duration::from_millis(400)
                };
                cx.background_executor().timer(delay).await;
                let res = cx.update_window(win_handle, |_, window, cx| {
                    this.update(cx, |app, cx| {
                        app.tick_playback(window, cx);
                        app.auth.session.is_some()
                            && (app.playback.snap.is_playing
                                || app.playback.snap.is_loading
                                || app.playback.snap.is_buffering
                                || app.playback.flow_refill.waiting)
                    })
                });
                match res {
                    Ok(Ok(is_active)) => active = is_active,
                    _ => break,
                }
            }
        })
        .detach();

        if smoke_test {
            cx.defer_in(window, |app, window, cx| app.show_equalizer(window, cx));
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                cx.background_executor()
                    .timer(Duration::from_millis(800))
                    .await;
                let _ = this.update(cx, |app, _| {
                    app.audio.shutdown();
                });
                println!("SMOKE_TEST_OK");
                cx.update(|cx| cx.quit());
            })
            .detach();
        } else if let Some(path) = storage::autologin_path()
            && storage::autologin_allowed(&path)
        {
            let epoch = playback.queue.auth_epoch();
            let read_task = cx.read_credentials(CRED_URL);
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                if let Ok(Some(saved)) = read_task.await {
                    let _ = this.update(cx, |app, cx| {
                        if let Some(arl) = platform::saved_arl(
                            saved,
                            &path,
                            epoch,
                            app.playback.queue.auth_epoch(),
                        ) {
                            app.start_arl_login(arl, false, cx);
                        }
                    });
                }
            })
            .detach();
        }

        let prefs = storage::load_ui_prefs();
        let image_cache = CoverImageCache::new(cx);

        Self {
            client,
            audio,
            resolving: 0,
            pending_play: None,
            tx,
            cred_tx,
            credentials: Some(credentials),
            media_controls,
            webview_child: Arc::new(Mutex::new(None)),
            navigation: navigation::Navigation::default(),
            library_request: storage::CacheRequest::default(),
            auth: AuthState::default(),
            library: LibraryState::default(),
            playback,
            covers: FxHashMap::default(),
            cover_tracker: CoverFetchTracker::new(MAX_COVERS_IN_FLIGHT),
            cover_pool: None,
            image_cache,
            light_theme: prefs.light_theme,
            sidebar_collapsed: false,
            queue_open: false,
            mini_window: None,
            queue_scroll: UniformListScrollHandle::new(),
            page_scroll: UniformListScrollHandle::new(),
            arl_input,
            search_input,
            artist_input,
            track_filter_input,
            seek_slider,
            volume_slider,
            seek_focus: cx.focus_handle().tab_stop(true),
            sidebar: Pane::new(cx, PaneKind::Sidebar),
            content: Pane::new(cx, PaneKind::Content),
            player: Pane::new(cx, PaneKind::Player),
            _subscriptions: subs,
        }
    }

    fn handle_event(
        &mut self,
        ev: BackendEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match ev {
            BackendEvent::LoginOk {
                epoch,
                session,
                saved,
                arl_to_persist,
            } => {
                if epoch != self.playback.queue.auth_epoch() {
                    return false;
                }
                self.auth.is_logging_in = false;
                self.auth.webview_busy = false;
                self.auth.login_error = None;
                if arl_to_persist.is_none()
                    && !storage::autologin_path().is_some_and(|p| storage::autologin_allowed(&p))
                {
                    // Another instance logged out while the saved session was being verified.
                    self.client.logout();
                    return true;
                }
                self.auth.logout_unconfirmed = false;
                self.playback.prefer_flac =
                    session.can_lossless && saved.as_ref().is_none_or(|s| s.prefer_flac);
                self.playback.remember_queue = saved.as_ref().is_none_or(|s| s.remember_queue);
                self.auth.session = Some(session);
                self.playback.volume = saved.as_ref().map_or(0.8, |s| s.volume.clamp(0.0, 1.0));
                self.playback.volume_before_mute = if self.playback.volume > 0.0 {
                    self.playback.volume
                } else {
                    0.8
                };
                self.audio.set_volume(self.playback.volume);
                self.playback.equalizer = saved.as_ref().map(|s| s.equalizer).unwrap_or_default();
                for profile in &mut self.playback.equalizer.profiles {
                    profile.sanitize();
                }
                self.audio.set_equalizer(self.playback.equalizer.active());
                self.volume_slider.update(cx, |slider, cx| {
                    slider.set_value(self.playback.volume * 100.0, window, cx)
                });
                let restored_flow = saved.as_ref().and_then(|s| s.flow_mood.clone());
                if let Some(snap) = saved.and_then(|s| s.restore(&mut self.playback.queue)) {
                    if let Some(track) = &snap.current_track {
                        self.ensure_cover_for_track(track);
                        self.touch_track_cover(track);
                    }
                    self.playback.active_flow_mood_id = restored_flow;
                    self.playback.snap = snap;
                    self.playback.restored = true;
                }
                self.load_playlists();
                self.load_favorites();
                self.load_section(NavSection::Home);
                if let Some(arl) = arl_to_persist
                    && self
                        .cred_tx
                        .unbounded_send(CredOp::Write { epoch, arl })
                        .is_err()
                {
                    self.library.status_error = Some("Failed to queue session save".into());
                }
                true
            }
            BackendEvent::LoginErr { epoch, error } => {
                if epoch != self.playback.queue.auth_epoch() {
                    return false;
                }
                self.auth.is_logging_in = false;
                self.auth.webview_busy = false;
                self.auth.login_error = Some(error);
                true
            }
            BackendEvent::WebViewClosed { epoch, arl } => {
                if epoch != self.playback.queue.auth_epoch() {
                    return false;
                }
                self.auth.webview_busy = false;
                if let Some(arl) = arl {
                    self.start_arl_login(arl, true, cx);
                }
                true
            }
            BackendEvent::PlaylistSaved { epoch, result } => {
                if epoch != self.playback.queue.auth_epoch() {
                    return false;
                }
                self.library.saving_playlist = false;
                self.playlist_saved(result, window, cx);
                true
            }
            BackendEvent::PlaylistsLoaded {
                epoch,
                playlists,
                cached,
            } => {
                if epoch != self.playback.queue.auth_epoch() {
                    return false;
                }
                self.library.loading_playlists = cached;
                match playlists {
                    Ok(items) => {
                        let keys = items
                            .iter()
                            .filter(|p| !p.cover_key.is_empty())
                            .map(|p| format!("thumb/{}", p.cover_key))
                            .collect();
                        self.touch_cover_keys(keys);
                        self.library.playlists = items;
                    }
                    Err(error) if self.library.active_section == NavSection::Playlists => {
                        self.library.status_error = Some(error)
                    }
                    // The refresh button on a playlist or Loved page must be re-enabled too.
                    Err(_) => {}
                }
                true
            }
            BackendEvent::HomeFeedLoaded { epoch, feed } => {
                if epoch == self.playback.queue.auth_epoch() {
                    self.library.is_loading_home = false;
                    self.library.home_shelf_offsets.clear();
                    match feed {
                        Ok(feed) => {
                            let selected = self
                                .library
                                .home_feed
                                .moods
                                .get(self.library.selected_flow_mood);
                            self.library.selected_flow_mood = selected
                                .and_then(|m| {
                                    feed.moods
                                        .iter()
                                        .position(|item| item.id == m.id || item.title == m.title)
                                })
                                .unwrap_or(0);
                            self.library.home_feed = feed;
                        }
                        Err(error) if self.library.active_section == NavSection::Home => {
                            self.library.status_error = Some(error)
                        }
                        Err(_) => return false,
                    }
                    true
                } else {
                    false
                }
            }
            BackendEvent::Page {
                request,
                result,
                intermediate,
            } => self.page_loaded(request, result, intermediate),
            BackendEvent::FlowTracksReady {
                epoch,
                request_id,
                mood_id,
                refill,
                tracks,
            } => {
                if epoch != self.playback.queue.auth_epoch()
                    || request_id != self.playback.flow_request
                {
                    return false;
                }
                self.playback.is_loading_flow = false;
                if refill {
                    if self.playback.active_flow_mood_id.as_ref() != Some(&mood_id) {
                        return false;
                    }
                    let added = tracks.is_ok_and(|tracks| self.playback.queue.append_flow(tracks));
                    self.playback.flow_refill.received(added);
                    if !added {
                        return false;
                    }
                } else {
                    let Ok(tracks) = tracks else {
                        self.library.status_error = tracks.err();
                        return true;
                    };
                    let Some((play_gen, first)) =
                        self.playback.queue.select_from(&tracks.into(), 0)
                    else {
                        self.library.status_error = Some("Flow returned no tracks".into());
                        return true;
                    };
                    self.playback.active_flow_mood_id = Some(mood_id.clone());
                    self.dispatch_play(play_gen, first);
                }
                if matches!(&self.library.active_section, NavSection::Flow(id, _) if *id == mood_id)
                {
                    // A preview requested before playback started may still be in flight.
                    self.navigation.cancel();
                    self.set_tracklist(self.playback.queue.tracks().clone());
                    self.library.is_loading_tracks = false;
                }
                true
            }
            BackendEvent::CoversIndexed { index, pool } => {
                self.covers = index;
                self.cover_pool = pool;
                if self.auth.session.is_some() {
                    App::notify(cx, self.sidebar.entity_id());
                    App::notify(cx, self.content.entity_id());
                    App::notify(cx, self.player.entity_id());
                }
                false
            }
            BackendEvent::CoverFetchDone {
                cover_id,
                path,
                evicted,
            } => {
                if !evicted.is_empty() {
                    let evicted_paths: Vec<PathBuf> = evicted
                        .into_iter()
                        .filter_map(|id| self.covers.remove(&id))
                        .collect();
                    if !evicted_paths.is_empty() {
                        self.image_cache.update(cx, |cache, cx| {
                            for p in &evicted_paths {
                                cache.remove_path(p, window, cx);
                            }
                        });
                    }
                }
                let succeeded = path.is_some();
                self.cover_tracker
                    .on_done(&cover_id, succeeded, Instant::now());
                let player_cover = self
                    .playback
                    .snap
                    .current_track
                    .as_ref()
                    .filter(|t| !t.cover_id.is_empty())
                    .map(|t| format!("thumb/{}", t.cover_id));
                if let Some(key) = player_cover {
                    if key == cover_id {
                        App::notify(cx, self.player.entity_id());
                    } else {
                        self.ensure_cover_key(&key);
                    }
                }
                let for_sidebar = !self.sidebar_collapsed
                    && self.library.playlists.iter().any(|p| {
                        !p.cover_key.is_empty()
                            && cover_id.strip_prefix("thumb/").unwrap_or(&cover_id) == p.cover_key
                    });
                if let Some(p) = path {
                    self.covers.insert(cover_id, p);
                }
                // Recheck visible placeholders whenever a worker slot becomes free.
                if for_sidebar {
                    App::notify(cx, self.sidebar.entity_id());
                }
                App::notify(cx, self.content.entity_id());
                false
            }
            BackendEvent::LyricsLoaded { epoch, result } => {
                if epoch == self.playback.queue.auth_epoch() {
                    self.playback.lyrics.status = match result {
                        Ok(Some(lyrics)) => LyricsStatus::Ready(lyrics),
                        Ok(None) => LyricsStatus::Missing,
                        Err(()) => LyricsStatus::Failed,
                    };
                    self.sync_lyrics(cx);
                    if self.playback.view == PlayerView::Lyrics {
                        App::notify(cx, self.content.entity_id());
                    }
                }
                false
            }
            BackendEvent::StreamReady(req, result) => {
                self.resolving -= 1;
                if let Some(next) = self.pending_play.take() {
                    self.resolve_stream(next);
                }
                // Selection, logout and dispatch all run on the GPUI thread.
                let current = match req.preload_for {
                    Some(id) => {
                        self.playback.preloaded_for.is_some()
                            && self
                                .playback
                                .queue
                                .is_pending_preload(id, req.play_id, &req.track)
                    }
                    None => self.playback.queue.is_current_play(req.play_id),
                };
                if !current {
                    return false;
                }
                match result {
                    Ok(stream) => self.audio.prepare(
                        req.preload_for,
                        req.play_id,
                        req.track,
                        stream,
                        self.client.clone(),
                        self.playback.prefer_flac,
                    ),
                    Err(error) if req.preload_for.is_none() => {
                        self.audio.preparation_failed(req.play_id, error);
                    }
                    Err(_) => return false,
                }
                false
            }
            BackendEvent::MediaAction(action) => {
                if self.auth.session.is_none() {
                    return false;
                }
                match action {
                    MediaAction::Play => self.play_or_toggle(false),
                    MediaAction::Pause => self.pause(),
                    MediaAction::Toggle => self.play_or_toggle(true),
                    MediaAction::Next => self.play_next(),
                    MediaAction::Prev => self.play_prev(),
                }
                true
            }
            BackendEvent::FavoritesLoaded {
                epoch,
                tracks,
                albums,
                artists,
            } => {
                if epoch != self.playback.queue.auth_epoch() {
                    return false;
                }
                if let Some(ids) = tracks {
                    self.library.liked_tracks = ids;
                }
                if let Some(items) = albums {
                    self.library.liked_albums = items.iter().map(|a| a.id).collect();
                    if self.library.albums.is_empty() {
                        self.library.albums = items;
                    }
                }
                if let Some(items) = artists
                    && self.library.artists.is_empty()
                {
                    self.library.liked_artists = items.iter().map(|a| a.id).collect();
                    self.library.artists = items;
                }
                App::notify(cx, self.player.entity_id());
                true
            }
            BackendEvent::TrackLikeDone {
                epoch,
                track_id,
                liked,
                error,
            } => {
                if epoch != self.playback.queue.auth_epoch() {
                    return false;
                }
                if let Some(err) = error {
                    if liked {
                        self.library.liked_tracks.remove(&track_id);
                    } else {
                        self.library.liked_tracks.insert(track_id);
                    }
                    self.library.status_error = Some(err);
                    App::notify(cx, self.player.entity_id());
                    return true;
                }
                false
            }
            BackendEvent::PlaylistLikeDone {
                epoch,
                summary,
                liked,
                error,
            } => {
                if epoch != self.playback.queue.auth_epoch() {
                    return false;
                }
                if let Some(err) = error {
                    if liked {
                        self.library.playlists.retain(|p| p.id != summary.id);
                    } else if !self.library.playlists.iter().any(|p| p.id == summary.id) {
                        self.library.playlists.insert(0, summary);
                    }
                    self.library.status_error = Some(err);
                    return true;
                }
                self.load_playlists();
                false
            }
            BackendEvent::AlbumLikeDone {
                epoch,
                album,
                liked,
                error,
            } => {
                if epoch != self.playback.queue.auth_epoch() {
                    return false;
                }
                if let Some(err) = error {
                    if liked {
                        self.library.liked_albums.remove(&album.id);
                        self.library.albums.retain(|a| a.id != album.id);
                    } else {
                        self.library.liked_albums.insert(album.id);
                        if !self.library.albums.iter().any(|a| a.id == album.id) {
                            self.library.albums.insert(0, album);
                        }
                    }
                    self.library.status_error = Some(err);
                    return true;
                }
                false
            }
            BackendEvent::ArtistAdded { epoch, id, success } => {
                if epoch != self.playback.queue.auth_epoch() {
                    return false;
                }
                self.library.artist_added(id, success);
                if self.library.picker.remaining == 0 {
                    if self.library.picker.selected.is_empty() {
                        self.close_artist_picker();
                    } else if !matches!(self.library.active_section, NavSection::PickArtists(..)) {
                        self.library.status_error = Some(
                            "Some artists couldn’t be added. Open Artists → Add artists to retry."
                                .into(),
                        );
                    }
                }
                true
            }
            BackendEvent::ArtistLikeDone {
                epoch,
                artist,
                liked,
                error,
            } => {
                if epoch != self.playback.queue.auth_epoch() {
                    return false;
                }
                if let Some(err) = error {
                    if liked {
                        self.library.liked_artists.remove(&artist.id);
                        self.library.artists.retain(|a| a.id != artist.id);
                    } else {
                        self.library.liked_artists.insert(artist.id);
                        if !self.library.artists.iter().any(|a| a.id == artist.id) {
                            self.library.artists.insert(0, artist);
                        }
                    }
                    self.library.status_error = Some(err);
                    return true;
                }
                false
            }
        }
    }

    fn sync_lyrics(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.playback.lyrics;
        if self.playback.view == PlayerView::Library {
            return;
        }
        let Some(track) = &self.playback.snap.current_track else {
            self.playback.view = PlayerView::Library;
            cx.notify();
            return;
        };
        if self.playback.view != PlayerView::Lyrics {
            return;
        }
        if state.begin_load(self.playback.view, &track.id) {
            let id = track.id.clone();
            let epoch = self.playback.queue.auth_epoch();
            let client = self.client.clone();
            let tx = self.tx.clone();
            cx.background_executor()
                .spawn(async move {
                    let result = client.lyrics(&id).map_err(|_| ());
                    let _ = tx.unbounded_send(BackendEvent::LyricsLoaded { epoch, result });
                })
                .detach();
        } else if let LyricsStatus::Ready(lyrics) = &state.status {
            let active = lyrics.active_line(self.playback.snap.position_secs);
            if active != state.active {
                state.active = active;
                App::notify(cx, self.content.entity_id());
            }
        }
    }

    fn tick_playback(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.auth.session.is_none() {
            return;
        }
        let mut new_snap = if self.playback.restored {
            self.playback.snap.clone()
        } else {
            self.audio.take_snapshot()
        };

        let (advanced_tracks, rolled_back) =
            self.playback.reconcile_gapless_advances(&mut new_snap);
        for track in advanced_tracks {
            self.playback.preloaded_for = None;
            self.playback.flow_refill.failures = 0;
            self.ensure_cover_for_track(&track);
            self.touch_track_cover(&track);
        }
        if rolled_back {
            self.audio.stop();
            self.playback.restored = true;
        }

        let waiting = self.playback.flow_refill.waiting;
        if let Some((id, track)) = self.playback.flow_refill.advance(
            &mut self.playback.queue,
            new_snap.finished_track.take(),
            self.playback.active_flow_mood_id.is_some() && !self.playback.is_loading_flow,
        ) {
            self.dispatch_play(id, track);
        }
        if (new_snap.is_playing || self.playback.flow_refill.waiting)
            && self.playback.queue.is_current_play(new_snap.play_id)
            && !self.playback.is_loading_flow
            && self.playback.queue.repeat == Repeat::Off
            && let Some(mood) = &self.playback.active_flow_mood_id
        {
            if self
                .playback
                .queue
                .position()
                .is_some_and(|i| self.playback.queue.len() - i <= 3)
                && self.playback.flow_refill.request()
            {
                self.request_flow(mood.clone(), true);
            } else if self.playback.flow_refill.waiting && !self.playback.flow_refill.pending {
                self.playback.flow_refill.waiting = false;
                self.library.status_error = Some("No new Flow tracks. Press ▶ to retry.".into());
            }
        }

        // Trigger true gapless preload when <= 12s remain on the active track.
        // Keying by `(play_id, boundary_cancels)` preserves preload across normal seeks
        // while re-preloading if a seek cancelled an already-queued gapless boundary.
        if self.playback.should_preload_next(&new_snap, self.resolving)
            && let Some((for_play_id, next_play_id, next_track)) =
                self.playback.queue.prepare_preload_next()
        {
            self.playback.preloaded_for = Some((new_snap.play_id, new_snap.boundary_cancels));
            self.resolve_stream(StreamRequest {
                play_id: next_play_id,
                preload_for: Some(for_play_id),
                track: Arc::new(next_track),
            });
        }

        if self.playback.seeking_play != Some(new_snap.play_id) {
            self.playback.seeking_play = None;
        }
        let mut moved = false;
        if self.playback.seeking_play.is_none() {
            let ratio = if new_snap.duration_secs > 0.0 {
                (new_snap.position_secs / new_snap.duration_secs).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let target = (ratio * 1000.0).round();
            let current = self.seek_slider.read(cx).value().end();
            if (current - target).abs() >= 1.0 {
                moved = true;
                self.seek_slider.update(cx, |s, cx| {
                    s.set_value(target, window, cx);
                });
            }
        }

        let changed = waiting != self.playback.flow_refill.waiting
            || self.playback.snap.last_end_reason != new_snap.last_end_reason
            || self.playback.snap.is_playing != new_snap.is_playing
            || self.playback.snap.play_id != new_snap.play_id
            || self.playback.snap.current_track != new_snap.current_track
            || self.playback.snap.error != new_snap.error;
        let player_changed = moved
            || self.playback.snap.is_loading != new_snap.is_loading
            || self.playback.snap.is_buffering != new_snap.is_buffering
            || self.playback.snap.position_secs as u64 != new_snap.position_secs as u64
            || self.playback.snap.duration_secs as u64 != new_snap.duration_secs as u64
            || (self.playback.snap.buffered_ratio * 100.) as u32
                != (new_snap.buffered_ratio * 100.) as u32
            || self.playback.snap.format_badge != new_snap.format_badge
            || self.playback.snap.sample_rate_hz != new_snap.sample_rate_hz;
        if self.playback.snap.play_id != new_snap.play_id
            && self.queue_open
            && let Some(i) = self.playback.queue.position()
        {
            self.queue_scroll.scroll_to_item(i, ScrollStrategy::Center);
        }
        self.playback.snap = new_snap;
        self.sync_lyrics(cx);
        self.sync_media_controls();
        if changed {
            cx.notify();
        } else if player_changed {
            App::notify(cx, self.player.entity_id());
        }
    }

    fn sync_media_controls(&mut self) {
        if let Some(controls) = &mut self.media_controls {
            controls.sync(&self.playback.snap, self.playback.flow_refill.waiting);
        }
    }

    fn submit_arl(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let arl = self.arl_input.update(cx, |s, cx| {
            let arl = s.value().trim().to_owned();
            s.set_value("", window, cx);
            s.set_masked(true, window, cx);
            arl
        });
        self.start_arl_login(arl, true, cx);
    }

    fn start_arl_login(&mut self, arl: String, persist: bool, cx: &mut Context<Self>) {
        if self.auth.is_logging_in || self.auth.webview_busy {
            return;
        }
        if arl.is_empty() {
            self.auth.login_error = Some("Enter an ARL token".into());
            cx.notify();
            return;
        }
        // Isolate each auth attempt with a fresh epoch and fresh DeezerClient so
        // concurrent or stale requests from an older session cannot mutate cookies/session.
        let epoch = self.playback.queue.reset_for_auth_change();
        let client = Arc::new(self.client.fresh_session_client());
        self.client = client.clone();
        self.auth.is_logging_in = true;
        self.auth.login_error = None;
        cx.notify();

        let tx = self.tx.clone();
        cx.background_executor()
            .spawn(async move {
                match client.login_with_arl(&arl) {
                    Ok(session) => {
                        let saved = storage::account_dir(session.user_id)
                            .and_then(|dir| storage::read(&dir.join("player.json")));
                        let _ = tx.unbounded_send(BackendEvent::LoginOk {
                            epoch,
                            session,
                            saved,
                            arl_to_persist: persist.then_some(arl),
                        });
                    }
                    Err(e) => {
                        let _ = tx.unbounded_send(BackendEvent::LoginErr {
                            epoch,
                            error: e.to_string(),
                        });
                    }
                }
            })
            .detach();
    }

    pub(crate) fn start_webview_login(&mut self, cx: &mut Context<Self>) {
        if self.auth.webview_busy || self.auth.is_logging_in {
            return;
        }
        let epoch = self.playback.queue.reset_for_auth_change();
        self.auth.webview_busy = true;
        self.auth.login_error = None;
        cx.notify();

        let tx = self.tx.clone();
        let child_slot = self.webview_child.clone();
        let owner = cx.weak_entity();
        thread::spawn(move || {
            // Hold the slot through spawn so closing the parent cannot orphan a new child.
            let mut slot = child_slot.lock().unwrap_or_else(|e| e.into_inner());
            if !owner.is_upgradable() {
                return;
            }
            let mut child = match std::env::current_exe().and_then(|exe| {
                Command::new(exe)
                    .arg("--webview-login")
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
            }) {
                Ok(c) => c,
                Err(e) => {
                    let _ = tx.unbounded_send(BackendEvent::LoginErr {
                        epoch,
                        error: format!("Failed to open login window: {e}"),
                    });
                    return;
                }
            };

            let stdout_pipe = child.stdout.take();
            let stderr_pipe = child.stderr.take();
            *slot = Some(child);
            drop(slot);

            let mut stdout_str = String::new();
            let mut stderr_str = String::new();
            // Drain stderr concurrently so WebView2/WebKitGTK warnings cannot fill the pipe buffer and deadlock.
            let read_ok = thread::scope(|scope| {
                let stderr_reader = stderr_pipe.map(|mut pipe| {
                    scope.spawn(move || {
                        let mut buf = String::new();
                        let _ = (&mut pipe).take(512).read_to_string(&mut buf);
                        let _ = std::io::copy(&mut pipe, &mut std::io::sink());
                        buf
                    })
                });
                let ok = stdout_pipe
                    .is_some_and(|mut pipe| pipe.read_to_string(&mut stdout_str).is_ok());
                if let Some(handle) = stderr_reader
                    && let Ok(s) = handle.join()
                {
                    stderr_str = s;
                }
                ok
            });
            let success = child_slot
                .lock()
                .ok()
                .and_then(|mut slot| slot.take())
                .is_some_and(|mut child| child.wait().is_ok_and(|status| status.success()));

            if !success || !read_ok {
                let summary = stderr_str.lines().next().unwrap_or_default();
                tracing::warn!(%summary, "webview_login_failed");
            }
            let event =
                match webview_login::login_result(read_ok && success, &stdout_str, &stderr_str) {
                    Ok(arl) => BackendEvent::WebViewClosed { epoch, arl },
                    Err(error) => BackendEvent::LoginErr {
                        epoch,
                        error: error.into(),
                    },
                };
            let _ = tx.unbounded_send(event);
        });
    }

    fn kill_webview_child(&self) {
        if let Ok(mut guard) = self.webview_child.lock()
            && let Some(mut c) = guard.take()
        {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    fn load_playlists(&mut self) {
        if self.library.loading_playlists || self.library.saving_playlist {
            return;
        }
        self.library.loading_playlists = true;
        let request = self.library_request.clone();
        let epoch = self.playback.queue.auth_epoch();
        let show_cached = self.library.playlists.is_empty();
        let path = self
            .auth
            .session
            .as_ref()
            .and_then(|s| storage::account_dir(s.user_id))
            .map(|dir| dir.join("playlists.json"));
        let client = self.client.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            if show_cached && let Some(playlists) = path.as_deref().and_then(storage::read) {
                let _ = tx.unbounded_send(BackendEvent::PlaylistsLoaded {
                    epoch,
                    playlists: Ok(playlists),
                    cached: true,
                });
            }
            let playlists = client
                .get_user_playlists(|| request.current())
                .map_err(|_| "Failed to load playlists".to_owned());
            if let (Ok(items), Some(path)) = (&playlists, path)
                && request.save(&path, items).is_err()
            {
                tracing::warn!("playlist_cache_write_failed");
            }
            let _ = tx.unbounded_send(BackendEvent::PlaylistsLoaded {
                epoch,
                playlists,
                cached: false,
            });
        });
    }

    fn load_home_feed(&mut self) {
        let epoch = self.playback.queue.auth_epoch();
        let request = self.library_request.clone();
        self.library.is_loading_home = true;
        let client = self.client.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let feed = client
                .get_home_feed(|| request.current())
                .map_err(|e| e.to_string());
            let _ = tx.unbounded_send(BackendEvent::HomeFeedLoaded { epoch, feed });
        });
    }

    pub(crate) fn navigate_to(&mut self, section: NavSection) {
        self.playback.view = PlayerView::Library;
        // The picker is a temporary view of Artists, not a series of history entries.
        if matches!(self.library.active_section, NavSection::PickArtists(..)) {
            self.navigation.cancel();
            self.library.active_section = NavSection::Artists;
            self.library.is_loading_tracks = false;
            self.library.status_error = None;
        }
        if self.library.active_section == section {
            if self.library.status_error.is_some()
                || (matches!(section, NavSection::Home)
                    && self.library.home_feed.shelves.is_empty())
            {
                self.load_section(section);
            }
            return;
        }
        self.library.nav_back.push(self.current_view());
        if self.library.nav_back.len() > 32 {
            self.library.nav_back.remove(0);
        }
        self.library.nav_forward.clear();
        self.load_section(section);
    }

    fn current_view(&self) -> state::HistoryEntry {
        self.library
            .history_entry(self.page_scroll.0.borrow().base_handle.offset().y.into())
    }

    fn restore_view(&mut self, view: state::HistoryEntry) {
        if let Some(search) = view.search
            && search.query != self.library.search.query
        {
            self.library.search = search;
        }
        self.load_section(view.section);
        self.library.track_filter = view.filter;
        self.refresh_track_filter();
        self.library.artist_tab = view.artist_tab;
        self.library.artist_album_filter = view.album_filter;
        self.library.artist_album_sort_newest = view.newest;
        self.library.channel_offsets = view.channel_offsets;
        self.page_scroll
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.), px(view.offset)));
    }

    pub(crate) fn go_back(&mut self) {
        if let Some(prev) = self.library.nav_back.pop() {
            self.library.nav_forward.push(self.current_view());
            self.restore_view(prev);
        }
    }

    pub(crate) fn go_forward(&mut self) {
        if let Some(next) = self.library.nav_forward.pop() {
            self.library.nav_back.push(self.current_view());
            self.restore_view(next);
        }
    }

    pub(crate) fn trigger_flow_mood(&mut self, mood_idx: usize) {
        if self.playback.is_loading_flow {
            return;
        }
        let Some(mood) = self.library.home_feed.moods.get(mood_idx) else {
            return;
        };
        self.library.selected_flow_mood = mood_idx;
        if self.playback.active_flow_mood_id.as_ref() == Some(&mood.id)
            && self.playback.snap.current_track.is_some()
        {
            self.play_or_toggle(true);
            return;
        }
        self.request_flow(mood.id.clone(), false);
    }

    pub(crate) fn cancel_flow_start(&mut self) {
        if self.playback.is_loading_flow {
            self.playback.flow_request += 1;
            self.playback.is_loading_flow = false;
        }
    }

    fn request_flow(&mut self, mood_id: String, refill: bool) {
        self.playback.flow_request += 1;
        let request_id = self.playback.flow_request;
        let epoch = self.playback.queue.auth_epoch();
        if !refill {
            self.playback.is_loading_flow = true;
            self.playback.flow_refill = FlowRefill::default();
            self.library.status_error = None;
        }
        let client = self.client.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let tracks = client
                .get_flow_tracks(&mood_id)
                .map_err(|_| "Failed to start Flow".to_owned());
            let _ = tx.unbounded_send(BackendEvent::FlowTracksReady {
                epoch,
                request_id,
                mood_id,
                refill,
                tracks,
            });
        });
    }

    pub(crate) fn play_tracks(&mut self, tracks: Vec<Track>, idx: usize) {
        self.cancel_flow_start();
        self.playback.flow_refill = FlowRefill::default();
        self.playback.active_flow_mood_id = None;
        if let Some((play_gen, track)) = self.playback.queue.select_from(&tracks.into(), idx) {
            self.dispatch_play(play_gen, track);
        }
    }

    pub(crate) fn toggle_mute(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.playback.volume > 0.0 {
            self.playback.volume_before_mute = self.playback.volume;
            self.playback.volume = 0.0;
        } else {
            self.playback.volume = self.playback.volume_before_mute;
        }
        self.audio.set_volume(self.playback.volume);
        self.volume_slider.update(cx, |s, cx| {
            s.set_value(self.playback.volume * 100.0, window, cx)
        });
        App::notify(cx, self.player.entity_id());
    }

    pub(crate) fn ensure_cover_key(&mut self, cover_key: &str) {
        if self.covers.contains_key(cover_key) {
            return;
        }
        let Some(ref pool) = self.cover_pool else {
            return;
        };
        let now = Instant::now();
        if self.cover_tracker.try_schedule(cover_key, now)
            && pool
                .send(covers::CoverTask::Fetch(cover_key.to_string()))
                .is_err()
        {
            self.cover_tracker.on_done(cover_key, false, now);
        }
    }

    fn touch_cover_keys(&self, keys: Vec<String>) {
        if !keys.is_empty()
            && let Some(ref pool) = self.cover_pool
        {
            let _ = pool.send(covers::CoverTask::Touch(keys));
        }
    }

    fn touch_track_cover(&self, track: &Track) {
        if !track.cover_id.is_empty() {
            self.touch_cover_keys(vec![format!("thumb/{}", track.cover_id)]);
        }
    }

    pub(crate) fn ensure_covers_for_range(&mut self, range: &Range<usize>) {
        if range.len() <= 1 {
            return; // GPUI measures the first row even when scrolled far past it.
        }
        let tracks = self.library.tracks.clone();
        let end = (range.end + 6).min(tracks.len());
        for i in range.start..end {
            if i >= range.end && self.cover_tracker.in_flight_len() >= MAX_COVERS_IN_FLIGHT / 2 {
                break;
            }
            self.ensure_cover_for_track(&tracks[i]);
        }
    }

    pub(crate) fn play_from_visible(&mut self, idx: usize) {
        let Some((play_gen, track)) = self.playback.queue.select_from(&self.library.tracks, idx)
        else {
            return;
        };
        self.cancel_flow_start();
        self.playback.active_flow_mood_id = match &self.library.active_section {
            NavSection::Flow(id, _) => Some(id.clone()),
            _ => None,
        };
        self.playback.flow_request += 1;
        self.playback.flow_refill = FlowRefill::default();
        self.dispatch_play(play_gen, track);
    }

    pub(crate) fn play_next(&mut self) {
        self.cancel_flow_start();
        if let Some((play_gen, track)) = self.playback.queue.next_track() {
            self.dispatch_play(play_gen, track);
        }
    }

    pub(crate) fn play_prev(&mut self) {
        self.cancel_flow_start();
        match self
            .playback
            .queue
            .prev_track(self.playback.snap.position_secs)
        {
            PrevStep::Rewind => self.seek(Duration::ZERO),
            PrevStep::Play(play_gen, track) => self.dispatch_play(play_gen, *track),
            PrevStep::None => {}
        }
    }

    fn ensure_cover_for_track(&mut self, track: &Track) {
        if !track.cover_id.is_empty() {
            self.ensure_cover_key(&format!("thumb/{}", track.cover_id));
        }
    }

    fn seek(&mut self, pos: Duration) {
        self.playback.flow_refill.waiting = false;
        if self.playback.restored || self.playback.snap.needs_reload {
            self.playback.snap.position_secs = pos.as_secs_f32();
        }
        if !self.playback.restored {
            self.audio.seek(self.playback.snap.play_id, pos);
        }
    }

    fn pause(&mut self) {
        self.cancel_flow_start();
        self.playback.flow_refill.waiting = false;
        self.playback.snap.is_playing = false;
        self.audio.pause();
    }

    pub(crate) fn play_or_toggle(&mut self, toggle: bool) {
        self.cancel_flow_start();
        match self.playback.decide_play_action(toggle) {
            PlayAction::Pause => self.pause(),
            PlayAction::WaitFlow => {
                self.playback.flow_refill.waiting = true;
                self.playback.flow_refill.failures = 0;
                self.library.status_error = None;
            }
            PlayAction::Retry {
                id,
                track,
                seek_secs,
            } => {
                self.dispatch_play(id, *track);
                if seek_secs > 0.0 {
                    self.audio.seek(id, Duration::from_secs_f32(seek_secs));
                }
            }
            PlayAction::ToggleAudio => self.audio.toggle_pause(),
            PlayAction::ResumeAudio => self.audio.resume(),
            PlayAction::None => {}
        }
    }

    pub(crate) fn dispatch_play(&mut self, play_gen: u64, track: Track) {
        self.playback.flow_refill.waiting = false;
        self.playback.flow_refill.failures = 0;
        self.playback.preloaded_for = None;
        self.playback.seeking_play = None;
        self.playback.restored = false;
        self.library.status_error = None;
        self.touch_track_cover(&track);
        let track = Arc::new(track);
        self.audio.select(play_gen, track.clone());
        self.resolve_stream(StreamRequest {
            play_id: play_gen,
            preload_for: None,
            track,
        });
    }

    fn resolve_stream(&mut self, req: StreamRequest) {
        // Keep only the most recent click while both HTTP requests are busy.
        if self.resolving >= MAX_STREAM_REQUESTS {
            self.pending_play = Some(req);
            return;
        }
        self.ensure_cover_for_track(&req.track);
        let client = self.client.clone();
        let tx = self.tx.clone();
        let prefer_flac = self.playback.prefer_flac;
        let is_play = req.preload_for.is_none();
        let play_id = req.play_id;
        let started = Instant::now();
        match thread::Builder::new()
            .name("stream-url".into())
            .spawn(move || {
                let result = client
                    .get_stream_url(&req.track, prefer_flac)
                    .map_err(|e| e.to_string());
                tracing::info!(
                    play_id = req.play_id,
                    preload = req.preload_for.is_some(),
                    ok = result.is_ok(),
                    elapsed_ms = started.elapsed().as_millis(),
                    "stream_lookup"
                );
                let _ = tx.unbounded_send(BackendEvent::StreamReady(req, result));
            }) {
            Ok(_) => self.resolving += 1,
            Err(e) => {
                if is_play {
                    self.audio
                        .preparation_failed(play_id, format!("Failed to start loading: {e}"));
                }
            }
        }
    }

    fn save_player(&self) {
        let Some(dir) = self
            .auth
            .session
            .as_ref()
            .and_then(|s| storage::account_dir(s.user_id))
        else {
            return;
        };
        let saved = storage::SavedPlayer::capture(
            &self.playback.queue,
            &self.playback.snap,
            self.playback.volume,
            self.playback.prefer_flac,
            self.playback.remember_queue,
            self.playback.active_flow_mood_id.as_deref(),
            self.playback.equalizer,
        );
        if storage::save(&dir.join("player.json"), &saved).is_err() {
            tracing::warn!("player_save_failed");
        }
    }

    pub(crate) fn logout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Keyring deletion can outlive the window's shutdown timeout.
        let blocked =
            storage::autologin_path().is_some_and(|path| storage::block_autologin(&path).is_ok());
        self.save_player();
        self.kill_webview_child();
        let epoch = self.playback.reset_for_logout();
        self.pending_play = None;
        self.audio.stop();
        self.audio.set_equalizer(None);
        self.client.logout();
        // Replace client with an isolated instance so in-flight requests from the
        // logged-out session can never mutate a subsequent login's cookies/session.
        self.client = Arc::new(self.client.fresh_session_client());

        let delete_failed = self
            .cred_tx
            .unbounded_send(CredOp::Delete { epoch })
            .is_err();

        self.auth = AuthState {
            logout_unconfirmed: !blocked,
            login_error: if delete_failed {
                Some("Failed to delete saved session".into())
            } else if !blocked {
                Some(
                    "Failed to disable auto-login on disk. Wait for the session to be removed from keyring."
                        .into(),
                )
            } else {
                None
            },
            ..Default::default()
        };
        self.library.suggestions.requests.cancel();
        self.library = LibraryState::default();
        self.page_scroll = UniformListScrollHandle::new();
        self.navigation.cancel();
        self.library_request.invalidate();
        self.close_mini(cx);
        window.close_all_dialogs(cx);
        if self.queue_open {
            window.close_sheet(cx);
        }
        self.queue_open = false;
        self.queue_scroll = UniformListScrollHandle::new();
        self.image_cache
            .update(cx, |cache, cx| cache.clear(window, cx));
        self.sync_media_controls();

        self.arl_input.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.set_masked(true, window, cx);
        });
        self.search_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.artist_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.track_filter_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.seek_slider
            .update(cx, |s, cx| s.set_value(0.0, window, cx));

        cx.notify();
    }

    fn load_favorites(&mut self) {
        let epoch = self.playback.queue.auth_epoch();
        let request = self.library_request.clone();
        let loved_cache = self
            .auth
            .session
            .as_ref()
            .and_then(|s| storage::account_dir(s.user_id))
            .and_then(|dir| storage::page_path(&dir, &NavSection::Loved));
        let client = self.client.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            if let Some(cached) = loved_cache.as_deref().and_then(storage::read::<Vec<Track>>) {
                let ids = cached.into_iter().map(|t| t.id).collect();
                let _ = tx.unbounded_send(BackendEvent::FavoritesLoaded {
                    epoch,
                    tracks: Some(ids),
                    albums: None,
                    artists: None,
                });
            }
            let tracks = client.get_favorite_track_ids().ok().or_else(|| {
                client
                    .get_loved_tracks(|| request.current())
                    .ok()
                    .map(|list| list.into_iter().map(|t| t.id).collect())
            });
            let albums = client.get_user_albums(|| request.current()).ok();
            let artists = client.get_user_artists(|| request.current()).ok();
            let _ = tx.unbounded_send(BackendEvent::FavoritesLoaded {
                epoch,
                tracks,
                albums,
                artists,
            });
        });
    }

    pub(crate) fn is_track_liked(&self, track_id: &str) -> bool {
        !track_id.is_empty() && self.library.liked_tracks.contains(track_id)
    }

    pub(crate) fn track_like_pulse(&self, track_id: &str) -> Option<u64> {
        self.library
            .like_pulse
            .as_ref()
            .and_then(|(id, seq)| (id == track_id).then_some(*seq))
    }

    pub(crate) fn toggle_track_like(&mut self, track: Track, cx: &mut Context<Self>) {
        if track.id.is_empty() || track.id == "0" {
            return;
        }
        let liked = !self.library.liked_tracks.contains(&track.id);
        if liked {
            self.library.liked_tracks.insert(track.id.clone());
            self.library.like_pulse_seq = self.library.like_pulse_seq.wrapping_add(1);
            self.library.like_pulse = Some((track.id.clone(), self.library.like_pulse_seq));
        } else {
            self.library.liked_tracks.remove(&track.id);
            if self
                .library
                .like_pulse
                .as_ref()
                .is_some_and(|(id, _)| id == &track.id)
            {
                self.library.like_pulse = None;
            }
        }
        self.library.status_error = None;

        if self.library.active_section == NavSection::Loved {
            let mut updated = (*self.library.tracks).clone();
            if liked {
                if !updated.iter().any(|t| t.id == track.id) {
                    updated.insert(0, track.clone());
                }
            } else {
                updated.retain(|t| t.id != track.id);
            }
            self.set_tracklist(Arc::new(updated));
        }

        let loved_cache = self
            .auth
            .session
            .as_ref()
            .and_then(|s| storage::account_dir(s.user_id))
            .and_then(|dir| storage::page_path(&dir, &NavSection::Loved));
        let epoch = self.playback.queue.auth_epoch();
        let client = self.client.clone();
        let tx = self.tx.clone();
        let track_id = track.id.clone();
        cx.background_executor()
            .spawn(async move {
                let error = client
                    .set_track_favorite(&track_id, liked)
                    .err()
                    .map(|e| format!("Failed to update favorite tracks: {e}"));
                if error.is_none()
                    && let Some(path) = loved_cache
                {
                    let _ = std::fs::remove_file(path);
                }
                let _ = tx.unbounded_send(BackendEvent::TrackLikeDone {
                    epoch,
                    track_id,
                    liked,
                    error,
                });
            })
            .detach();

        App::notify(cx, self.player.entity_id());
        cx.notify();
    }

    pub(crate) fn is_playlist_liked(&self, id: &str) -> bool {
        self.library.playlists.iter().any(|p| p.id == id)
    }

    pub(crate) fn is_playlist_owned(&self, id: &str) -> bool {
        let Some(uid) = self.auth.session.as_ref().map(|s| s.user_id) else {
            return false;
        };
        self.library
            .playlists
            .iter()
            .any(|p| p.id == id && p.creator_id == Some(uid))
    }

    pub(crate) fn toggle_playlist_like(
        &mut self,
        summary: PlaylistSummary,
        cx: &mut Context<Self>,
    ) {
        if self.library.saving_playlist
            || summary.id.is_empty()
            || self.is_playlist_owned(&summary.id)
        {
            return;
        }
        let liked = !self.is_playlist_liked(&summary.id);
        if liked {
            self.library.playlists.insert(0, summary.clone());
        } else {
            self.library.playlists.retain(|p| p.id != summary.id);
        }
        self.library.status_error = None;

        let playlists_cache = self
            .auth
            .session
            .as_ref()
            .and_then(|s| storage::account_dir(s.user_id))
            .map(|dir| (dir.join("playlists.json"), self.library.playlists.clone()));

        let epoch = self.playback.queue.auth_epoch();
        let client = self.client.clone();
        let tx = self.tx.clone();
        cx.background_executor()
            .spawn(async move {
                if let Some((path, items)) = playlists_cache {
                    let _ = storage::save(&path, &items);
                }
                let error = client
                    .set_playlist_favorite(&summary.id, liked)
                    .err()
                    .map(|e| format!("Failed to update favorite playlists: {e}"));
                let _ = tx.unbounded_send(BackendEvent::PlaylistLikeDone {
                    epoch,
                    summary,
                    liked,
                    error,
                });
            })
            .detach();
        cx.notify();
    }

    pub(crate) fn is_album_liked(&self, id: u64) -> bool {
        id != 0 && self.library.liked_albums.contains(&id)
    }

    pub(crate) fn toggle_album_like(&mut self, album: AlbumSummary, cx: &mut Context<Self>) {
        if album.id == 0 {
            return;
        }
        let liked = !self.is_album_liked(album.id);
        if liked {
            self.library.liked_albums.insert(album.id);
            if !self.library.albums.iter().any(|a| a.id == album.id) {
                self.library.albums.insert(0, album.clone());
            }
        } else {
            self.library.liked_albums.remove(&album.id);
            self.library.albums.retain(|a| a.id != album.id);
        }
        self.library.status_error = None;

        let epoch = self.playback.queue.auth_epoch();
        let client = self.client.clone();
        let tx = self.tx.clone();
        cx.background_executor()
            .spawn(async move {
                let error = client
                    .set_album_favorite(album.id, liked)
                    .err()
                    .map(|e| format!("Failed to update favorite albums: {e}"));
                let _ = tx.unbounded_send(BackendEvent::AlbumLikeDone {
                    epoch,
                    album,
                    liked,
                    error,
                });
            })
            .detach();
        cx.notify();
    }

    pub(crate) fn is_artist_liked(&self, id: u64) -> bool {
        id != 0 && self.library.liked_artists.contains(&id)
    }

    pub(crate) fn close_artist_picker(&mut self) {
        if self.library.picker.remaining != 0 {
            return;
        }
        self.library.picker = Default::default();
        if matches!(self.library.active_section, NavSection::PickArtists(..)) {
            self.navigate_to(NavSection::Artists);
        }
    }

    pub(crate) fn add_picked_artists(&mut self, cx: &mut Context<Self>) {
        let picker = &mut self.library.picker;
        if picker.remaining != 0 {
            return;
        }
        picker
            .selected
            .retain(|id, _| !self.library.liked_artists.contains(id));
        if picker.selected.is_empty() {
            self.close_artist_picker();
            cx.notify();
            return;
        }
        let ids: Vec<_> = picker.selected.keys().copied().collect();
        picker.remaining = ids.len();
        picker.save_failed = false;
        let epoch = self.playback.queue.auth_epoch();
        let request = self.library_request.clone();
        let client = self.client.clone();
        let tx = self.tx.clone();
        cx.background_executor()
            .spawn(async move {
                for id in ids {
                    if !request.current() || tx.is_closed() {
                        break;
                    }
                    let success = client.set_artist_favorite(id, true).is_ok();
                    let _ = tx.unbounded_send(BackendEvent::ArtistAdded { epoch, id, success });
                }
            })
            .detach();
        cx.notify();
    }

    pub(crate) fn toggle_artist_like(&mut self, artist: ArtistSummary, cx: &mut Context<Self>) {
        if artist.id == 0 {
            return;
        }
        let liked = !self.is_artist_liked(artist.id);
        if liked {
            self.library.liked_artists.insert(artist.id);
            if !self.library.artists.iter().any(|a| a.id == artist.id) {
                self.library.artists.insert(0, artist.clone());
            }
        } else {
            self.library.liked_artists.remove(&artist.id);
            self.library.artists.retain(|a| a.id != artist.id);
        }
        self.library.status_error = None;

        let epoch = self.playback.queue.auth_epoch();
        let client = self.client.clone();
        let tx = self.tx.clone();
        cx.background_executor()
            .spawn(async move {
                let error = client
                    .set_artist_favorite(artist.id, liked)
                    .err()
                    .map(|e| format!("Failed to update favorite artists: {e}"));
                let _ = tx.unbounded_send(BackendEvent::ArtistLikeDone {
                    epoch,
                    artist,
                    liked,
                    error,
                });
            })
            .detach();
        cx.notify();
    }

    pub(crate) fn set_light_theme(&mut self, light: bool, cx: &mut Context<Self>) {
        if self.light_theme == light {
            return;
        }
        self.light_theme = light;
        cx.background_executor()
            .spawn(async move {
                storage::save_ui_prefs(&storage::UiPrefs { light_theme: light });
            })
            .detach();
        ui::apply_theme(light, cx);
        cx.notify();
    }
}

impl Drop for DeezerApp {
    fn drop(&mut self) {
        self.save_player();
        self.kill_webview_child();
    }
}

enum PaneKind {
    Sidebar,
    Content,
    Player,
    Mini(AnyWindowHandle),
}

// Keep the existing event handlers on DeezerApp. Only the player is invalidated on progress ticks.
pub(crate) struct Pane {
    owner: WeakEntity<DeezerApp>,
    kind: PaneKind,
}

impl Pane {
    fn new(cx: &mut Context<DeezerApp>, kind: PaneKind) -> Entity<Self> {
        let owner = cx.entity();
        cx.new(|cx| {
            cx.observe(&owner, |_, _, cx| cx.notify()).detach();
            Self {
                owner: owner.downgrade(),
                kind,
            }
        })
    }
}

impl Render for Pane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.owner
            .update(cx, |app, cx| {
                if matches!(self.kind, PaneKind::Content)
                    && std::mem::take(&mut app.library.reset_track_filter_input)
                    && app.track_filter_input.read(cx).value().as_ref() != app.library.track_filter
                {
                    app.track_filter_input.update(cx, |input, cx| {
                        input.set_value(app.library.track_filter.clone(), window, cx)
                    });
                }
                match self.kind {
                    PaneKind::Sidebar => app.render_sidebar(window, cx).into_any_element(),
                    PaneKind::Content if app.playback.view != PlayerView::Library => {
                        app.render_now_playing(window, cx).into_any_element()
                    }
                    PaneKind::Content => app.render_workspace(window, cx).into_any_element(),
                    PaneKind::Player => app.render_player_bar(window, cx).into_any_element(),
                    PaneKind::Mini(main) => app.render_mini(main, window, cx).into_any_element(),
                }
            })
            .unwrap_or_else(|_| div().into_any_element())
    }
}

impl DeezerApp {
    fn render_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.auth.session.is_none() {
            return self.render_login(window, cx).into_any_element();
        }

        Self::with_shortcuts(h_flex().image_cache(self.image_cache.clone()), window, cx)
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .overflow_hidden()
            .children((self.playback.view == PlayerView::Library).then(|| {
                self.sidebar.clone().cached(
                    StyleRefinement::default()
                        .w(px(self.sidebar_width(window)))
                        .h_full()
                        .flex_shrink_0(),
                )
            }))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .child(
                        self.content
                            .clone()
                            .cached(StyleRefinement::default().flex_1().min_h_0().w_full()),
                    )
                    .child(
                        self.player.clone().cached(
                            StyleRefinement::default()
                                .w_full()
                                .h(px(ui::PLAYER_HEIGHT))
                                .flex_shrink_0(),
                        ),
                    ),
            )
            .into_any_element()
    }
}

impl Render for DeezerApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = self.render_body(window, cx);
        #[cfg(target_os = "linux")]
        if matches!(window.window_decorations(), Decorations::Client { .. }) {
            let bar = component::TitleBar::new()
                .child("Reezer")
                .on_close_window(cx.listener(|app, _, window, cx| app.request_close(window, cx)));
            return v_flex()
                .size_full()
                .child(bar)
                .child(div().flex_1().min_h_0().w_full().child(body))
                .into_any_element();
        }
        body
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let smoke_test = args.iter().any(|a| a == "--smoke-test");
    if args.iter().any(|a| a == "--webview-login") {
        if let Err(e) = webview_login::run_webview_login_child(smoke_test) {
            eprintln!("WebView login error: {e}");
            std::process::exit(1);
        }
        return;
    }

    let _logs = if smoke_test {
        None
    } else {
        diagnostics::start()
            .map_err(|_| eprintln!("event=log_init_failed"))
            .ok()
    };

    application().with_assets(assets::AllAssets).run(move |cx| {
        init(cx);
        let prefs = storage::load_ui_prefs();
        ui::apply_theme(prefs.light_theme, cx);

        let bounds = Bounds::centered(None, size(px(1360.0), px(860.0)), cx);
        let options = WindowOptions {
            app_id: Some("reezer".into()),
            window_min_size: Some(size(px(800.), px(540.))),
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Reezer".into()),
                ..Default::default()
            }),
            ..Default::default()
        };

        open_window(options, cx, move |window, cx| {
            #[cfg(windows)]
            platform::apply_window_icon(window);
            cx.new(|cx| DeezerApp::new(window, cx, smoke_test))
        })
        .detach_and_log_err(cx);
    });
}
