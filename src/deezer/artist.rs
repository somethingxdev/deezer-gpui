use super::parsers::{is_explicit_value, parse_iso_date, playlist_picture_kind, strip_basic_html};
use super::{
    AlbumKind, ArtistAlbum, ArtistPage, ArtistPlaylist, ArtistSummary, DeezerClient, RelatedArtist,
    Track, USER_AGENT, data_rows, extract_public_cover_key, make_cover_key, parse_album_kind,
    val_to_string, val_to_u64,
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::{Arc, OnceLock};

pub(super) const MAX_ALBUMS: usize = 500;
pub(super) const MAX_TOP: usize = 100;
pub(super) const MAX_RELATED: usize = 24;
pub(super) const MAX_PLAYLISTS: usize = 100;

pub(super) fn rows(section: &Value) -> &[Value] {
    match section.get("data").unwrap_or(section) {
        Value::Array(items) => items,
        item @ (Value::Object(_) | Value::String(_)) => std::slice::from_ref(item),
        _ => &[],
    }
}

pub(super) fn needs_more(section: &Value, loaded: usize, limit: usize) -> bool {
    loaded < limit
        && (section["next"].as_str().is_some_and(|s| !s.is_empty())
            || val_to_u64(&section["total"]).is_none_or(|total| total > loaded as u64))
}

fn text<'a>(item: &'a Value, fields: &[&str]) -> &'a str {
    fields
        .iter()
        .filter_map(|&key| item[key].as_str())
        .map(str::trim)
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}

fn number(item: &Value, fields: &[&str]) -> u64 {
    fields
        .iter()
        .find_map(|&key| val_to_u64(&item[key]).filter(|&n| n != 0))
        .unwrap_or_default()
}

fn picture(item: &Value, kind: &str, field: &str) -> String {
    let key = make_cover_key(kind, text(item, &[field]));
    if !key.is_empty() {
        return key;
    }
    let fields = if field == "ALB_PICTURE" {
        [
            "cover_xl",
            "cover_big",
            "cover_medium",
            "cover_small",
            "cover",
        ]
    } else {
        [
            "picture_xl",
            "picture_big",
            "picture_medium",
            "picture_small",
            "picture",
        ]
    };
    extract_public_cover_key(item, kind, &fields)
}

fn radio(item: &Value) -> bool {
    item["radio"].as_bool().unwrap_or(false)
        || item["SMARTRADIO"].as_bool().unwrap_or(false)
        || number(item, &["SMARTRADIO", "radio"]) == 1
}

fn web_link(url: &str) -> String {
    let host = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url)
        .split('/')
        .next()
        .unwrap_or_default();
    if !host.contains('.')
        || host
            .split('.')
            .any(|part| part.is_empty() || !part.chars().all(|c| c.is_alphanumeric() || c == '-'))
        || url.contains(|c: char| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return String::new();
    }
    if url.starts_with("https://") || url.starts_with("http://") {
        url.to_owned()
    } else {
        format!("https://{url}")
    }
}

impl ArtistPage {
    pub(super) fn merge_profile(&mut self, root: &Value) {
        let data = root.get("DATA").unwrap_or(root);
        let name = text(data, &["ART_NAME", "name"]);
        if !name.is_empty() && (self.id == 0 || self.name.is_empty()) {
            self.name = name.to_owned();
        }
        if self.id == 0 {
            self.id = number(data, &["ART_ID", "id"]);
        }
        if self.cover_key.is_empty() {
            self.cover_key = picture(data, "artist", "ART_PICTURE");
        }
        if self.banner_key.is_empty() {
            self.banner_key = make_cover_key("banner", text(&data["DATA"], &["ART_BANNER"]));
        }
        if self.photo_credit.is_empty() {
            self.photo_credit = text(
                &data["DATA"],
                &["COPYRIGHT_PICTURE_HERO", "COPYRIGHT_PICTURE"],
            )
            .into();
        }
        if self.nb_fan == 0 {
            self.nb_fan = number(data, &["NB_FAN", "nb_fan", "fans"]);
        }
        if self.nb_album == 0 {
            self.nb_album = number(data, &["NB_ALBUM", "nb_album"]);
        }
        self.radio |= radio(data);
        for (field, key) in [
            (&mut self.website, "URL"),
            (&mut self.twitter, "TWITTER"),
            (&mut self.facebook, "FACEBOOK"),
        ] {
            if field.is_empty() {
                *field = web_link(text(data, &[key]));
            }
        }
        if self.status.is_empty() {
            self.status = strip_basic_html(text(&data["STATUS"], &["status"]));
        }
        for bio in [
            &root["BIO"]["BIO"],
            &root["BIO"],
            &root["BIOGRAPHY"],
            &data["BIO"],
            &data["BIOGRAPHY"],
            &data["ART_BIO"],
            &data["DATA"]["BIO"],
            &data["bio"],
            &data["biography"],
        ] {
            if self.bio.is_empty() {
                let raw = bio.as_str().unwrap_or_else(|| {
                    text(bio, &["BIO", "BIOGRAPHY", "TEXT", "text", "en", "ru"])
                });
                self.bio = strip_basic_html(raw);
            }
            if self.bio_summary.is_empty() {
                self.bio_summary = strip_basic_html(text(bio, &["RESUME", "SUMMARY", "summary"]));
            }
            if self.bio_source.is_empty() {
                self.bio_source = text(bio, &["SOURCE", "source"]).to_owned();
            }
        }
        if self.bio.is_empty() {
            self.bio.clone_from(&self.bio_summary);
        }
        for section in [
            &root["GENRES"],
            &data["GENRES"],
            &data["genres"],
            &data["GENRE"],
        ] {
            for genre in rows(section) {
                let name = genre
                    .as_str()
                    .unwrap_or_else(|| text(genre, &["GENRE_NAME", "NAME", "name"]));
                self.add_genre(name);
            }
        }
    }

    fn add_genre(&mut self, name: &str) {
        let name = name.trim();
        if !name.is_empty()
            && !name.bytes().all(|b| b.is_ascii_digit())
            && !self.genres.iter().any(|g| g.eq_ignore_ascii_case(name))
        {
            self.genres.push(name.to_owned());
        }
    }

    fn add_album_genres(&mut self, names: &HashMap<u64, String>) {
        let mut counts = HashMap::new();
        for album in &self.albums {
            if !album.is_featured && album.genre_id != 0 {
                *counts.entry(album.genre_id).or_insert(0) += 1;
            }
        }
        let mut genres: Vec<_> = counts.into_iter().collect();
        genres.sort_unstable_by_key(|&(id, count)| (std::cmp::Reverse(count), id));
        for (id, _) in genres {
            if let Some(name) = names.get(&id) {
                self.add_genre(name);
            }
        }
    }

    pub(super) fn add_top_tracks(&mut self, tracks: Vec<Track>) {
        let top = Arc::make_mut(&mut self.top_tracks);
        let mut seen: HashSet<_> = top.iter().map(|t| t.id.clone()).collect();
        top.extend(
            tracks
                .into_iter()
                .filter(|t| seen.insert(t.id.clone()))
                .take(MAX_TOP.saturating_sub(top.len())),
        );
    }

    pub(super) fn needs_albums(&self, section: &Value) -> bool {
        let loaded = self.albums.iter().filter(|a| !a.is_featured).count();
        let incomplete = if self.nb_album == 0 {
            needs_more(section, self.albums.len(), MAX_ALBUMS)
        } else {
            self.nb_album > loaded as u64
        };
        loaded < MAX_ALBUMS
            && (incomplete
                || (loaded > 0
                    && self.genres.is_empty()
                    && self.albums.iter().all(|album| album.genre_id == 0)))
    }

    pub(super) fn merge_public_albums(&mut self, root: &Value) {
        let Ok(rows) = data_rows(root) else { return };
        // Unlike pageArtist.ALBUMS.total, the REST total excludes guest appearances.
        if let Some(total) = val_to_u64(&root["total"]).filter(|&n| n >= rows.len() as u64) {
            self.nb_album = total;
        }
        for row in rows.iter().take(MAX_ALBUMS) {
            if let Some(album) = ArtistAlbum::parse(row, &self.name, AlbumKind::Album) {
                self.add_album(album);
            }
        }
        self.update_latest();
    }

    pub(super) fn add_album(&mut self, album: ArtistAlbum) {
        if let Some(old) = self.albums.iter_mut().find(|a| a.id == album.id) {
            if old.title == "Album" {
                old.title = album.title;
            }
            if old.cover_key.is_empty() {
                old.cover_key = album.cover_key;
            }
            if old.release_date.is_empty() {
                old.release_date = album.release_date;
            }
            if old.record_type == AlbumKind::Album {
                old.record_type = album.record_type;
            }
            if old.rank == 0 {
                old.rank = album.rank;
            }
            if old.genre_id == 0 {
                old.genre_id = album.genre_id;
            }
            old.explicit |= album.explicit;
            old.nb_tracks = old.nb_tracks.max(album.nb_tracks);
            old.nb_fan = old.nb_fan.max(album.nb_fan);
            old.is_featured &= album.is_featured;
        } else if self.albums.len() < MAX_ALBUMS {
            self.albums.push(album);
        }
    }

    pub(super) fn update_latest(&mut self) {
        // HIGHLIGHT can also be the most popular album, even years after release.
        self.latest_release = self
            .albums
            .iter()
            .filter(|a| !a.is_featured && !a.release_date.is_empty())
            .max_by_key(|a| (&a.release_date, a.rank))
            .cloned();
    }

    pub(super) fn add_related(&mut self, artist: RelatedArtist) {
        if artist.id == self.id {
            return;
        }
        if let Some(old) = self.related_artists.iter_mut().find(|a| a.id == artist.id) {
            if old.cover_key.is_empty() {
                old.cover_key = artist.cover_key;
            }
            old.nb_fan = old.nb_fan.max(artist.nb_fan);
            old.nb_album = old.nb_album.max(artist.nb_album);
            old.radio |= artist.radio;
        } else if self.related_artists.len() < MAX_RELATED {
            self.related_artists.push(artist);
        }
    }

    pub(super) fn add_playlist(&mut self, playlist: ArtistPlaylist) {
        if let Some(old) = self.playlists.iter_mut().find(|p| p.id == playlist.id) {
            if old.title == "Playlist" {
                old.title = playlist.title;
            }
            if old.cover_key.is_empty() {
                old.cover_key = playlist.cover_key;
            }
            if old.creator.is_empty() {
                old.creator = playlist.creator;
            }
            old.nb_fan = old.nb_fan.max(playlist.nb_fan);
            old.nb_tracks = old.nb_tracks.max(playlist.nb_tracks);
            old.selected |= playlist.selected;
        } else if self
            .playlists
            .iter()
            .filter(|p| p.selected == playlist.selected)
            .count()
            < MAX_PLAYLISTS
        {
            self.playlists.push(playlist);
        }
    }
}

impl ArtistAlbum {
    pub(super) fn parse(row: &Value, artist: &str, kind: AlbumKind) -> Option<Self> {
        let id = number(row, &["ALB_ID", "id"]);
        if id == 0 {
            return None;
        }
        let release_date = [
            "DIGITAL_RELEASE_DATE",
            "PHYSICAL_RELEASE_DATE",
            "ORIGINAL_RELEASE_DATE",
            "RELEASE_DATE",
            "release_date",
        ]
        .iter()
        .filter_map(|&key| row[key].as_str())
        .map(parse_iso_date)
        .find(|date| !date.is_empty())
        .unwrap_or_default();
        let record_type = if row["SUBTYPES"]["isCompilation"] == true {
            AlbumKind::Compilation
        } else {
            ["RECORD_TYPE", "record_type", "TYPE"]
                .iter()
                .filter_map(|&key| val_to_string(&row[key]))
                .find(|s| !s.is_empty())
                .map_or(kind, |raw| parse_album_kind(&raw))
        };
        let title = text(row, &["ALB_TITLE", "title"]);
        let name = text(row, &["ART_NAME"]);
        let nb_tracks = number(row, &["NUMBER_TRACK", "NB_SONG", "nb_tracks"]);
        let nb_fan = number(row, &["NB_FAN", "fans"]);
        Some(Self {
            id,
            title: if title.is_empty() { "Album" } else { title }.into(),
            artist: if name.is_empty() { artist } else { name }.into(),
            cover_key: picture(row, "cover", "ALB_PICTURE"),
            release_date: release_date.to_owned(),
            record_type,
            explicit: is_explicit_value(&row["EXPLICIT_LYRICS"])
                || is_explicit_value(&row["EXPLICIT_ALBUM_CONTENT"]["EXPLICIT_LYRICS_STATUS"])
                || is_explicit_value(&row["explicit_lyrics"]),
            rank: number(row, &["RANK_ART", "RANK", "NB_FAN", "fans"]),
            nb_tracks: if nb_tracks == 0 {
                number(&row["SONGS"], &["total", "count"])
            } else {
                nb_tracks
            },
            nb_fan,
            genre_id: number(row, &["GENRE_ID", "genre_id"]),
            is_featured: val_to_u64(&row["ROLE_ID"]) == Some(5),
        })
    }
}

impl RelatedArtist {
    pub(super) fn parse(row: &Value) -> Option<Self> {
        let id = number(row, &["ART_ID", "id"]);
        let name = text(row, &["ART_NAME", "name"]);
        if id == 0 || name.is_empty() {
            return None;
        }
        Some(Self {
            id,
            name: name.into(),
            cover_key: picture(row, "artist", "ART_PICTURE"),
            nb_fan: number(row, &["NB_FAN", "nb_fan"]),
            nb_album: number(row, &["NB_ALBUM", "nb_album"]),
            radio: radio(row),
        })
    }
}

impl ArtistPlaylist {
    pub(super) fn parse(row: &Value, selected: bool) -> Option<Self> {
        let id = number(row, &["PLAYLIST_ID", "id"]);
        if id == 0 {
            return None;
        }
        let kind = playlist_picture_kind(text(row, &["PICTURE_TYPE", "picture_type"]));
        let title = text(row, &["TITLE", "title"]);
        let creator = text(row, &["PARENT_USERNAME"]);
        Some(Self {
            id: id.to_string(),
            title: if title.is_empty() { "Playlist" } else { title }.into(),
            cover_key: picture(row, kind, "PLAYLIST_PICTURE"),
            nb_tracks: val_to_u64(&row["NB_SONG"]).or_else(|| val_to_u64(&row["nb_tracks"])),
            nb_fan: number(row, &["NB_FAN", "fans", "nb_fan"]),
            creator: if creator.is_empty() {
                text(&row["user"], &["name"])
            } else {
                creator
            }
            .into(),
            selected,
        })
    }
}

fn picker_artists(root: &Value) -> anyhow::Result<Vec<ArtistSummary>> {
    let rows = data_rows(root)?;
    let mut seen = HashSet::new();
    let artists: Vec<_> = rows
        .iter()
        .filter_map(|row| RelatedArtist::parse(row.get("artist").unwrap_or(row)))
        .filter(|artist| seen.insert(artist.id))
        .map(|artist| ArtistSummary {
            id: artist.id,
            name: artist.name,
            cover_key: artist.cover_key,
            fans: artist.nb_fan,
        })
        .collect();
    anyhow::ensure!(
        rows.is_empty() || !artists.is_empty(),
        "Invalid artist list"
    );
    Ok(artists)
}

impl DeezerClient {
    pub fn artist_suggestions(
        &self,
        genre: u64,
        query: &str,
    ) -> anyhow::Result<Vec<ArtistSummary>> {
        let root = if !query.is_empty() {
            self.agent
                .get("https://api.deezer.com/search/artist")
                .set("User-Agent", USER_AGENT)
                .query("q", query)
                .query("limit", "100")
                .call()?
                .into_json()?
        } else if genre == 0 {
            self.get_public_json("https://api.deezer.com/chart/0/artists?limit=100")?
        } else {
            // Deezer's artist charts ignore the genre, but its track charts respect it.
            self.get_public_json(&format!(
                "https://api.deezer.com/chart/{genre}/tracks?limit=100"
            ))?
        };
        picker_artists(&root)
    }

    // The REST artist resource omits biographies. The public page embeds pageArtist JSON.
    pub(super) fn public_artist_state(&self, id: u64) -> Option<Value> {
        let mut html = String::new();
        self.agent
            .get(&format!("https://www.deezer.com/en/artist/{id}"))
            .set("User-Agent", USER_AGENT)
            .call()
            .ok()?
            .into_reader()
            .take(4 * 1024 * 1024)
            .read_to_string(&mut html)
            .ok()?;
        artist_state(&html, id)
    }

    pub(super) fn artist_genres(&self, page: &mut ArtistPage) {
        static GENRES: OnceLock<HashMap<u64, String>> = OnceLock::new();
        if !page.albums.iter().any(|album| album.genre_id != 0) {
            return;
        }
        if GENRES.get().is_none()
            && let Ok(response) = self
                .agent
                .get("https://api.deezer.com/genre")
                .set("User-Agent", USER_AGENT)
                .set("Accept-Language", "en-US,en;q=0.9")
                .call()
            && let Ok(root) = response.into_json::<Value>()
            && let Ok(rows) = data_rows(&root)
        {
            let names: HashMap<_, _> = rows
                .iter()
                .filter_map(|v| Some((val_to_u64(&v["id"])?, v["name"].as_str()?.to_owned())))
                .collect();
            if !names.is_empty() {
                let _ = GENRES.set(names);
            }
        }
        if let Some(names) = GENRES.get() {
            page.add_album_genres(names);
        }
    }
}

fn artist_state(html: &str, id: u64) -> Option<Value> {
    let (_, json) = html.split_once("window.__DZR_APP_STATE__ = ")?;
    let root = serde_json::Deserializer::from_str(json)
        .into_iter::<Value>()
        .next()?
        .ok()?;
    (val_to_u64(&root["DATA"]["ART_ID"]) == Some(id)).then_some(root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deezer::parsers::{parse_gw_artist_page, parse_public_track};
    use serde_json::json;

    #[test]
    fn picker_keeps_chart_order_and_accepts_direct_search_rows() {
        let root = json!({"data":[
            {"id":22, "artist":{"id":7, "name":"A", "picture_medium":"https://cdn-images.dzcdn.net/images/artist/abcd/250.jpg"}},
            {"artist":{"id":"7", "name":"Duplicate"}},
            {"artist":{"id":0, "name":"Invalid"}},
            {"id":3, "name":"B", "nb_fan":55}
        ]});
        let items = picker_artists(&root).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, 7);
        assert_eq!(items[0].cover_key, "artist:abcd");
        assert_eq!(items[1].fans, 55);
        assert!(picker_artists(&json!({"data":[]})).unwrap().is_empty());
        assert!(picker_artists(&json!({"data":[{}]})).is_err());
        assert!(picker_artists(&json!({"error":{"code":4}})).is_err());
    }

    #[test]
    fn public_page_has_both_biographies_and_a_localized_profile() {
        let html = r#"<script>window.__DZR_APP_STATE__ = {
            "DATA":{"ART_ID":"13","ART_NAME":"Имя","NB_FAN":"45","SMARTRADIO":true,
                "URL":"www.example.org","FACEBOOK":"http://","TWITTER":"javascript:bad()",
                "DATA":{"ART_BANNER":"abc123","COPYRIGHT_PICTURE_HERO":"© Photo"},
                "STATUS":{"status":" Новость "}},
            "BIO":{"BIO":"<P>Один<BR />Два &amp; &#x41;</P><p>&lt;3 &#8212; &#39;</p>",
                "RESUME":"<p>Кратко</p>","SOURCE":"Music Story"}
        };</script>"#;
        assert!(artist_state(html, 99).is_none());
        let mut page = parse_gw_artist_page("", &artist_state(html, 13).unwrap());
        page.merge_profile(&json!({
            "id":13, "name":"Name", "nb_album":"67", "picture_big":"https://cdn-images.dzcdn.net/images/artist/abc/500.jpg"
        }));
        assert_eq!(page.name, "Имя");
        assert_eq!((page.id, page.nb_album, page.nb_fan), (13, 67, 45));
        assert_eq!(page.cover_key, "artist:abc");
        assert_eq!(page.banner_key, "banner:abc123");
        assert_eq!(page.photo_credit, "© Photo");
        assert_eq!(page.website, "https://www.example.org");
        assert!(page.radio && page.facebook.is_empty() && page.twitter.is_empty());
        assert_eq!(page.status, "Новость");
        assert_eq!(page.bio, "Один\nДва & A\n\n<3 — '");
        assert_eq!(page.bio_summary, "Кратко");
        assert_eq!(page.bio_source, "Music Story");
    }

    #[test]
    fn bio_accepts_plain_text_localized_text_and_empty_markup() {
        for root in [
            json!({"BIO":"Text"}),
            json!({"BIO":{"BIO":{"ru":"Текст","en":"Text"}}}),
            json!({"BIO":{"BIO":"<p>&nbsp;</p>","RESUME":"Text"}}),
            json!({"BIO":false,"DATA":{"BIOGRAPHY":"<b>Text</b>"}}),
            json!({"DATA":{"BIO":{"TEXT":"Text"}}}),
        ] {
            assert_eq!(parse_gw_artist_page("", &root).bio, "Text", "{root}");
        }
        assert!(
            parse_gw_artist_page("", &json!({"BIO":false}))
                .bio
                .is_empty()
        );
        assert_eq!(
            strip_basic_html("A < B &amp;lt; C &unknown;"),
            "A < B &lt; C &unknown;"
        );
    }

    #[test]
    fn discography_merges_highlight_subtypes_and_public_genres_before_picking_latest() {
        let root = json!({
            "DATA":{"ART_ID":13,"ART_NAME":"A"},
            "ALBUMS":{"total":"323","data":[
                {"ALB_ID":10,"ALB_TITLE":"Сборник","TYPE":"1","SUBTYPES":{"isCompilation":true},
                 "EXPLICIT_ALBUM_CONTENT":{"EXPLICIT_LYRICS_STATUS":4},"RANK":"200","SONGS":{"total":"8"},
                 "DIGITAL_RELEASE_DATE":"0000-00-00","PHYSICAL_RELEASE_DATE":"2024-01-01"},
                {"ALB_ID":"11","ART_NAME":"B","ROLE_ID":"5","DIGITAL_RELEASE_DATE":"2026-03-01"}
            ]},
            "HIGHLIGHT":{"TYPE":"album","ITEM":{"ALB_ID":"12","TYPE":"0","NUMBER_TRACK":"1",
                "ART_NAME":"C","ALB_TITLE":"Совместный сингл","DIGITAL_RELEASE_DATE":"2025-02-01"}}
        });
        let mut page = parse_gw_artist_page("", &root);
        assert!(page.needs_albums(&root["ALBUMS"]));
        assert_eq!(page.latest_release.as_ref().unwrap().id, 12);
        assert_eq!(page.nb_album, 0);
        page.merge_public_albums(&json!({"total":4,"data":[
            {"id":10,"record_type":"album","md5_image":"abc","genre_id":132,"fans":42},
            {"id":12,"record_type":"single","genre_id":116},
            {"id":13,"title":"Новинка","record_type":"ep","genre_id":116,"release_date":"2026-01-01"},
            {"id":14,"genre_id":-1,"release_date":"9999-99-99"}
        ]}));
        assert_eq!(page.nb_album, 4);
        assert_eq!(page.albums.len(), 5);
        assert!(!page.needs_albums(&root["ALBUMS"]));
        let first = &page.albums[0];
        assert_eq!(first.record_type, AlbumKind::Compilation);
        assert!(first.explicit);
        assert_eq!((first.rank, first.nb_tracks, first.nb_fan), (200, 8, 42));
        assert_eq!(first.release_date, "2024-01-01");
        assert_eq!(first.cover_key, "abc");
        assert_eq!(page.albums[2].nb_tracks, 1);
        assert_eq!(page.albums[2].artist, "C");
        let latest = page.latest_release.as_ref().unwrap();
        assert_eq!((latest.id, latest.record_type), (13, AlbumKind::Ep));
        page.add_album_genres(&HashMap::from([(132, "Поп".into()), (116, "Рэп".into())]));
        assert_eq!(page.genres, ["Рэп", "Поп"]);
    }

    #[test]
    fn supplements_short_lists_without_replacing_richer_rows_or_selected_playlists() {
        let root = json!({
            "DATA":{"ART_ID":1,"GENRES":{"data":[{"name":"Rock"},"rock","Pop"]}},
            "TOP":{"data":[{"SNG_ID":"7","SNG_TITLE":"GW"},{},{"SNG_ID":7}],"total":2},
            "RELATED_ARTISTS":{"data":[{"ART_ID":1,"ART_NAME":"Self"},{"ART_ID":2,"ART_NAME":"B"}]},
            "SELECTED_PLAYLIST":{"data":[{"PLAYLIST_ID":"3","TITLE":"Выбор","NB_SONG":"30"}]},
            "RELATED_PLAYLIST":{"data":[{"PLAYLIST_ID":3,"NB_FAN":"4"},{"PLAYLIST_ID":"0"}]}
        });
        let mut page = parse_gw_artist_page("", &root);
        assert_eq!(page.genres, ["Rock", "Pop"]);
        assert!(needs_more(&root["TOP"], page.top_tracks.len(), MAX_TOP));
        page.add_top_tracks(
            [7, 8, 8]
                .into_iter()
                .map(|id| parse_public_track(&json!({"id":id,"title":"Public"}), None).unwrap())
                .collect(),
        );
        assert_eq!(page.top_tracks.len(), 2);
        assert_eq!(page.top_tracks[0].title, "GW");
        assert_eq!(page.top_tracks[1].id, "8");
        assert!(!needs_more(&root["TOP"], page.top_tracks.len(), MAX_TOP));
        page.add_related(
            RelatedArtist::parse(&json!({
                "id":2,"name":"B","nb_fan":"70","nb_album":9,"radio":true
            }))
            .unwrap(),
        );
        assert_eq!(page.related_artists.len(), 1);
        let related = &page.related_artists[0];
        assert_eq!(
            (related.nb_fan, related.nb_album, related.radio),
            (70, 9, true)
        );
        page.add_playlist(
            ArtistPlaylist::parse(
                &json!({
                    "id":3,"md5_image":"abc","picture_type":"cover","user":{"name":"Editor"}
                }),
                false,
            )
            .unwrap(),
        );
        assert_eq!(page.playlists.len(), 1);
        let list = &page.playlists[0];
        assert!(list.selected);
        assert_eq!((list.nb_tracks, list.nb_fan), (Some(30), 4));
        assert_eq!(list.creator, "Editor");
        assert_eq!(list.cover_key, "abc");
        assert_eq!(
            ArtistPlaylist::parse(&json!({"id":4}), false)
                .unwrap()
                .nb_tracks,
            None
        );
    }

    #[test]
    fn requests_stop_at_limits_and_before_cancelled_loads() {
        assert!(!needs_more(&json!({"total":0}), 0, MAX_RELATED));
        assert!(needs_more(&json!({"total":20}), 6, MAX_RELATED));
        assert!(!needs_more(&json!({"total":500}), MAX_TOP, MAX_TOP));
        let mut page = ArtistPage::default();
        let rows: Vec<_> = (1..=MAX_ALBUMS + 2).map(|id| json!({"id":id})).collect();
        page.merge_public_albums(&json!({"data":rows,"total":1500}));
        assert_eq!(page.albums.len(), MAX_ALBUMS);
        assert_eq!(page.nb_album, 1500);
        assert!(!page.needs_albums(&Value::Null));
        let client = DeezerClient::new().unwrap();
        assert_eq!(
            client
                .get_artist_page(13, "", || false, |_| panic!("cancelled"))
                .unwrap_err()
                .to_string(),
            "Loading cancelled"
        );
    }
}
