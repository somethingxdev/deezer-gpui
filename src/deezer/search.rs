use super::parsers::{data_rows, parse_gw_track, parse_public_track, search_card, val_to_u64};
use super::{DeezerClient, HomeCard, SearchKind, Track, USER_AGENT};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::Arc;

const CATEGORIES: [(SearchKind, &str); 4] = [
    (SearchKind::Tracks, "track"),
    (SearchKind::Artists, "artist"),
    (SearchKind::Albums, "album"),
    (SearchKind::Playlists, "playlist"),
];

#[derive(Clone, Default)]
pub struct SearchResults {
    pub query: String,
    pub top: Option<SearchKind>,
    pub tracks: Arc<Vec<Track>>,
    pub artists: Vec<HomeCard>,
    pub albums: Vec<HomeCard>,
    pub playlists: Vec<HomeCard>,
    pub more: Vec<SearchKind>,
    pub failed: Vec<SearchKind>,
}

impl SearchResults {
    pub fn cards(&self, kind: SearchKind) -> &[HomeCard] {
        match kind {
            SearchKind::Artists => &self.artists,
            SearchKind::Albums => &self.albums,
            SearchKind::Playlists => &self.playlists,
            _ => &[],
        }
    }

    fn append<'a>(
        &mut self,
        kind: SearchKind,
        rows: impl IntoIterator<Item = &'a Value>,
    ) -> Result<()> {
        if kind == SearchKind::Tracks {
            let tracks = Arc::make_mut(&mut self.tracks);
            for row in rows {
                tracks.push(
                    parse_gw_track(row)
                        .or_else(|| parse_public_track(row, None))
                        .context("Invalid track in search results")?,
                );
            }
        } else {
            let cards = match kind {
                SearchKind::Artists => &mut self.artists,
                SearchKind::Albums => &mut self.albums,
                SearchKind::Playlists => &mut self.playlists,
                _ => unreachable!(),
            };
            for row in rows {
                cards.push(search_card(row, kind).context("Invalid card in search results")?);
            }
        }
        Ok(())
    }

    fn load_category(
        &mut self,
        kind: SearchKind,
        mut fetch: impl FnMut(usize, usize) -> Result<Value>,
    ) -> Result<()> {
        // Search totals drift; Deezer advances by the requested limit even on short pages.
        // Cap pages below Deezer's 50 req / 5s public API quota and keep collected results.
        const LIMIT: usize = 100;
        const MAX_PAGES: usize = 15;
        let mut seen = HashSet::new();
        for i in 0..MAX_PAGES {
            let page = match fetch(i * LIMIT, LIMIT) {
                Ok(page) => page,
                Err(_) if i > 0 => return Ok(()),
                Err(err) => return Err(err),
            };
            let rows = match data_rows(&page) {
                Ok(rows) => rows,
                Err(_) if i > 0 => return Ok(()),
                Err(err) => return Err(err),
            };
            self.append(
                kind,
                rows.iter()
                    .filter(|row| val_to_u64(&row["id"]).is_none_or(|id| seen.insert(id))),
            )?;
            if rows.is_empty() || !page["next"].as_str().is_some_and(|url| !url.is_empty()) {
                return Ok(());
            }
        }
        Ok(())
    }

    fn set_first_page(&mut self, kind: SearchKind, page: &Value) -> Result<()> {
        let rows = data_rows(page)?;
        let mut section = Self::default();
        section.append(kind, rows)?;
        self.replace(kind, section);
        if !rows.is_empty()
            && (page["next"].as_str().is_some_and(|s| !s.is_empty())
                || val_to_u64(&page["total"]).is_some_and(|n| n > rows.len() as u64))
        {
            self.more.push(kind);
        }
        Ok(())
    }

    pub fn replace(&mut self, kind: SearchKind, full: Self) {
        if self.top == Some(kind) {
            self.top = None;
        }
        self.more.retain(|k| *k != kind);
        self.failed.retain(|k| *k != kind);
        match kind {
            SearchKind::Tracks => self.tracks = full.tracks,
            SearchKind::Artists => self.artists = full.artists,
            SearchKind::Albums => self.albums = full.albums,
            SearchKind::Playlists => self.playlists = full.playlists,
            SearchKind::All => *self = full,
        }
    }
}

impl DeezerClient {
    pub fn track_suggestions(&self, query: &str) -> Result<Vec<Track>> {
        let query = query.trim();
        ensure!(query.chars().count() >= 2, "Enter at least two characters");
        let page: Value = self
            .agent
            .get("https://api.deezer.com/search/track")
            .query("q", query)
            .query("limit", "5")
            .set("User-Agent", USER_AGENT)
            .timeout(std::time::Duration::from_secs(4))
            .call()?
            .into_json()?;
        let mut seen = HashSet::new();
        Ok(data_rows(&page)?
            .iter()
            .filter_map(|row| parse_public_track(row, None))
            .filter(|t| seen.insert(t.id.clone()))
            .take(5)
            .collect())
    }

    pub fn search(
        &self,
        q: &str,
        kind: SearchKind,
        current: impl Fn() -> bool + Sync,
    ) -> Result<SearchResults> {
        ensure!(!q.trim().is_empty(), "Enter a search query");
        let mut results = SearchResults {
            query: q.into(),
            ..Default::default()
        };
        let public = |endpoint: &str, index: usize, limit: usize| -> Result<Value> {
            ensure!(current(), "Loading cancelled");
            Ok(self
                .agent
                .get(&format!("https://api.deezer.com/search/{endpoint}"))
                .query("q", q)
                .query("index", &index.to_string())
                .query("limit", &limit.to_string())
                .set("User-Agent", USER_AGENT)
                .call()
                .context("Search failed")?
                .into_json()?)
        };
        // Only fetch the rest of a category on explicit request.
        if let Some((_, endpoint)) = CATEGORIES.iter().find(|(k, _)| *k == kind) {
            results.load_category(kind, |i, n| public(endpoint, i, n))?;
            return Ok(results);
        }
        let root = self.gw_call("deezer.pageSearch", json!({
            "query":q, "start":0, "nb":50, "suggest":false, "artist_suggest":false, "top_tracks":false
        })).unwrap_or_default();
        let missing: Vec<_> = CATEGORIES
            .into_iter()
            .filter(|(k, endpoint)| {
                results
                    .set_first_page(*k, &root[endpoint.to_uppercase()])
                    .is_err()
            })
            .collect();
        // The overview features the first item of a category. Verify its ID before promoting it.
        let top = &root["TOP_RESULT"][0];
        let candidate = match top["__TYPE__"].as_str() {
            Some("song") => Some((SearchKind::Tracks, "TRACK", "SNG_ID")),
            Some("artist") => Some((SearchKind::Artists, "ARTIST", "ART_ID")),
            Some("album") => Some((SearchKind::Albums, "ALBUM", "ALB_ID")),
            Some("playlist") => Some((SearchKind::Playlists, "PLAYLIST", "PLAYLIST_ID")),
            _ => None,
        };
        if let Some((kind, key, field)) = candidate
            && !missing.iter().any(|(k, _)| *k == kind)
            && let Some(id @ 1..) = val_to_u64(&top[field])
            && val_to_u64(&root[key]["data"][0][field]) == Some(id)
        {
            results.top = Some(kind);
        }
        drop(root);
        for pair in missing.chunks(2) {
            ensure!(current(), "Loading cancelled");
            let pages = std::thread::scope(|scope| {
                let extra = || public(pair[1].1, 0, 50);
                let worker = if pair.len() == 2 {
                    std::thread::Builder::new().spawn_scoped(scope, extra).ok()
                } else {
                    None
                };
                let first = public(pair[0].1, 0, 50);
                let second = worker
                    .and_then(|w| w.join().ok())
                    .or_else(|| (pair.len() == 2).then(extra));
                std::iter::once(first).chain(second)
            });
            for (&(kind, _), page) in pair.iter().zip(pages) {
                if page.and_then(|v| results.set_first_page(kind, &v)).is_err() {
                    results.failed.push(kind);
                }
            }
        }
        ensure!(results.failed.len() < CATEGORIES.len(), "Search failed");
        Ok(results)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_advances_past_short_pages_and_keeps_first_match_per_id() {
        let mut results = SearchResults::default();
        results
            .load_category(SearchKind::Playlists, |index, limit| {
                assert_eq!(limit, 100);
                Ok(match index {
                    0 => json!({"total":300,"next":"next","data":[{"id":1,"title":"Mix"}]}),
                    100 => {
                        json!({"total":102,"data":[{"id":1,"title":"Copy"},{"id":2,"title":""}]})
                    }
                    _ => panic!("unexpected index {index}"),
                })
            })
            .unwrap();
        assert_eq!(results.playlists.len(), 2);
        assert_eq!(results.playlists[0].title, "Mix");
        assert_eq!(results.playlists[1].title, "Untitled");
    }

    #[test]
    fn search_keeps_collected_pages_on_cap_or_late_quota_error() {
        let mut capped = SearchResults::default();
        capped
            .load_category(SearchKind::Playlists, |index, _| {
                Ok(json!({"next": "more", "data": [{"id": index + 1, "title": "Mix"}]}))
            })
            .unwrap();
        assert_eq!(capped.playlists.len(), 15);

        let mut partial = SearchResults::default();
        partial
            .load_category(SearchKind::Playlists, |index, _| {
                if index == 0 {
                    Ok(json!({"next": "more", "data": [{"id": 1, "title": "First"}]}))
                } else {
                    Ok(json!({"error": {"code": 4, "message": "Quota limit exceeded"}}))
                }
            })
            .unwrap();
        assert_eq!(partial.playlists.len(), 1);
        assert_eq!(partial.playlists[0].title, "First");
    }

    #[test]
    fn mixed_search_keeps_the_other_sections_on_error_or_expansion() {
        let mut results = SearchResults::default();
        results
            .set_first_page(SearchKind::Tracks, &json!({"data":[{"SNG_ID":"7"}]}))
            .unwrap();
        results
            .set_first_page(
                SearchKind::Artists,
                &json!({"total":4,"data":[
                    {"ART_ID":"1","ART_NAME":"A","ART_PICTURE":"ab","NB_FAN":121,"NB_ALBUM":"2"}
                ]}),
            )
            .unwrap();
        assert_eq!(results.artists[0].subtitle, "121 fans");
        assert_eq!(results.artists[0].detail, "2 releases");
        assert_eq!(results.artists[0].cover_key, "artist:ab");
        assert_eq!(results.more, [SearchKind::Artists]);
        assert!(
            results
                .set_first_page(
                    SearchKind::Artists,
                    &json!({"data":[{"id":2,"name":"B"},{}]})
                )
                .is_err()
        );
        assert_eq!(results.artists[0].title, "A");
        results
            .set_first_page(SearchKind::Artists, &json!({"data":[{"id":2,"name":"B"}]}))
            .unwrap();
        assert_eq!(results.artists[0].title, "B");
        assert!(results.more.is_empty());
        assert_eq!(results.tracks[0].id, "7");
        let pl = search_card(
            &json!({"PLAYLIST_ID":"3","TITLE":"M","NB_SONG":101,"PARENT_USERNAME":"N"}),
            SearchKind::Playlists,
        )
        .unwrap();
        assert_eq!(pl.subtitle, "N");
        assert_eq!(pl.detail, "101 tracks");
        let album = search_card(
            &json!({"id":4,"title":"AB","nb_tracks":4,"record_type":"ep"}),
            SearchKind::Albums,
        )
        .unwrap();
        assert_eq!(album.detail, "EP  ·  4 tracks");
    }
}
