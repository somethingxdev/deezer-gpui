mod artist;
mod collection;
mod covers;
mod lyrics;
mod models;
mod parsers;
mod playlist;
mod search;
mod track_info;
pub use track_info::TrackInfo;

#[cfg(test)]
mod tests;

pub use collection::CollectionInfo;
pub use covers::{index_and_prune_cover_cache, parse_cover_key};
pub use lyrics::Lyrics;
pub use models::{
    AlbumKind, AlbumSummary, ArtistAlbum, ArtistPage, ArtistPlaylist, ArtistSummary, HomeCard,
    HomeFeed, HomeItemTarget, HomeShelf, HomeShelfLayout, PlaylistSummary, RelatedArtist,
    SearchKind, StreamInfo, Track, UserSession, default_flow_moods,
};
#[cfg(test)]
pub use parsers::parse_gw_track;
pub(crate) use playlist::{PlaylistEdit, PlaylistSaved};
pub use search::SearchResults;

use anyhow::{Context, Result, anyhow, bail, ensure};
use covers::{ensure_cover_file, extract_public_cover_key, make_cover_key};
use parsers::{
    data_rows, extract_gw_results, extract_media_stream, fallback_id, is_license_token_expired,
    matching_edition, parse_album_kind, parse_gw_artist_page, parse_gw_track as parse_gw_song,
    parse_home_feed, parse_profile_playlist, parse_public_track, parse_results, val_to_string,
    val_to_u64,
};
use rustc_hash::FxHashSet;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::hash::Hash;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

pub(super) const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[derive(Clone, Debug)]
struct SessionInternal {
    public: UserSession,
    api_token: String,
    license_token: String,
}

pub struct DeezerClient {
    agent: ureq::Agent,
    cookies: RwLock<BTreeMap<String, String>>,
    session: RwLock<Option<SessionInternal>>,
    refresh_lock: Mutex<()>,
}

impl DeezerClient {
    pub fn new() -> Result<Self> {
        let tls =
            native_tls::TlsConnector::new().context("Failed to initialize TLS (native-tls)")?;
        let agent = ureq::AgentBuilder::new()
            .tls_connector(Arc::new(tls))
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(30))
            .build();
        Ok(Self {
            agent,
            cookies: RwLock::new(BTreeMap::new()),
            session: RwLock::new(None),
            refresh_lock: Mutex::new(()),
        })
    }

    pub fn agent_clone(&self) -> ureq::Agent {
        self.agent.clone()
    }

    /// Creates an isolated client sharing only the stateless TLS/HTTP agent, with empty
    /// cookies and session so stale in-flight requests cannot mutate a new session.
    pub fn fresh_session_client(&self) -> Self {
        Self {
            agent: self.agent.clone(),
            cookies: RwLock::new(BTreeMap::new()),
            session: RwLock::new(None),
            refresh_lock: Mutex::new(()),
        }
    }

    pub fn logout(&self) {
        if let Ok(mut c) = self.cookies.write() {
            c.clear();
        }
        if let Ok(mut s) = self.session.write() {
            *s = None;
        }
    }

    fn cookie_header(&self) -> String {
        let Ok(map) = self.cookies.read() else {
            return String::new();
        };
        map.iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ")
    }

    fn apply_set_cookies(map: &mut BTreeMap<String, String>, resp: &ureq::Response) {
        for raw in resp.all("set-cookie") {
            let Some(pair) = raw.split(';').next() else {
                continue;
            };
            let Some((k, v)) = pair.split_once('=') else {
                continue;
            };
            let key = k.trim();
            let val = v.trim();
            if key.is_empty() {
                continue;
            }
            if val.is_empty() || val.eq_ignore_ascii_case("deleted") {
                if key != "arl" {
                    map.remove(key);
                }
            } else {
                map.insert(key.to_string(), val.to_string());
            }
        }
    }

    fn update_cookies_from_response(&self, resp: &ureq::Response) {
        if let Ok(mut map) = self.cookies.write() {
            Self::apply_set_cookies(&mut map, resp);
        }
    }

    fn gw_call_once(&self, method: &str, api_token: &str, body: &Value) -> Result<Value> {
        extract_gw_results(self.gw_response(method, api_token, body)?)
    }

    fn gw_response(&self, method: &str, api_token: &str, body: &Value) -> Result<Value> {
        let url = format!(
            "https://www.deezer.com/ajax/gw-light.php?method={method}&input=3&api_version=1.0&api_token={api_token}"
        );
        let mut req = self
            .agent
            .post(&url)
            .set("User-Agent", USER_AGENT)
            .set("Accept-Language", "en-US,en;q=0.9")
            .set("Content-Type", "application/json; charset=utf-8");

        let cookie_hdr = self.cookie_header();
        if !cookie_hdr.is_empty() {
            req = req.set("Cookie", &cookie_hdr);
        }

        let resp = req
            .send_json(body)
            .with_context(|| format!("Deezer API network error ({method})"))?;

        self.update_cookies_from_response(&resp);
        resp.into_json()
            .with_context(|| format!("Invalid JSON from Deezer ({method})"))
    }

    fn refresh_session(&self, stale_api_token: Option<&str>) -> Result<()> {
        let _guard = self
            .refresh_lock
            .lock()
            .map_err(|_| anyhow!("Refresh lock poisoned"))?;
        if let Some(stale) = stale_api_token
            && self
                .session
                .read()
                .ok()
                .and_then(|s| s.as_ref().map(|x| x.api_token.clone()))
                .is_some_and(|cur| !cur.is_empty() && cur != stale)
        {
            return Ok(());
        }
        let arl = self
            .cookies
            .read()
            .ok()
            .and_then(|c| c.get("arl").cloned())
            .ok_or_else(|| anyhow!("No ARL session available to refresh token"))?;
        self.login_with_arl(&arl)?;
        Ok(())
    }

    fn current_license_token(&self) -> Result<String> {
        self.session
            .read()
            .ok()
            .and_then(|s| s.as_ref().map(|x| x.license_token.clone()))
            .filter(|t| !t.is_empty())
            .ok_or_else(|| anyhow!("Missing license_token — please sign in again"))
    }

    fn gw_call(&self, method: &str, body: Value) -> Result<Value> {
        let token = self
            .session
            .read()
            .ok()
            .and_then(|s| s.as_ref().map(|x| x.api_token.clone()))
            .unwrap_or_default();

        match self.gw_call_once(method, &token, &body) {
            Ok(v) => Ok(v),
            Err(e) if e.to_string().contains("VALID_TOKEN_REQUIRED") => {
                self.refresh_session(Some(&token))?;
                let new_token = self
                    .session
                    .read()
                    .ok()
                    .and_then(|s| s.as_ref().map(|x| x.api_token.clone()))
                    .unwrap_or_default();
                self.gw_call_once(method, &new_token, &body)
            }
            Err(e) => Err(e),
        }
    }

    fn get_public_json(&self, url: &str) -> Result<Value> {
        Ok(self
            .agent
            .get(url)
            .set("User-Agent", USER_AGENT)
            .call()?
            .into_json()?)
    }

    pub fn login_with_arl(&self, arl: &str) -> Result<UserSession> {
        let arl = arl.trim();
        if arl.is_empty() {
            bail!("ARL token is empty");
        }
        // Build fresh cookies locally so concurrent readers never observe a cleared sid.
        let check = || -> Result<(Value, BTreeMap<String, String>)> {
            let url = "https://www.deezer.com/ajax/gw-light.php?method=deezer.getUserData&input=3&api_version=1.0&api_token=";
            let resp = self
                .agent
                .post(url)
                .set("User-Agent", USER_AGENT)
                .set("Accept-Language", "en-US,en;q=0.9")
                .set("Content-Type", "application/json; charset=utf-8")
                .set("Cookie", &format!("arl={arl}"))
                .send_json(json!({}))
                .context("Deezer API network error (deezer.getUserData)")?;
            let mut next_cookies = BTreeMap::from([("arl".to_string(), arl.to_string())]);
            Self::apply_set_cookies(&mut next_cookies, &resp);
            let root: Value = resp
                .into_json()
                .context("Invalid JSON from Deezer (deezer.getUserData)")?;
            Ok((extract_gw_results(root)?, next_cookies))
        };
        let (res, next_cookies) = match check() {
            Err(e)
                if matches!(
                    e.downcast_ref::<ureq::Error>(),
                    Some(ureq::Error::Transport(_) | ureq::Error::Status(500..=599, _))
                ) =>
            {
                std::thread::sleep(Duration::from_millis(750));
                check()?
            }
            other => other?,
        };
        let user = &res["USER"];
        let user_id = val_to_u64(&user["USER_ID"]).unwrap_or(0);
        if user_id == 0 {
            if let Ok(mut c) = self.cookies.write() {
                c.clear();
            }
            bail!("Invalid or expired ARL token (USER_ID = 0)");
        }
        if let Ok(mut c) = self.cookies.write() {
            *c = next_cookies;
        }

        let api_token = val_to_string(&res["checkForm"]).unwrap_or_default();
        let user_name = val_to_string(&user["BLOG_NAME"])
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("User #{user_id}"));
        let loved_playlist_id = val_to_string(&user["LOVEDTRACKS_ID"]).unwrap_or_default();
        let opts = &user["OPTIONS"];
        let license_token = val_to_string(&opts["license_token"]).unwrap_or_default();
        let can_lossless = opts["web_lossless"].as_bool().unwrap_or(false)
            || opts["mobile_lossless"].as_bool().unwrap_or(false);

        let public = UserSession {
            user_id,
            user_name,
            loved_playlist_id,
            can_lossless,
        };
        if let Ok(mut s) = self.session.write() {
            *s = Some(SessionInternal {
                public: public.clone(),
                api_token,
                license_token,
            });
        }
        Ok(public)
    }

    pub fn get_loved_tracks(&self, current: impl Fn() -> bool) -> Result<Vec<Track>> {
        let loved_id = self
            .session
            .read()
            .ok()
            .and_then(|s| s.as_ref().map(|x| x.public.loved_playlist_id.clone()))
            .filter(|id| !id.is_empty())
            .ok_or_else(|| anyhow!("Favorite tracks playlist ID not found"))?;
        self.get_playlist_tracks(&loved_id, current)
    }

    pub fn listening_history(&self) -> Result<Vec<Track>> {
        let page = self.gw_call("user.getSongsHistory", json!({"start":0, "nb":100}))?;
        let rows = page["data"]
            .as_array()
            .context("Deezer history unavailable")?;
        rows.iter()
            .filter(|row| row["__TYPE__"].as_str().is_none_or(|kind| kind == "song"))
            .map(|row| parse_gw_song(row).context("Invalid track in Deezer history"))
            .collect()
    }

    pub fn get_favorite_track_ids(&self) -> Result<FxHashSet<String>> {
        favorite_track_id_pages(|start, limit| {
            self.gw_call(
                "song.getFavoriteIds",
                json!({ "start": start, "nb": limit }),
            )
        })
    }

    pub fn set_track_favorite(&self, track_id: &str, liked: bool) -> Result<()> {
        let sng_id = track_id
            .parse::<u64>()
            .ok()
            .filter(|&n| n != 0)
            .context("Invalid track ID")?;
        let method = if liked {
            "favorite_song.add"
        } else {
            "favorite_song.remove"
        };
        self.gw_call(method, json!({ "SNG_ID": sng_id }))?;
        Ok(())
    }

    pub fn set_playlist_favorite(&self, playlist_id: &str, liked: bool) -> Result<()> {
        let pid = playlist_id
            .parse::<u64>()
            .ok()
            .filter(|&n| n != 0)
            .context("Invalid playlist ID")?;
        let (method, body) = if liked {
            ("playlist.addFavorite", json!({ "PARENT_PLAYLIST_ID": pid }))
        } else {
            ("playlist.deleteFavorite", json!({ "PLAYLIST_ID": pid }))
        };
        self.gw_call(method, body)?;
        Ok(())
    }

    pub fn set_album_favorite(&self, album_id: u64, liked: bool) -> Result<()> {
        ensure!(album_id != 0, "Invalid album ID");
        let method = if liked {
            "album.addFavorite"
        } else {
            "album.deleteFavorite"
        };
        self.gw_call(method, json!({ "ALB_ID": album_id }))?;
        Ok(())
    }

    pub fn set_artist_favorite(&self, artist_id: u64, liked: bool) -> Result<()> {
        ensure!(artist_id != 0, "Invalid artist ID");
        let method = if liked {
            "artist.addFavorite"
        } else {
            "artist.deleteFavorite"
        };
        self.gw_call(method, json!({ "ART_ID": artist_id }))?;
        Ok(())
    }

    fn profile_page(&self, tab: &str, start: usize, nb: usize) -> Result<Value> {
        let user_id = self
            .session
            .read()
            .ok()
            .and_then(|s| s.as_ref().map(|x| x.public.user_id))
            .ok_or_else(|| anyhow!("Not signed in"))?;
        self.gw_call(
            "deezer.pageProfile",
            json!({ "user_id": user_id, "tab": tab, "start": start, "nb": nb }),
        )
    }

    fn profile_items<K: Hash + Eq, T>(
        &self,
        tab: &str,
        current: impl Fn() -> bool,
        parse: impl Fn(&Value) -> Option<(K, T)>,
    ) -> Result<Vec<T>> {
        paginate_profile_items(
            tab,
            current,
            |start, nb| self.profile_page(tab, start, nb),
            parse,
        )
    }

    pub fn get_user_playlists(&self, current: impl Fn() -> bool) -> Result<Vec<PlaylistSummary>> {
        self.profile_items("playlists", current, parse_profile_playlist)
    }

    pub fn get_user_albums(&self, current: impl Fn() -> bool) -> Result<Vec<AlbumSummary>> {
        self.profile_items("albums", current, |item| {
            let id = val_to_u64(&item["ALB_ID"]).filter(|&v| v != 0)?;
            let title = val_to_string(&item["ALB_TITLE"]).unwrap_or_else(|| "Album".into());
            let artist = val_to_string(&item["ART_NAME"]).unwrap_or_default();
            let pic = val_to_string(&item["ALB_PICTURE"]).unwrap_or_default();
            Some((
                id,
                AlbumSummary {
                    id,
                    title,
                    artist,
                    cover_key: make_cover_key("cover", &pic),
                    year: item["DIGITAL_RELEASE_DATE"]
                        .as_str()
                        .and_then(|date| date.get(..4))
                        .filter(|year| *year != "0000")
                        .unwrap_or_default()
                        .into(),
                    explicit: parsers::is_explicit_value(&item["EXPLICIT_LYRICS"]),
                },
            ))
        })
    }

    pub fn get_user_artists(&self, current: impl Fn() -> bool) -> Result<Vec<ArtistSummary>> {
        self.profile_items("artists", current, |item| {
            let id = val_to_u64(&item["ART_ID"]).filter(|&v| v != 0)?;
            let name = val_to_string(&item["ART_NAME"]).unwrap_or_else(|| "Artist".into());
            let pic = val_to_string(&item["ART_PICTURE"]).unwrap_or_default();
            Some((
                id,
                ArtistSummary {
                    id,
                    name,
                    cover_key: make_cover_key("artist", &pic),
                    fans: val_to_u64(&item["NB_FAN"]).unwrap_or(0),
                },
            ))
        })
    }

    pub fn get_playlist_tracks(
        &self,
        playlist_id: &str,
        current: impl Fn() -> bool,
    ) -> Result<Vec<Track>> {
        track_pages(
            current,
            |start, limit| {
                self.gw_call(
                    "playlist.getSongs",
                    json!({
                        "playlist_id": playlist_id,
                        "start": start,
                        "nb": limit
                    }),
                )
            },
            parse_gw_song,
        )
    }

    pub fn get_album_tracks(
        &self,
        id: u64,
        title: &str,
        cover: &str,
        current: impl Fn() -> bool,
    ) -> Result<Vec<Track>> {
        ensure!(id != 0, "Invalid album ID");
        // The gateway includes playback tokens, avoiding a song.getData call per track.
        if self.session.read().is_ok_and(|session| session.is_some())
            && let Ok(tracks) = track_pages(
                &current,
                |start, limit| {
                    self.gw_call(
                        "song.getListByAlbum",
                        json!({"alb_id":id.to_string(), "start":start, "nb":limit}),
                    )
                },
                |row| parse_gw_song(row).filter(|track| track.album_id == Some(id)),
            )
            && !tracks.is_empty()
        {
            return Ok(tracks);
        }
        let url = format!("https://api.deezer.com/album/{id}/tracks");
        track_pages(
            current,
            |start, limit| {
                Ok(self
                    .agent
                    .get(&url)
                    .set("User-Agent", USER_AGENT)
                    .query("index", &start.to_string())
                    .query("limit", &limit.to_string())
                    .call()
                    .context("Failed to load album")?
                    .into_json()?)
            },
            |row| parse_public_track(row, Some((id, title, cover))),
        )
    }

    pub fn get_charts(&self) -> Result<Vec<Track>> {
        let root = self
            .get_public_json("https://api.deezer.com/chart/0/tracks?limit=50")
            .context("Failed to load Deezer charts")?;
        parse_results(&root, |row| parse_public_track(row, None))
    }

    pub fn get_flow_tracks(&self, config_id: &str) -> Result<Vec<Track>> {
        let user_id = self
            .session
            .read()
            .ok()
            .and_then(|s| s.as_ref().map(|x| x.public.user_id))
            .ok_or_else(|| anyhow!("Not signed in"))?;

        let fetch_radio = |cfg: &str| -> Result<Vec<Track>> {
            let body = if cfg.is_empty() {
                json!({ "user_id": user_id })
            } else {
                json!({ "user_id": user_id, "config_id": cfg })
            };
            let res = self.gw_call("radio.getUserRadio", body)?;
            parse_results(&res, parse_gw_song)
        };

        let mut tracks = if config_id.is_empty() {
            match fetch_radio("") {
                Ok(tracks) if !tracks.is_empty() => tracks,
                _ => fetch_radio("default").context("Failed to load Flow")?,
            }
        } else {
            fetch_radio(config_id).context("Failed to load selected Flow")?
        };
        let mut seen = HashSet::new();
        tracks.retain(|t| seen.insert(t.id.clone()));
        Ok(tracks)
    }

    pub fn get_smart_tracklist_tracks(&self, smart_id: &str) -> Result<Vec<Track>> {
        let res = self.gw_call(
            "smartTracklist.getSongs",
            json!({ "smarttracklist_id": smart_id }),
        )?;
        parse_results(&res, parse_gw_song)
    }

    pub fn get_radio_tracks(&self, radio_id: &str) -> Result<Vec<Track>> {
        let res = self.gw_call("radio.getSongs", json!({ "radio_id": radio_id }))?;
        parse_results(&res, parse_gw_song)
    }

    pub fn track_radio(&self, id: u64) -> Result<Vec<Track>> {
        ensure!(id != 0, "Invalid track ID");
        let seed = id.to_string();
        let page = self
            .gw_call(
                "song.getSearchTrackMix",
                json!({"sng_id":seed, "start_with_input_track":true}),
            )
            .context("Couldn’t load track radio from Deezer.")?;
        let tracks = parse_results(&page, parse_gw_song)?;
        ensure!(
            tracks.iter().any(|t| t.id != seed),
            "Deezer has no radio recommendations for this track."
        );
        Ok(tracks)
    }

    fn get_artist_top_tracks(&self, artist_id: u64) -> Result<Vec<Track>> {
        if self.session.read().is_ok_and(|session| session.is_some())
            && let Ok(page) = self.gw_call(
                "artist.getTopTrack",
                json!({"art_id":artist_id.to_string(), "nb":artist::MAX_TOP}),
            )
            && let Ok(tracks) = parse_results(&page, parse_gw_song)
            && !tracks.is_empty()
        {
            return Ok(tracks);
        }
        let url = format!(
            "https://api.deezer.com/artist/{artist_id}/top?limit={}",
            artist::MAX_TOP
        );
        let root = self
            .get_public_json(&url)
            .context("Failed to load artist tracks")?;
        Ok(data_rows(&root)?
            .iter()
            .filter_map(|row| parse_public_track(row, None))
            .take(artist::MAX_TOP)
            .collect())
    }

    pub fn artist_radio(&self, id: u64) -> Result<Vec<Track>> {
        let root = self
            .get_public_json(&format!(
                "https://api.deezer.com/artist/{id}/radio?limit=50"
            ))
            .context("Failed to load artist radio")?;
        parse_results(&root, |row| parse_public_track(row, None))
    }

    pub fn get_artist_page(
        &self,
        artist_id: u64,
        fallback_name: &str,
        current: impl Fn() -> bool + Sync,
        preview: impl FnOnce(ArtistPage),
    ) -> Result<ArtistPage> {
        use artist::{MAX_ALBUMS, MAX_PLAYLISTS, MAX_RELATED, MAX_TOP, needs_more};

        ensure!(current(), "Loading cancelled");
        ensure!(artist_id != 0, "Invalid artist ID");
        let gateway = if self.session.read().is_ok_and(|session| session.is_some()) {
            self.gw_call(
                "deezer.pageArtist",
                json!({ "art_id": artist_id.to_string(), "lang": "en", "tab": 0 }),
            )
            .ok()
            .filter(|root| {
                root.is_object()
                    && val_to_u64(&root["DATA"]["ART_ID"]).is_none_or(|id| id == artist_id)
            })
        } else {
            None
        };
        ensure!(current(), "Loading cancelled");
        let root = gateway
            .or_else(|| self.public_artist_state(artist_id))
            .unwrap_or_default();
        ensure!(current(), "Loading cancelled");
        let mut page = parse_gw_artist_page(fallback_name, &root);
        let need_profile = page.id == 0
            || page.cover_key.is_empty()
            || val_to_u64(&root["DATA"]["NB_FAN"]).is_none();
        let need_top = needs_more(&root["TOP"], page.top_tracks.len(), MAX_TOP);
        let need_albums = page.needs_albums(&root["ALBUMS"]);
        let need_related = needs_more(
            &root["RELATED_ARTISTS"],
            page.related_artists.len(),
            MAX_RELATED,
        );
        let need_playlists = needs_more(
            &root["RELATED_PLAYLIST"],
            page.playlists.iter().filter(|p| !p.selected).count(),
            MAX_PLAYLISTS,
        );
        drop(root);

        // Make the complete top list playable while supplementary metadata loads.
        if !need_top
            && !page.top_tracks.is_empty()
            && (need_albums || need_related || need_playlists)
        {
            let mut initial = page.clone();
            if need_albums {
                initial.latest_release = None;
            }
            preview(initial);
        }

        let fetch = |needed, path: &str| {
            if needed && current() {
                self.get_public_json(&format!("https://api.deezer.com/artist/{artist_id}{path}"))
                    .ok()
            } else {
                None
            }
        };
        // At most two requests in flight per artist; stop scheduling on navigation.
        let (profile_res, top_res, albums_res, related_res, playlists_res) =
            std::thread::scope(|scope| {
                let fetch_extra = || {
                    (
                        fetch(need_albums, &format!("/albums?limit={MAX_ALBUMS}")),
                        fetch(need_related, &format!("/related?limit={MAX_RELATED}")),
                    )
                };
                let extra = if (need_albums || need_related)
                    && (need_profile || need_top || need_playlists)
                    && current()
                {
                    std::thread::Builder::new()
                        .spawn_scoped(scope, fetch_extra)
                        .ok()
                } else {
                    None
                };
                let profile = fetch(need_profile, "");
                let top = (need_top && current())
                    .then(|| self.get_artist_top_tracks(artist_id).ok())
                    .flatten();
                let playlists = fetch(need_playlists, &format!("/playlists?limit={MAX_PLAYLISTS}"));
                let (albums, related) =
                    extra.map_or_else(fetch_extra, |handle| handle.join().unwrap_or_default());
                (profile, top, albums, related, playlists)
            });

        ensure!(current(), "Loading cancelled");
        if let Some(profile) = profile_res
            && val_to_u64(&profile["id"]) == Some(artist_id)
        {
            page.merge_profile(&profile);
        }
        if let Some(top) = top_res {
            page.add_top_tracks(top);
        }
        if let Some(root) = albums_res {
            page.merge_public_albums(&root);
        }
        if let Some(root) = related_res
            && let Ok(rows) = data_rows(&root)
        {
            for artist in rows
                .iter()
                .take(MAX_RELATED)
                .filter_map(RelatedArtist::parse)
            {
                if artist.id != artist_id {
                    page.add_related(artist);
                }
            }
        }
        if let Some(root) = playlists_res
            && let Ok(rows) = data_rows(&root)
        {
            for playlist in rows
                .iter()
                .take(MAX_PLAYLISTS)
                .filter_map(|row| ArtistPlaylist::parse(row, false))
            {
                page.add_playlist(playlist);
            }
        }
        if current() {
            self.artist_genres(&mut page);
        }
        ensure!(current(), "Loading cancelled");
        ensure!(
            page.id != 0
                || !page.top_tracks.is_empty()
                || !page.albums.is_empty()
                || !page.cover_key.is_empty()
                || !page.bio.is_empty()
                || !page.related_artists.is_empty()
                || !page.playlists.is_empty(),
            "Failed to load artist page"
        );
        page.id = artist_id;
        Ok(page)
    }

    fn editorial_page(&self, path: &str) -> Result<Value> {
        let body = json!({
            "PAGE": path,
            "VERSION": "2.5",
            "SUPPORT": {
                "grid": ["channel", "album", "artist", "playlist", "radio", "smarttracklist", "flow", "track", "song", "mix"],
                "horizontal-grid": ["channel", "album", "artist", "playlist", "radio", "smarttracklist", "flow", "track", "song", "mix"],
                "small-horizontal-grid": ["channel", "album", "artist", "playlist", "radio", "smarttracklist", "track", "song", "mix"],
                "long-card-horizontal-grid": ["album", "artist", "playlist", "radio", "smarttracklist", "track", "song", "mix"],
                "filterable-grid": ["flow", "playlist", "album", "artist", "smarttracklist", "track", "mix"],
                "item-highlight": ["radio", "album", "playlist", "smarttracklist"],
                "large-card": ["album", "playlist", "smarttracklist"],
                "grid-preview-one": ["album", "playlist", "artist", "channel"],
                "grid-preview-two": ["album", "playlist", "artist", "channel"],
                "slideshow": ["album", "playlist", "artist", "channel"],
                "list": ["track", "song", "playlist", "album", "artist", "mix"],
                "ads": []
            },
            "LANG": "en",
            "OPTIONS": []
        });

        self.gw_call("page.get", body)
    }

    pub fn get_channel(&self, path: &str) -> Result<Vec<HomeShelf>> {
        let root = self
            .editorial_page(path)
            .context("Failed to load this page. Try refreshing.")?;
        parsers::parse_channel(&root)
    }

    pub fn get_home_feed(&self, current: impl Fn() -> bool) -> Result<HomeFeed> {
        let mut feed = match self.editorial_page("home") {
            Ok(root) => parse_home_feed(&root),
            Err(_) => HomeFeed {
                moods: default_flow_moods(),
                shelves: Vec::new(),
            },
        };

        // Ensure Home is never blank even if Deezer changes page.get schema.
        if feed.shelves.is_empty() {
            if current()
                && let Ok(profile) = self.profile_page("playlists", 0, 10)
                && let Ok(playlists) =
                    parse_results(&profile["TAB"]["playlists"], parse_profile_playlist)
                && !playlists.is_empty()
            {
                feed.shelves.push(HomeShelf {
                    title: "Your Playlists".into(),
                    subtitle: String::new(),
                    more: None,
                    layout: HomeShelfLayout::Cards,
                    items: playlists
                        .into_iter()
                        .take(10)
                        .map(|(_, p)| HomeCard {
                            title: p.title.clone(),
                            subtitle: crate::format::tracks(p.track_count),
                            detail: p.creator,
                            cover_key: p.cover_key,
                            is_round: false,
                            explicit: false,
                            target: HomeItemTarget::Playlist {
                                id: p.id,
                                title: p.title,
                            },
                        })
                        .collect(),
                });
            }
            if current()
                && let Ok(charts) = self.get_charts()
                && !charts.is_empty()
            {
                feed.shelves.push(HomeShelf {
                    title: "Mixes & Popular".into(),
                    subtitle: String::new(),
                    more: None,
                    layout: HomeShelfLayout::TrackGrid,
                    items: charts
                        .into_iter()
                        .take(12)
                        .map(|t| HomeCard {
                            title: t.title.to_string(),
                            subtitle: t.artist.to_string(),
                            detail: String::new(),
                            cover_key: make_cover_key("cover", &t.cover_id),
                            is_round: false,
                            explicit: t.explicit,
                            target: HomeItemTarget::Track(t),
                        })
                        .collect(),
                });
            }
        }

        if feed.shelves.is_empty() && feed.moods == default_flow_moods() {
            bail!("Failed to load Home. Please try again.");
        }
        Ok(feed)
    }

    pub fn get_stream_url(&self, track: &Track, prefer_flac: bool) -> Result<StreamInfo> {
        let mut alternative = track.fallback_id;
        match self.full_stream(&track.id, &track.track_token, prefer_flac, &mut alternative) {
            Ok(mut stream) => {
                stream.fallback_id = alternative;
                Ok(stream)
            }
            Err(error) => self.fallback_stream(track, alternative, prefer_flac, error),
        }
    }

    pub(crate) fn fallback_stream(
        &self,
        track: &Track,
        alternative: Option<u64>,
        prefer_flac: bool,
        mut error: anyhow::Error,
    ) -> Result<StreamInfo> {
        let original_id = track.id.parse::<u64>().ok();
        let public = std::cell::LazyCell::new(|| {
            self.get_public_json(&format!("https://api.deezer.com/track/{}", track.id))
                .unwrap_or(Value::Null)
        });
        let alternative = alternative
            .filter(|&id| Some(id) != original_id)
            .or_else(|| fallback_id(&public).filter(|&id| Some(id) != original_id))
            .or_else(|| {
                if public["readable"] != false || val_to_u64(&public["id"]) != original_id {
                    return None;
                }
                let isrc = public["isrc"].as_str()?;
                if isrc.len() != 12 || !isrc.bytes().all(|c| c.is_ascii_alphanumeric()) {
                    return None;
                }
                let candidate = self
                    .get_public_json(&format!("https://api.deezer.com/track/isrc:{isrc}"))
                    .ok()?;
                matching_edition(&public, &candidate)
            });
        // Only one replacement; it must pass the same account checks as the original.
        if let Some(id) = alternative {
            match self.full_stream(&id.to_string(), "", prefer_flac, &mut None) {
                Ok(stream) => {
                    tracing::info!("alternate_edition_resolved");
                    return Ok(stream);
                }
                Err(e) => error = e,
            }
        }

        if let Some(url) = public["preview"]
            .as_str()
            .filter(|url| !url.is_empty())
            .or(track.preview_url.as_deref().filter(|url| !url.is_empty()))
        {
            return Ok(StreamInfo {
                sources: vec![(url.to_owned(), "PREVIEW 30s".into())],
                fallback_id: None,
                encrypted_track_id: None,
            });
        }
        Err(error)
    }

    fn full_stream(
        &self,
        id: &str,
        cached_token: &str,
        prefer_flac: bool,
        alternative: &mut Option<u64>,
    ) -> Result<StreamInfo> {
        let mut fresh_media = || {
            let song = self.gw_call("song.getData", json!({ "sng_id": id }))?;
            *alternative = fallback_id(&song).or(*alternative);
            let token = song["TRACK_TOKEN"]
                .as_str()
                .filter(|s| !s.is_empty())
                .context("Deezer did not provide a playback token for this edition.")?;
            self.request_media(token, prefer_flac)
        };
        let media = if cached_token.is_empty() {
            fresh_media()
        } else {
            self.request_media(cached_token, prefer_flac)
        };
        let expired = match &media {
            Ok(root) => is_license_token_expired(root),
            Err(error) => matches!(
                error.downcast_ref::<ureq::Error>(),
                Some(ureq::Error::Status(401, _))
            ),
        };
        if expired {
            self.refresh_session(None)
                .context("Failed to refresh the Deezer playback session.")?;
        } else if media.as_ref().is_err_and(|e| {
            matches!(
                e.downcast_ref::<ureq::Error>(),
                Some(ureq::Error::Transport(_) | ureq::Error::Status(408 | 500 | 502..=504, _))
            )
        }) {
            std::thread::sleep(Duration::from_millis(250));
        } else {
            let stream = extract_media_stream(&media?, id);
            if stream.is_ok() || cached_token.is_empty() {
                return stream;
            }
        }
        extract_media_stream(&fresh_media()?, id)
    }

    fn request_media(&self, token: &str, prefer_flac: bool) -> Result<Value> {
        let formats = if prefer_flac {
            json!([
                { "cipher": "BF_CBC_STRIPE", "format": "FLAC" },
                { "cipher": "BF_CBC_STRIPE", "format": "MP3_320" },
                { "cipher": "BF_CBC_STRIPE", "format": "MP3_128" }
            ])
        } else {
            json!([
                { "cipher": "BF_CBC_STRIPE", "format": "MP3_320" },
                { "cipher": "BF_CBC_STRIPE", "format": "MP3_128" }
            ])
        };

        let body = json!({
            "license_token": self.current_license_token()?,
            "media": [{
                "type": "FULL",
                "formats": formats
            }],
            "track_tokens": [token]
        });
        let mut req = self
            .agent
            .post("https://media.deezer.com/v1/get_url")
            .set("User-Agent", USER_AGENT)
            .set("Content-Type", "application/json");
        let cookie_hdr = self.cookie_header();
        if !cookie_hdr.is_empty() {
            req = req.set("Cookie", &cookie_hdr);
        }
        let resp = req.send_json(body).map_err(|error| {
            let message = match &error {
                ureq::Error::Status(status, _) => {
                    format!("Deezer media request failed (HTTP {status}).")
                }
                ureq::Error::Transport(_) => {
                    "Network error contacting Deezer media servers.".to_string()
                }
            };
            anyhow!(error).context(message)
        })?;
        resp.into_json()
            .context("Deezer returned an invalid media response.")
    }

    pub fn ensure_cover_cached(&self, cover_id: &str) -> Option<PathBuf> {
        ensure_cover_file(&self.agent, cover_id)
    }
}

fn paginate_profile_items<K, T>(
    tab: &str,
    current: impl Fn() -> bool,
    fetch: impl FnMut(usize, usize) -> Result<Value>,
    parse: impl Fn(&Value) -> Option<(K, T)>,
) -> Result<Vec<T>>
where
    K: Hash + Eq,
{
    let mut items = Vec::new();
    let mut seen = HashSet::new();
    paginate(Some(tab), current, fetch, |rows| {
        for row in rows {
            let (id, item) = parse(row).context("Invalid entry in Deezer library")?;
            ensure!(seen.insert(id), "Deezer returned a duplicate library entry");
            items.push(item);
        }
        Ok(())
    })?;
    Ok(items)
}

fn favorite_track_id_pages(
    fetch: impl FnMut(usize, usize) -> Result<Value>,
) -> Result<FxHashSet<String>> {
    let mut ids = FxHashSet::default();
    paginate(
        None,
        || true,
        fetch,
        |rows| {
            for row in rows {
                if let Some(id) =
                    val_to_string(&row["SNG_ID"]).filter(|s| !s.is_empty() && s != "0")
                {
                    ids.insert(id);
                }
            }
            Ok(())
        },
    )?;
    Ok(ids)
}

fn track_pages(
    current: impl Fn() -> bool,
    fetch: impl FnMut(usize, usize) -> Result<Value>,
    parse: impl Fn(&Value) -> Option<Track>,
) -> Result<Vec<Track>> {
    let mut tracks = Vec::new();
    paginate(None, current, fetch, |rows| {
        for row in rows {
            tracks.push(parse(row).context("Invalid track in Deezer response")?);
        }
        Ok(())
    })?;
    Ok(tracks)
}

fn paginate(
    tab: Option<&str>,
    current: impl Fn() -> bool,
    mut fetch: impl FnMut(usize, usize) -> Result<Value>,
    mut append: impl FnMut(&[Value]) -> Result<()>,
) -> Result<()> {
    const MAX_ITEMS: usize = 20_000;
    const MAX_PAGES: usize = 100;
    let page_size = if tab.is_some() { 2000 } else { 500 };
    let mut start = 0;
    let mut total = None;
    let mut promised_next = false;
    for _ in 0..MAX_PAGES {
        ensure!(current(), "Loading cancelled");
        // Without a total, probe one extra position before accepting an exact-limit list.
        let limit = page_size.min(MAX_ITEMS + 1 - start);
        let root = fetch(start, limit)?;
        let page = tab.map_or(&root, |tab| &root["TAB"][tab]);
        let rows = data_rows(page)?;
        if let Some(value) = page.get("total") {
            let n = val_to_u64(value).context("Invalid Deezer list size")?;
            ensure!(total.is_none_or(|t| t == n), "List changed while loading");
            total = Some(n);
        }
        start += rows.len();
        ensure!(
            start <= MAX_ITEMS && total.is_none_or(|n| n <= MAX_ITEMS as u64),
            "List size exceeds limit of {MAX_ITEMS} items"
        );
        ensure!(
            total.is_none_or(|n| start as u64 <= n),
            "Invalid Deezer list size"
        );
        let next = match &page["next"] {
            Value::Null => false,
            Value::String(url) => !url.is_empty(),
            _ => bail!("Invalid Deezer next-page URL"),
        };
        let complete = !next && total.map_or(rows.len() < limit, |n| start as u64 == n);
        if rows.is_empty() {
            ensure!(
                complete && !promised_next,
                "Deezer returned an incomplete list"
            );
        } else {
            append(rows)?;
        }
        if complete {
            return Ok(());
        }
        promised_next = next;
    }
    bail!("Exceeded limit of {MAX_PAGES} Deezer pages")
}
