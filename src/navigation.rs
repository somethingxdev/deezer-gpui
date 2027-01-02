use crate::deezer::{
    AlbumSummary, ArtistPage, ArtistSummary, CollectionInfo, DeezerClient, HomeShelf, SearchKind,
    SearchResults, Track,
};
use crate::storage::{self, CacheRequest};
use crate::{BackendEvent, DeezerApp, NavSection};
use gpui_kit::{App, Context};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

pub(super) enum Page {
    Channel(Vec<HomeShelf>),
    Albums(Vec<AlbumSummary>),
    Artists(Vec<ArtistSummary>),
    Suggestions(Vec<ArtistSummary>),
    Artist(Box<ArtistPage>),
    Search(SearchKind, Box<SearchResults>),
    Info(Option<Box<CollectionInfo>>),
    Tracks(Arc<Vec<Track>>),
}

#[derive(Default)]
pub(super) struct Navigation {
    request: CacheRequest,
    running: usize,
    pending: bool,
}

impl Navigation {
    pub(super) fn cancel(&mut self) {
        self.request.invalidate();
        self.pending = false;
    }

    fn start(&mut self) -> Option<CacheRequest> {
        self.pending = self.running >= 2;
        if self.pending {
            return None;
        }
        self.running += 1;
        Some(self.request.clone())
    }
}

impl DeezerApp {
    pub(crate) fn suggest_tracks(&mut self, query: &str, cx: &mut Context<Self>) {
        let suggestions = &mut self.library.suggestions;
        suggestions.reset(query);
        App::notify(cx, self.content.entity_id());
        if !suggestions.loading {
            return;
        }
        let request = suggestions.requests.request.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(180))
                .await;
            if request.current() {
                let _ = this.update(cx, |app, cx| app.fetch_suggestions(cx));
            }
        })
        .detach();
    }

    fn fetch_suggestions(&mut self, cx: &mut Context<Self>) {
        let suggestions = &mut self.library.suggestions;
        let Some(request) = suggestions.requests.start() else {
            return;
        };
        let query = suggestions.query.clone();
        let client = self.client.clone();
        let epoch = self.playback.queue.auth_epoch();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.track_suggestions(&query) })
                .await;
            let _ = this.update(cx, |app, cx| {
                if epoch != app.playback.queue.auth_epoch() {
                    return;
                }
                let suggestions = &mut app.library.suggestions;
                suggestions.requests.running -= 1;
                if suggestions.requests.pending {
                    app.fetch_suggestions(cx);
                } else if request.current() {
                    suggestions.loading = false;
                    suggestions.failed = result.is_err();
                    suggestions.tracks = result.unwrap_or_default();
                    App::notify(cx, app.content.entity_id());
                }
            });
        })
        .detach();
    }

    pub(crate) fn set_tracklist(&mut self, tracks: Arc<Vec<Track>>) {
        self.library.tracklist_seconds = tracks.iter().map(|t| u64::from(t.duration_secs)).sum();
        self.library.tracks = tracks;
        self.refresh_track_filter();
    }

    pub(crate) fn refresh_artist_albums(&mut self) {
        let Some(page) = &self.library.artist_page else {
            self.library.artist_album_indices.clear();
            return;
        };
        let filter = self.library.artist_album_filter;
        let mut indices: Vec<usize> = page
            .albums
            .iter()
            .enumerate()
            .filter_map(|(i, a)| {
                let keep = match filter {
                    1 => a.record_type == crate::deezer::AlbumKind::Album,
                    2 => matches!(
                        a.record_type,
                        crate::deezer::AlbumKind::Single | crate::deezer::AlbumKind::Ep
                    ),
                    3 => a.record_type == crate::deezer::AlbumKind::Compilation,
                    4 => a.is_featured,
                    _ => true,
                };
                keep.then_some(i)
            })
            .collect();
        if self.library.artist_album_sort_newest {
            indices.sort_by(|&a, &b| {
                page.albums[b]
                    .release_date
                    .cmp(&page.albums[a].release_date)
            });
        } else {
            indices.sort_by_key(|&i| {
                let a = &page.albums[i];
                std::cmp::Reverse((a.nb_fan, a.rank))
            });
        }
        self.library.artist_album_indices = indices;
    }

    pub(crate) fn load_section(&mut self, section: NavSection) {
        self.library.suggestions.reset("");
        self.navigation.cancel();
        self.page_scroll = gpui_kit::UniformListScrollHandle::new();
        let leaving_search = !matches!(section, NavSection::Search(..));
        self.library.active_section = section;
        let retry = self.library.status_error.take().is_some();
        self.library.collection = None;
        self.library.channel_shelves.clear();
        self.library.channel_offsets.clear();
        self.library.track_filter.clear();
        self.library.reset_track_filter_input = true;
        self.set_tracklist(Arc::default());
        self.library.artist_page = None;
        self.library.artist_album_indices.clear();
        self.library.is_loading_tracks = false;
        if leaving_search && !self.library.search.query.is_empty() {
            self.library.search = Arc::default();
        }

        match &self.library.active_section {
            NavSection::Search(q, kind) if q == &self.library.search.query => {
                if matches!(kind, SearchKind::All | SearchKind::Tracks) {
                    self.set_tracklist(self.library.search.tracks.clone());
                }
                return;
            }
            NavSection::Search(..) => self.library.search = Arc::default(),
            NavSection::PickArtists(..) => {
                self.library.picker.results.clear();
                self.library.picker.reviewing = false;
                if self.library.picker.remaining == 0 {
                    self.library
                        .picker
                        .selected
                        .retain(|id, _| !self.library.liked_artists.contains(id));
                }
            }
            NavSection::Artists if self.library.picker.remaining > 0 => return,
            NavSection::Home => {
                if self.library.home_feed.shelves.is_empty() && !self.library.is_loading_home {
                    self.load_home_feed();
                }
                return;
            }
            NavSection::Playlists => {
                if self.library.playlists.is_empty() || retry {
                    self.load_playlists();
                }
                return;
            }
            NavSection::Flow(id, _) if self.playback.active_flow_mood_id.as_ref() == Some(id) => {
                self.set_tracklist(self.playback.queue.tracks().clone());
                return;
            }
            NavSection::Artist(..) => {
                self.library.artist_tab = 0;
                self.library.artist_album_filter = 0;
                self.library.artist_album_sort_newest = true;
            }
            _ => {}
        }
        self.library.is_loading_tracks = true;
        self.start_section_load();
    }

    pub(crate) fn search_picker(&mut self, query: String, cx: &mut Context<Self>) {
        let NavSection::PickArtists(_, current) = &mut self.library.active_section else {
            return;
        };
        if *current == query {
            return;
        }
        *current = query;
        self.navigation.cancel();
        self.library.picker.results.clear();
        self.library.picker.reviewing = false;
        self.library.status_error = None;
        self.library.is_loading_tracks = true;
        let request = self.navigation.request.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(280))
                .await;
            if request.current() {
                let _ = this.update(cx, |app, cx| {
                    app.start_section_load();
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn expand_search(&mut self) {
        if self.library.is_loading_tracks
            || !matches!(self.library.active_section, NavSection::Search(..))
        {
            return;
        }
        self.library.status_error = None;
        self.navigation.cancel();
        self.library.is_loading_tracks = true;
        self.start_section_load();
    }

    fn start_section_load(&mut self) {
        let Some(request) = self.navigation.start() else {
            return;
        };
        let section = match &self.library.active_section {
            NavSection::Search(q, _) if q != &self.library.search.query => {
                NavSection::Search(q.clone(), SearchKind::All)
            }
            other => other.clone(),
        };
        let path = self
            .auth
            .session
            .as_ref()
            .and_then(|s| storage::account_dir(s.user_id))
            .and_then(|dir| storage::page_path(&dir, &section));
        let client = self.client.clone();
        let tx = self.tx.clone();
        if let Err(e) = thread::Builder::new()
            .name("library".into())
            .spawn(move || {
                let publish = |result, intermediate| {
                    let _ = tx.unbounded_send(BackendEvent::Page {
                        request: request.clone(),
                        result,
                        intermediate,
                    });
                };
                if request.current()
                    && let Some(tracks) = path.as_deref().and_then(storage::read)
                {
                    publish(Ok(Page::Tracks(tracks)), true);
                }
                let result =
                    fetch_page(&client, &section, &request, |page| publish(Ok(page), true))
                        .map_err(|e| e.to_string());
                if let (Ok(Page::Tracks(tracks)), Some(path)) = (&result, path) {
                    storage::cache_page(&path, tracks, &request);
                }
                if result.is_ok()
                    && request.current()
                    && matches!(section, NavSection::Album(..) | NavSection::Playlist(..))
                {
                    // Track playback is available while optional metadata is still loading.
                    publish(result, true);
                    let info = match &section {
                        NavSection::Album(id, ..) => client.album_info(*id),
                        NavSection::Playlist(id, _) => client.playlist_info(id),
                        _ => unreachable!(),
                    };
                    publish(Ok(Page::Info(info.ok().map(Box::new))), false);
                } else {
                    publish(result, false);
                }
            })
        {
            self.navigation.running -= 1;
            self.library.is_loading_tracks = false;
            self.library.status_error = Some(format!("Failed to start loading section: {e}"));
        }
    }

    pub(super) fn page_loaded(
        &mut self,
        request: CacheRequest,
        result: Result<Page, String>,
        intermediate: bool,
    ) -> bool {
        if !intermediate {
            self.navigation.running -= 1;
            if self.navigation.pending {
                self.start_section_load();
                return !self.library.is_loading_tracks;
            }
        }
        if !request.current() {
            return false;
        }
        self.library.is_loading_tracks = false;
        match result {
            Ok(Page::Channel(shelves)) => self.library.channel_shelves = shelves,
            Ok(Page::Albums(items)) => {
                self.library.liked_albums = items.iter().map(|a| a.id).collect();
                self.library.albums = items;
            }
            Ok(Page::Artists(items)) => {
                self.library.liked_artists = items.iter().map(|a| a.id).collect();
                self.library.artists = items;
            }
            Ok(Page::Suggestions(items)) => self.library.picker.results = items,
            Ok(Page::Search(kind, results)) => {
                Arc::make_mut(&mut self.library.search).replace(kind, *results);
                if matches!(
                    self.library.active_section,
                    NavSection::Search(_, SearchKind::All | SearchKind::Tracks)
                ) {
                    self.set_tracklist(self.library.search.tracks.clone());
                }
            }
            Ok(Page::Info(info)) => self.library.collection = info,
            Ok(Page::Tracks(tracks)) => {
                if self.library.active_section == NavSection::Loved {
                    self.library.liked_tracks = tracks.iter().map(|t| t.id.clone()).collect();
                }
                self.set_tracklist(tracks);
            }
            Ok(Page::Artist(page)) => {
                self.set_tracklist(page.top_tracks.clone());
                self.library.artist_page = Some(page);
                self.refresh_artist_albums();
            }
            Err(error) => self.library.status_error = Some(error),
        }
        true
    }
}

fn fetch_page(
    client: &DeezerClient,
    section: &NavSection,
    request: &CacheRequest,
    preview: impl FnOnce(Page),
) -> anyhow::Result<Page> {
    let current = || request.current();
    anyhow::ensure!(current(), "Loading cancelled");
    let tracks = match section {
        NavSection::Albums => return client.get_user_albums(current).map(Page::Albums),
        NavSection::Artists => return client.get_user_artists(current).map(Page::Artists),
        NavSection::PickArtists(genre, query) => {
            return client
                .artist_suggestions(*genre, query)
                .map(Page::Suggestions);
        }
        NavSection::Artist(id, name) => {
            return client
                .get_artist_page(*id, name, current, |page| {
                    preview(Page::Artist(Box::new(page)))
                })
                .map(|p| Page::Artist(Box::new(p)));
        }
        NavSection::Search(q, kind) => {
            return client
                .search(q, *kind, current)
                .map(|results| Page::Search(*kind, Box::new(results)));
        }
        NavSection::Channel(path, _) => return client.get_channel(path).map(Page::Channel),
        NavSection::Loved => client.get_loved_tracks(current),
        NavSection::History => client.listening_history(),
        NavSection::Playlist(id, _) => client.get_playlist_tracks(id, current),
        NavSection::Album(id, title, cover) => client.get_album_tracks(*id, title, cover, current),
        NavSection::SmartTracklist(id, _) => client.get_smart_tracklist_tracks(id),
        NavSection::Radio(id, _) => client.get_radio_tracks(id),
        NavSection::ArtistRadio(id, ..) => client.artist_radio(*id),
        NavSection::TrackRadio(id, ..) => client.track_radio(*id),
        NavSection::Flow(cfg, _) => client.get_flow_tracks(cfg),
        NavSection::Home | NavSection::Playlists => unreachable!("handled in load_section"),
    }?;
    Ok(Page::Tracks(tracks.into()))
}

#[test]
fn suggestions_follow_the_latest_query_and_reset_keyboard_selection() {
    let mut hints = crate::state::Suggestions::default();
    hints.reset(" ы ");
    assert!(!hints.loading);
    hints.reset(" лун ");
    assert_eq!(hints.query, "лун");
    let old = hints.requests.start().unwrap();
    hints.reset("луна");
    assert!(!old.current());
    hints.tracks = vec![Track::default(); 2];
    hints.step(false);
    assert_eq!(hints.selected, Some(1));
    hints.step(true);
    assert_eq!(hints.selected, Some(0));
    hints.reset("");
    assert!(!hints.loading && hints.tracks.is_empty() && hints.selected.is_none());
}

#[test]
fn rapid_navigation_only_keeps_the_last_pending_section() {
    let mut nav = Navigation::default();
    let first = nav.start().unwrap();
    nav.cancel();
    let second = nav.start().unwrap();
    for _ in 0..30 {
        nav.cancel();
        assert!(nav.start().is_none());
    }
    assert!(!first.current() && !second.current());
    assert!(nav.pending && nav.running == 2);
    nav.running -= 1;
    let last = nav.start().unwrap();
    assert!(!nav.pending && last.current());
    nav.cancel();
    assert!(!last.current() && !nav.pending);
}
