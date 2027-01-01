use super::covers::extract_public_cover_key;
use super::parsers::{
    is_explicit_value, parse_album_kind, parse_iso_date, playlist_picture_kind, strip_basic_html,
    val_to_string, val_to_u64,
};
use super::{AlbumKind, DeezerClient};
use anyhow::{Context, Result, ensure};
use serde_json::Value;

#[derive(Clone, Debug, Default)]
pub struct CollectionInfo {
    pub title: String,
    pub cover_key: String,
    pub creator: String,
    pub artist_id: Option<u64>,
    pub description: String,
    pub genres: Vec<String>,
    pub label: String,
    pub release_date: String,
    pub fans: u64,
    pub record_type: Option<AlbumKind>,
    pub explicit: bool,
    /// Other album contributors in Deezer's order, excluding `creator`.
    pub contributors: Vec<String>,
    pub creation_date: String,
    pub mod_date: String,
}

impl DeezerClient {
    pub fn album_info(&self, id: u64) -> Result<CollectionInfo> {
        self.collection_info("album", id)
    }

    pub fn playlist_info(&self, id: &str) -> Result<CollectionInfo> {
        let id = id
            .parse::<u64>()
            .ok()
            .filter(|_| id.bytes().all(|b| b.is_ascii_digit()))
            .context("Invalid playlist ID")?;
        self.collection_info("playlist", id)
    }

    fn collection_info(&self, kind: &str, id: u64) -> Result<CollectionInfo> {
        ensure!(id != 0, "Invalid collection ID");
        // Deezer returns the entire embedded track list for limit=0.
        let root = self
            .get_public_json(&format!("https://api.deezer.com/{kind}/{id}?limit=1"))
            .context("Failed to load collection info")?;
        parse_collection(&root, kind, id)
    }
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default().trim()
}

fn names(rows: &Value, exclude: &str) -> Vec<String> {
    let mut names = Vec::new();
    for row in rows.as_array().into_iter().flatten() {
        let name = text(&row["name"]);
        if !name.is_empty() && name != exclude && !names.iter().any(|n| n == name) {
            names.push(name.to_owned());
        }
    }
    names
}

fn date(value: &Value) -> String {
    parse_iso_date(text(value))
}

fn parse_collection(root: &Value, kind: &str, id: u64) -> Result<CollectionInfo> {
    ensure!(root["error"].is_null(), "Deezer API error");
    ensure!(
        val_to_u64(&root["id"]) == Some(id) && root["type"] == kind,
        "Deezer returned an invalid collection"
    );
    let description = text(&root["description"]);
    let mut info = CollectionInfo {
        title: text(&root["title"]).to_owned(),
        description: if description.contains("</") || description.contains("<br") {
            strip_basic_html(description)
        } else {
            description.to_owned()
        },
        fans: val_to_u64(&root["fans"]).unwrap_or_default(),
        explicit: is_explicit_value(&root["explicit_lyrics"]),
        ..Default::default()
    };
    if kind == "album" {
        info.creator = text(&root["artist"]["name"]).to_owned();
        info.artist_id = val_to_u64(&root["artist"]["id"]).filter(|&id| id != 0);
        info.cover_key = extract_public_cover_key(
            root,
            "cover",
            &[
                "cover_xl",
                "cover_big",
                "cover_medium",
                "cover_small",
                "cover",
            ],
        );
        info.genres = names(&root["genres"]["data"], "");
        info.contributors = names(&root["contributors"], &info.creator);
        info.label = text(&root["label"]).to_owned();
        info.release_date = date(&root["release_date"]);
        info.record_type = val_to_string(&root["record_type"]).and_then(|raw| {
            let raw = raw.trim();
            let kind = parse_album_kind(raw);
            // The shared parser also returns Album for unknown values.
            (kind != AlbumKind::Album || raw == "1" || raw.eq_ignore_ascii_case("album"))
                .then_some(kind)
        });
    } else {
        info.creator = text(&root["creator"]["name"]).to_owned();
        let picture_type = playlist_picture_kind(text(&root["picture_type"]));
        info.cover_key = extract_public_cover_key(
            root,
            picture_type,
            &[
                "picture_xl",
                "picture_big",
                "picture_medium",
                "picture_small",
                "picture",
            ],
        );
        info.creation_date = date(&root["creation_date"]);
        info.mod_date = date(&root["mod_date"]);
    }
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn album_keeps_metadata_and_ordered_names() {
        let root = json!({
            "type":"album", "id":"42", "title":"Test", "md5_image":"abc",
            "artist":{"id":"7","name":"A"}, "record_type":"EP", "explicit_lyrics":true,
            "contributors":[{"name":"A"},{"name":"C"},{"name":"B"},{"name":"C"}],
            "genres":{"data":[{"name":"Pop"},{},{"name":" Rock "},{"name":"Pop"}]},
            "release_date":"2022-03-04", "label":"Label", "fans":"123"
        });
        let info = parse_collection(&root, "album", 42).unwrap();
        assert_eq!(info.title, "Test");
        assert_eq!(info.cover_key, "abc");
        assert_eq!(info.creator, "A");
        assert_eq!(info.artist_id, Some(7));
        assert_eq!(info.contributors, ["C", "B"]);
        assert_eq!(info.genres, ["Pop", "Rock"]);
        assert_eq!(info.label, "Label");
        assert_eq!(info.release_date, "2022-03-04");
        assert_eq!(info.record_type, Some(AlbumKind::Ep));
        assert_eq!(info.fans, 123);
        assert!(info.explicit);
    }

    #[test]
    fn playlist_dates_and_owner_are_separate_from_album_fields() {
        let root = json!({
            "type":"playlist", "id":12, "creator":{"id":7,"name":"Editor"},
            "description":"<p>First<br>Second &amp; third</p>", "fans":9,
            "picture_big":"https://cdn-images.dzcdn.net/images/playlist/abc/500.jpg",
            "creation_date":"2020-06-01 10:11:12", "mod_date":"2025-11-28T16:00:00"
        });
        let info = parse_collection(&root, "playlist", 12).unwrap();
        assert_eq!(info.cover_key, "playlist:abc");
        assert_eq!(info.creator, "Editor");
        assert_eq!(info.description, "First\nSecond & third");
        assert_eq!(info.fans, 9);
        assert_eq!(info.creation_date, "2020-06-01");
        assert_eq!(info.mod_date, "2025-11-28");
        assert!(info.release_date.is_empty());
        assert_eq!(info.artist_id, None);
        assert_eq!(info.record_type, None);
    }

    #[test]
    fn unknown_metadata_does_not_invent_an_album_or_date() {
        let root = json!({
            "type":"album", "id":42, "artist":{"id":0}, "record_type":"other",
            "release_date":"0000-00-00", "md5_image":"../bad"
        });
        let info = parse_collection(&root, "album", 42).unwrap();
        assert_eq!(info.record_type, None);
        assert_eq!(info.artist_id, None);
        assert!(info.release_date.is_empty());
        assert!(info.cover_key.is_empty());
        assert!(info.creator.is_empty());
    }

    #[test]
    fn rejects_invalid_ids_and_unrelated_responses() {
        let client = DeezerClient::new().unwrap();
        assert!(client.album_info(0).is_err());
        for id in [
            "",
            "0",
            "+1",
            "-1",
            " 1",
            "1/tracks",
            "1?x",
            "18446744073709551616",
        ] {
            assert!(client.playlist_info(id).is_err(), "{id}");
        }
        for root in [
            json!({"error":{"code":800},"id":1,"type":"playlist"}),
            json!({"id":2,"type":"playlist"}),
            json!({"id":1,"type":"album"}),
            json!({}),
        ] {
            assert!(parse_collection(&root, "playlist", 1).is_err(), "{root}");
        }
    }
}
