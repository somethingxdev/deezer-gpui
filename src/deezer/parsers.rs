use super::covers::{extract_item_cover_key, extract_public_cover_key, make_cover_key};
use super::models::{
    AlbumKind, ArtistAlbum, ArtistPage, ArtistPlaylist, FlowMood, HomeCard, HomeFeed,
    HomeItemTarget, HomeShelf, HomeShelfLayout, PlaylistSummary, RelatedArtist, SearchKind,
    StreamInfo, Track, default_flow_moods,
};
use crate::format;
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::collections::HashSet;
use std::sync::Arc;

pub(super) fn extract_media_stream(root: &Value, id: &str) -> Result<StreamInfo> {
    let mut sources = Vec::new();
    'media: for media in root["data"][0]["media"].as_array().into_iter().flatten() {
        let format = media["format"].as_str().unwrap_or("MP3_128");
        for source in media["sources"].as_array().into_iter().flatten() {
            if let Some(url) = source["url"].as_str()
                && url.starts_with("https://")
                && !sources.iter().any(|(seen, _)| seen == url)
            {
                sources.push((url.to_owned(), format.to_owned()));
                if sources.len() == 3 {
                    break 'media;
                }
            }
        }
    }
    if sources.is_empty() {
        if is_license_token_expired(root) {
            bail!("Deezer playback session expired. Please sign in again.");
        }
        if let Some(code) = val_to_u64(&root["data"][0]["errors"][0]["code"])
            .or_else(|| val_to_u64(&root["errors"][0]["code"]))
        {
            bail!("Deezer could not provide this track (media error {code}).");
        }
        bail!("Deezer returned no playable sources for this track.");
    }
    Ok(StreamInfo {
        sources,
        fallback_id: None,
        encrypted_track_id: Some(id.to_owned()),
    })
}

pub(super) fn fallback_id(song: &Value) -> Option<u64> {
    val_to_u64(&song["FALLBACK"]["SNG_ID"])
        .or_else(|| val_to_u64(&song["alternative"]["id"]))
        .filter(|&id| id != 0)
}

pub(super) fn matching_edition(original: &Value, candidate: &Value) -> Option<u64> {
    let id = val_to_u64(&candidate["id"])?;
    (id != 0
        && id != val_to_u64(&original["id"])?
        && candidate["readable"] == true
        && candidate["isrc"].as_str()? == original["isrc"].as_str()?
        && val_to_u64(&candidate["duration"])?.abs_diff(val_to_u64(&original["duration"])?) <= 2)
        .then_some(id)
}

pub(super) fn is_license_token_expired(root: &Value) -> bool {
    let has_code = |errors: &Value| {
        errors.as_array().is_some_and(|list| {
            list.iter()
                .any(|e| matches!(val_to_u64(&e["code"]), Some(2000..=2002)))
        })
    };
    has_code(&root["errors"]) || has_code(&root["data"][0]["errors"])
}

pub(super) fn playlist_picture_kind(raw: &str) -> &str {
    match raw.trim() {
        kind @ ("cover" | "artist" | "misc") => kind,
        _ => "playlist",
    }
}

pub(super) fn parse_iso_date(raw: &str) -> String {
    let date = raw.trim().split([' ', 'T']).next().unwrap_or_default();
    let mut parts = date.split('-').map(|s| s.parse::<u16>().unwrap_or(0));
    if date.len() == 10
        && matches!(parts.next(), Some(1..=9999))
        && matches!(parts.next(), Some(1..=12))
        && matches!(parts.next(), Some(1..=31))
    {
        date.to_owned()
    } else {
        String::new()
    }
}

/// Validates and extracts `results` from a PHP `gw-light.php` JSON envelope.
/// PHP serializes empty error maps as `[]` (array) and non-empty errors as `{...}` (object).
pub fn extract_gw_results(mut root: Value) -> Result<Value> {
    match &root["error"] {
        Value::Null => {}
        Value::Array(errors) if errors.is_empty() => {}
        Value::Object(errors) if errors.is_empty() => {}
        Value::Object(errors)
            if errors.contains_key("VALID_TOKEN_REQUIRED")
                || errors.contains_key("GATEWAY_ERROR") =>
        {
            bail!("Deezer: VALID_TOKEN_REQUIRED")
        }
        Value::Object(errors) if errors.contains_key("ERROR_DATA_EXISTS") => {
            return Ok(Value::Bool(true));
        }
        _ => bail!("Deezer API error"),
    }
    root.get_mut("results")
        .map(Value::take)
        .context("Deezer returned no result")
}

pub(super) fn data_rows(root: &Value) -> Result<&[Value]> {
    if !root["error"].is_null() {
        bail!("Deezer API error");
    }
    Ok(root["data"].as_array().context("Deezer returned no list")?)
}

pub(super) fn parse_results<T>(
    root: &Value,
    parse: impl Fn(&Value) -> Option<T>,
) -> Result<Vec<T>> {
    data_rows(root)?
        .iter()
        .map(parse)
        .collect::<Option<_>>()
        .context("Invalid data in Deezer response")
}

pub fn parse_gw_track(v: &Value) -> Option<Track> {
    let id = val_to_string(&v["SNG_ID"])?;
    if id.is_empty() || id == "0" {
        return None;
    }
    let mut title = val_to_string(&v["SNG_TITLE"]).unwrap_or_else(|| "Untitled".into());
    if let Some(ver) = val_to_string(&v["VERSION"])
        && !ver.is_empty()
        && !title.contains(&ver)
    {
        title.push(' ');
        title.push_str(&ver);
    }
    let artist = val_to_string(&v["ART_NAME"]).unwrap_or_else(|| "Unknown Artist".into());
    let artist_id = val_to_u64(&v["ART_ID"]).filter(|id| *id != 0);
    let album = val_to_string(&v["ALB_TITLE"]).unwrap_or_default();
    let cover_id = val_to_string(&v["ALB_PICTURE"]).unwrap_or_default();
    let duration_secs = val_to_u64(&v["DURATION"]).unwrap_or(0).try_into().ok()?;
    let explicit = is_explicit_value(&v["EXPLICIT_LYRICS"]);
    let added_at = val_to_string(&v["DATE_ADD"])
        .or_else(|| val_to_string(&v["TIME_ADD"]))
        .map(|raw| format::date_or_timestamp(&raw))
        .unwrap_or_default();
    let rank = val_to_u64(&v["RANK_SNG"])
        .or_else(|| val_to_u64(&v["RANK"]))
        .unwrap_or(0)
        .min(1_000_000) as u32;
    let track_token = val_to_string(&v["TRACK_TOKEN"]).unwrap_or_default();
    let preview_url = v["MEDIA"]
        .as_array()
        .and_then(|arr| arr.first())
        .and_then(|m| val_to_string(&m["HREF"]));

    Some(Track {
        id,
        title: title.into(),
        artist: artist.into(),
        artist_id,
        album: album.into(),
        album_id: val_to_u64(&v["ALB_ID"]).filter(|id| *id != 0),
        cover_id,
        duration_secs,
        explicit,
        added_at: added_at.into(),
        rank,
        track_token,
        fallback_id: fallback_id(v),
        preview_url,
    })
}

/// Parses a track object from Deezer's public REST API (`api.deezer.com`),
/// using `album_override` when fetching tracks inside a known album context.
pub(super) fn parse_public_track(
    row: &Value,
    album_override: Option<(u64, &str, &str)>,
) -> Option<Track> {
    let id = val_to_u64(&row["id"]).filter(|&v| v != 0)?.to_string();
    let title = val_to_string(&row["title"])?;
    let artist = val_to_string(&row["artist"]["name"]).unwrap_or_default();
    let artist_id = val_to_u64(&row["artist"]["id"]).filter(|&v| v != 0);
    let (album_id, album, cover_id) = match album_override {
        Some((aid, atitle, acover)) => (
            Some(aid),
            atitle.to_owned(),
            if acover.is_empty() {
                extract_public_cover_key(row, "cover", &[])
            } else {
                acover.to_owned()
            },
        ),
        None => {
            let aid = val_to_u64(&row["album"]["id"]).filter(|&v| v != 0);
            let atitle = val_to_string(&row["album"]["title"]).unwrap_or_default();
            let row_cover = extract_public_cover_key(row, "cover", &[]);
            let cover = if !row_cover.is_empty() {
                row_cover
            } else {
                extract_public_cover_key(
                    &row["album"],
                    "cover",
                    &["cover_xl", "cover_big", "cover_medium", "cover"],
                )
            };
            (aid, atitle, cover)
        }
    };

    Some(Track {
        id,
        title: title.into(),
        artist: artist.into(),
        artist_id,
        album: album.into(),
        album_id,
        cover_id,
        duration_secs: val_to_u64(&row["duration"]).unwrap_or(0).try_into().ok()?,
        explicit: row["explicit_lyrics"].as_bool().unwrap_or(false),
        added_at: val_to_string(&row["time_add"])
            .map(|raw| format::date_or_timestamp(&raw))
            .unwrap_or_default()
            .into(),
        rank: val_to_u64(&row["rank"]).unwrap_or(0).min(1_000_000) as u32,
        track_token: String::new(),
        fallback_id: fallback_id(row),
        preview_url: val_to_string(&row["preview"]),
    })
}

pub(super) fn parse_profile_playlist(item: &Value) -> Option<(String, PlaylistSummary)> {
    let id = val_to_string(&item["PLAYLIST_ID"]).filter(|s| !s.is_empty())?;
    let title = val_to_string(&item["TITLE"]).unwrap_or_else(|| "Playlist".into());
    let track_count = val_to_u64(&item["NB_SONG"]).unwrap_or(0);
    let pic = val_to_string(&item["PLAYLIST_PICTURE"]).unwrap_or_default();
    let pic_type = val_to_string(&item["PICTURE_TYPE"]).unwrap_or_default();
    let cover_key = make_cover_key(playlist_picture_kind(&pic_type), &pic);
    Some((
        id.clone(),
        PlaylistSummary {
            id,
            title,
            track_count,
            cover_key,
            creator: val_to_string(&item["PARENT_USERNAME"])
                .or_else(|| val_to_string(&item["USER"]["BLOG_NAME"]))
                .unwrap_or_default(),
            creator_id: val_to_u64(&item["PARENT_USER_ID"]).filter(|&uid| uid != 0),
            collaborative: val_to_u64(&item["STATUS"]) == Some(2),
        },
    ))
}

const FLOW_GENRE_PALETTE: &[u32] = &[
    0xff6b4a, 0x38bdf8, 0x34d399, 0xf472b6, 0xf59e0b, 0x6366f1, 0xef4444, 0x14b8a6, 0xfb7185,
    0x84cc16,
];

fn parse_hex_color(value: &Value) -> Option<u32> {
    let raw = value.as_str()?.trim().trim_start_matches('#');
    (raw.len() == 6)
        .then(|| u32::from_str_radix(raw, 16).ok())
        .flatten()
}

fn next_flow_accent(existing: &[FlowMood]) -> u32 {
    FLOW_GENRE_PALETTE
        .iter()
        .copied()
        .find(|color| !existing.iter().any(|m| m.accent_hex == *color))
        .unwrap_or_else(|| {
            FLOW_GENRE_PALETTE[existing.len().saturating_sub(1) % FLOW_GENRE_PALETTE.len()]
        })
}

pub fn parse_home_feed(root: &Value) -> HomeFeed {
    let defaults = default_flow_moods();
    let mut moods = vec![defaults[0].clone()];
    let mut shelves = Vec::new();
    let Some(sections) = root["sections"].as_array() else {
        return HomeFeed {
            moods: defaults,
            shelves,
        };
    };

    for section in sections {
        let title = val_to_string(&section["title"]).unwrap_or_default();
        let Some(items_arr) = section["items"].as_array() else {
            continue;
        };

        let mut cards = Vec::new();
        let mut track_count = 0usize;

        for item in items_arr {
            if item["type"] == "flow" {
                let data = &item["data"];
                let cfg = val_to_string(&item["id"])
                    .filter(|id| !id.is_empty())
                    .or_else(|| val_to_string(&data["id"]))
                    .unwrap_or_default();
                let m_title = val_to_string(&item["title"])
                    .or_else(|| val_to_string(&data["title"]))
                    .unwrap_or_default();
                if !cfg.is_empty()
                    && cfg != "default"
                    && !m_title.is_empty()
                    && !moods.iter().any(|m| m.id == cfg)
                {
                    if let Some(preset) =
                        defaults.iter().find(|m| m.id == cfg || m.title == m_title)
                    {
                        moods.push(FlowMood {
                            id: cfg,
                            ..preset.clone()
                        });
                        continue;
                    }
                    let accent_hex = parse_hex_color(&item["color"])
                        .or_else(|| parse_hex_color(&data["color"]))
                        .or_else(|| parse_hex_color(&data["background_color"]))
                        .unwrap_or_else(|| next_flow_accent(&moods));
                    moods.push(FlowMood {
                        id: cfg,
                        title: m_title,
                        subtitle: val_to_string(&item["subtitle"])
                            .unwrap_or_else(|| "Personal mood mix".into()),
                        accent_hex,
                    });
                }
                continue;
            }
            if let Some(card) = parse_home_item(item) {
                if matches!(card.target, HomeItemTarget::Track(_)) {
                    track_count += 1;
                }
                cards.push(card);
            }
        }

        if cards.is_empty() {
            continue;
        }
        let section_title = if title.is_empty() {
            "Recommended".into()
        } else {
            title
        };
        let lower_title = section_title.to_lowercase();
        let is_mix_tracks = track_count * 2 >= cards.len()
            || lower_title.contains("inspired by")
            || lower_title.contains("миксы на основе");
        let layout = if is_mix_tracks {
            HomeShelfLayout::TrackGrid
        } else {
            HomeShelfLayout::Cards
        };
        let limit = if layout == HomeShelfLayout::TrackGrid {
            12
        } else {
            24
        };
        cards.truncate(limit);
        shelves.push(HomeShelf {
            title: section_title,
            subtitle: String::new(),
            more: None,
            layout,
            items: cards,
        });
        if shelves.len() >= 24 {
            break;
        }
    }

    if moods.len() == 1 {
        moods = defaults;
    }
    HomeFeed { moods, shelves }
}

pub(super) fn search_card(row: &Value, kind: SearchKind) -> Option<HomeCard> {
    let (id_field, name_field, pic_field, pic_type) = match kind {
        SearchKind::Albums => ("ALB_ID", "ALB_TITLE", "ALB_PICTURE", "cover"),
        SearchKind::Artists => ("ART_ID", "ART_NAME", "ART_PICTURE", "artist"),
        SearchKind::Playlists => ("PLAYLIST_ID", "TITLE", "PLAYLIST_PICTURE", "playlist"),
        _ => return None,
    };
    let number = |gw: &str, rest: &str| val_to_u64(&row[gw]).or_else(|| val_to_u64(&row[rest]));
    let id = number(id_field, "id").filter(|id| *id != 0)?;
    let title = val_to_string(&row[name_field])
        .or_else(|| {
            val_to_string(
                &row[if kind == SearchKind::Artists {
                    "name"
                } else {
                    "title"
                }],
            )
        })
        .filter(|s| !s.trim().is_empty())
        .or_else(|| (kind == SearchKind::Playlists).then(|| "Untitled".into()))?;
    let pic_type = row["PICTURE_TYPE"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| row["picture_type"].as_str().filter(|s| !s.is_empty()))
        .unwrap_or(pic_type);
    let cover_key = if let Some(pic) = row[pic_field].as_str().filter(|s| !s.is_empty()) {
        make_cover_key(pic_type, pic)
    } else {
        extract_public_cover_key(
            row,
            pic_type,
            &[
                "cover_big",
                "picture_big",
                "cover_medium",
                "picture_medium",
                "cover_xl",
                "picture_xl",
            ],
        )
    };
    let count = || {
        number("NB_SONG", "nb_tracks")
            .map(format::tracks)
            .unwrap_or_default()
    };
    let (target, subtitle, detail) = match kind {
        SearchKind::Albums => {
            let record_type = val_to_string(&row["record_type"])
                .or_else(|| val_to_string(&row["TYPE"]))
                .map(|s| format::album_kind(parse_album_kind(&s)))
                .unwrap_or_default();
            let date = row["DIGITAL_RELEASE_DATE"]
                .as_str()
                .or(row["release_date"].as_str())
                .and_then(|s| s.get(..4))
                .filter(|year| *year != "0000")
                .unwrap_or_default();
            (
                HomeItemTarget::Album {
                    id,
                    title: title.clone(),
                    cover: cover_key.clone(),
                },
                val_to_string(&row["ART_NAME"])
                    .or_else(|| val_to_string(&row["artist"]["name"]))
                    .unwrap_or_default(),
                format::details([record_type.into(), date.into(), count()]),
            )
        }
        SearchKind::Artists => (
            HomeItemTarget::Artist {
                id,
                name: title.clone(),
            },
            number("NB_FAN", "nb_fan")
                .map(format::fans)
                .unwrap_or_else(|| "Artist".into()),
            number("NB_ALBUM", "nb_album")
                .map(format::releases)
                .unwrap_or_default(),
        ),
        SearchKind::Playlists => (
            HomeItemTarget::Playlist {
                id: id.to_string(),
                title: title.clone(),
            },
            val_to_string(&row["PARENT_USERNAME"])
                .or_else(|| val_to_string(&row["user"]["name"]))
                .or_else(|| val_to_string(&row["creator"]["name"]))
                .unwrap_or_else(|| "Playlist".into()),
            format::details([
                count(),
                number("NB_FAN", "fans")
                    .map(format::fans)
                    .unwrap_or_default(),
            ]),
        ),
        _ => return None,
    };
    Some(HomeCard {
        title,
        subtitle,
        detail,
        cover_key,
        target,
        is_round: kind == SearchKind::Artists,
        explicit: is_explicit_value(&row["EXPLICIT_LYRICS"])
            || is_explicit_value(&row["explicit_lyrics"]),
    })
}

fn channel_path(value: &Value) -> Option<&str> {
    let raw = value.as_str()?;
    let path = raw.strip_prefix('/').unwrap_or(raw);
    let slug = path.strip_prefix("channels/")?;
    (slug != "charts"
        && slug.split('/').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        }))
    .then_some(path)
}

fn channel_card(item: &Value) -> Option<HomeCard> {
    let data = &item["data"];
    if item["type"] == "channel" {
        let target = &item["target"];
        let path = match target.as_str()? {
            "/concerts" => "concerts",
            _ => channel_path(target)?,
        };
        let title = item["title"].as_str()?.trim();
        if title.is_empty() {
            return None;
        }
        let linked = &item["image_linked_item"];
        let cover_key =
            if let (Some(kind), Some(md5)) = (linked["type"].as_str(), linked["md5"].as_str()) {
                make_cover_key(kind, md5)
            } else {
                extract_item_cover_key(item, "misc")
            };
        return Some(HomeCard {
            title: title.into(),
            target: HomeItemTarget::Channel {
                path: path.into(),
                title: title.into(),
                color: parse_hex_color(&item["background_color"]),
            },
            cover_key,
            subtitle: String::new(),
            detail: String::new(),
            is_round: false,
            explicit: false,
        });
    }

    let mut card = parse_home_item(item)?;
    match card.target {
        HomeItemTarget::Album { .. } => {
            if let Some(artist) = data["ART_NAME"].as_str().filter(|s| !s.is_empty()) {
                card.subtitle = artist.into();
            }
            if let Some(date) = data["DIGITAL_RELEASE_DATE"]
                .as_str()
                .map(parse_iso_date)
                .filter(|s| !s.is_empty())
            {
                card.detail = format!("Released on {}", format::date(&date));
            }
        }
        HomeItemTarget::Playlist { .. } => {
            if let Some(fans) = val_to_u64(&data["NB_FAN"]) {
                card.subtitle =
                    format::details([std::mem::take(&mut card.detail), format::fans(fans)]);
            } else if !card.subtitle.is_empty() {
                card.detail.clear();
            }
        }
        _ => {}
    }
    Some(card)
}

pub(super) fn parse_channel(root: &Value) -> Result<Vec<HomeShelf>> {
    let sections = root["sections"]
        .as_array()
        .context("Invalid Deezer channel response")?;
    let mut shelves = Vec::new();
    for section in sections {
        let Some(rows) = section["items"].as_array() else {
            continue;
        };
        let mut items: Vec<_> = rows.iter().filter_map(channel_card).collect();
        if items.is_empty() {
            continue;
        }
        let layout = if items
            .iter()
            .all(|c| matches!(c.target, HomeItemTarget::Channel { .. }))
        {
            HomeShelfLayout::Channels
        } else {
            match section["layout"].as_str() {
                Some("grid") => HomeShelfLayout::Grid,
                Some("large-card") if rows.len() == 1 => {
                    if let Some(description) =
                        rows[0]["description"].as_str().filter(|s| !s.is_empty())
                    {
                        items[0].detail = description.into();
                    }
                    HomeShelfLayout::Featured
                }
                _ => HomeShelfLayout::Cards,
            }
        };
        shelves.push(HomeShelf {
            title: val_to_string(&section["title"]).unwrap_or_default(),
            subtitle: val_to_string(&section["subtitle"]).unwrap_or_default(),
            more: channel_path(&section["target"])
                .filter(|_| section["hasMoreItems"] != false)
                .map(str::to_owned),
            layout,
            items,
        });
    }
    if shelves.is_empty() {
        bail!("No music available on this page. Try refreshing.");
    }
    Ok(shelves)
}

fn parse_home_item(item: &Value) -> Option<HomeCard> {
    let item_type = item["type"].as_str().unwrap_or("");
    let data = &item["data"];
    let title = val_to_string(&item["title"])
        .filter(|s| !s.is_empty())
        .or_else(|| val_to_string(&data["TITLE"]))
        .or_else(|| val_to_string(&data["ALB_TITLE"]))
        .or_else(|| val_to_string(&data["SNG_TITLE"]))
        .or_else(|| val_to_string(&data["ART_NAME"]))?;
    let subtitle = val_to_string(&item["subtitle"]).unwrap_or_default();
    let explicit = is_explicit_value(&data["EXPLICIT_LYRICS"]);

    match item_type {
        "playlist" => {
            let id = val_to_string(&data["PLAYLIST_ID"])
                .or_else(|| val_to_string(&item["item_id"]))
                .or_else(|| val_to_string(&item["id"]))?;
            Some(HomeCard {
                cover_key: extract_item_cover_key(item, "playlist"),
                detail: val_to_u64(&data["NB_SONG"])
                    .map(format::tracks)
                    .unwrap_or_default(),
                is_round: false,
                explicit,
                subtitle,
                target: HomeItemTarget::Playlist {
                    id,
                    title: title.clone(),
                },
                title,
            })
        }
        "smarttracklist" => {
            let id = val_to_string(&data["SMARTTRACKLIST_ID"])
                .or_else(|| val_to_string(&item["item_id"]))
                .or_else(|| val_to_string(&item["id"]))?;
            Some(HomeCard {
                cover_key: extract_item_cover_key(item, "misc"),
                detail: String::new(),
                is_round: false,
                explicit,
                subtitle,
                target: HomeItemTarget::SmartTracklist {
                    id,
                    title: title.clone(),
                },
                title,
            })
        }
        "album" => {
            let id = val_to_u64(&data["ALB_ID"])
                .or_else(|| val_to_u64(&item["item_id"]))
                .or_else(|| val_to_u64(&item["id"]))
                .filter(|&v| v != 0)?;
            let cover_key = extract_item_cover_key(item, "cover");
            Some(HomeCard {
                cover_key: cover_key.clone(),
                detail: val_to_u64(&data["NB_SONG"])
                    .map(format::tracks)
                    .unwrap_or_default(),
                is_round: false,
                explicit,
                subtitle: if subtitle.is_empty() {
                    val_to_string(&data["ART_NAME"]).unwrap_or_default()
                } else {
                    subtitle
                },
                target: HomeItemTarget::Album {
                    id,
                    title: title.clone(),
                    cover: cover_key,
                },
                title,
            })
        }
        "artist" => {
            let id = val_to_u64(&data["ART_ID"])
                .or_else(|| val_to_u64(&item["item_id"]))
                .or_else(|| val_to_u64(&item["id"]))
                .filter(|&v| v != 0)?;
            Some(HomeCard {
                cover_key: extract_item_cover_key(item, "artist"),
                detail: val_to_u64(&data["NB_FAN"])
                    .map(format::fans)
                    .unwrap_or_default(),
                is_round: true,
                explicit: false,
                subtitle,
                target: HomeItemTarget::Artist {
                    id,
                    name: title.clone(),
                },
                title,
            })
        }
        "radio" => {
            let id = val_to_string(&data["RADIO_ID"])
                .or_else(|| val_to_string(&item["item_id"]))
                .or_else(|| val_to_string(&item["id"]))?;
            Some(HomeCard {
                cover_key: extract_item_cover_key(item, "misc"),
                detail: String::new(),
                is_round: false,
                explicit,
                subtitle,
                target: HomeItemTarget::Radio {
                    id,
                    title: title.clone(),
                },
                title,
            })
        }
        "song" | "track" | "mix" | "track_mix" => {
            let track = parse_gw_track(data)?;
            let sub = if subtitle.is_empty() {
                track.artist.to_string()
            } else {
                subtitle
            };
            Some(HomeCard {
                cover_key: make_cover_key("cover", &track.cover_id),
                detail: track.album.to_string(),
                is_round: false,
                explicit,
                title: track.title.to_string(),
                subtitle: sub,
                target: HomeItemTarget::Track(track),
            })
        }
        _ => None,
    }
}

pub(super) fn is_explicit_value(v: &Value) -> bool {
    v.as_str().is_some_and(|s| s == "1" || s == "4")
        || v.as_u64().is_some_and(|n| n == 1 || n == 4)
        || v.as_bool().unwrap_or(false)
}

pub(super) fn parse_album_kind(raw: &str) -> AlbumKind {
    match raw.trim().to_ascii_lowercase().as_str() {
        "0" | "single" => AlbumKind::Single,
        "2" | "compile" | "compilation" => AlbumKind::Compilation,
        "3" | "ep" => AlbumKind::Ep,
        _ => AlbumKind::Album,
    }
}

pub fn strip_basic_html(raw: &str) -> String {
    fn entity(name: &str) -> Option<char> {
        Some(match name {
            "nbsp" => ' ',
            "amp" => '&',
            "quot" => '"',
            "apos" => '\'',
            "lt" => '<',
            "gt" => '>',
            "ndash" => '–',
            "mdash" => '—',
            "rsquo" => '’',
            "hellip" => '…',
            _ => {
                let raw = name.strip_prefix('#')?;
                let code = if let Some(hex) = raw.strip_prefix(['x', 'X']) {
                    u32::from_str_radix(hex, 16).ok()?
                } else {
                    raw.parse().ok()?
                };
                char::from_u32(code).filter(|ch| !ch.is_control())?
            }
        })
    }

    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(i) = rest.find(['<', '&']) {
        out.push_str(&rest[..i]);
        let marker = rest.as_bytes()[i];
        rest = &rest[i + 1..];
        if marker == b'<'
            && rest.starts_with(|c: char| c.is_ascii_alphabetic() || c == '/')
            && let Some((tag, tail)) = rest.split_once('>')
        {
            let name = tag
                .split_ascii_whitespace()
                .next()
                .unwrap_or("")
                .trim_end_matches('/');
            if name.eq_ignore_ascii_case("br") {
                out.push('\n');
            } else if name.eq_ignore_ascii_case("/p") {
                out.push_str("\n\n");
            }
            rest = tail;
        } else if marker == b'&'
            && let Some(end) = rest.bytes().take(12).position(|b| b == b';')
            && let Some(ch) = entity(&rest[..end])
        {
            out.push(ch);
            rest = &rest[end + 1..];
        } else {
            out.push(marker as char);
        }
    }
    out.push_str(rest);
    out.trim().to_owned()
}

pub fn parse_gw_artist_page(fallback_name: &str, root: &Value) -> ArtistPage {
    use super::artist::{MAX_ALBUMS, MAX_PLAYLISTS, MAX_RELATED, MAX_TOP, rows};

    let mut page = ArtistPage::default();
    page.merge_profile(root);
    if page.name.is_empty() {
        page.name = fallback_name.to_owned();
    }
    let mut seen = HashSet::new();
    page.top_tracks = Arc::new(
        rows(&root["TOP"])
            .iter()
            .filter_map(parse_gw_track)
            .filter(|t| seen.insert(t.id.clone()))
            .take(MAX_TOP)
            .collect(),
    );
    for (key, kind) in [
        ("ALBUMS", AlbumKind::Album),
        ("SINGLES", AlbumKind::Single),
        ("EPS", AlbumKind::Ep),
        ("COMPILATIONS", AlbumKind::Compilation),
        ("LATEST_RELEASE", AlbumKind::Album),
        ("LAST_RELEASE", AlbumKind::Album),
    ] {
        for row in rows(&root[key]).iter().take(MAX_ALBUMS) {
            if let Some(album) = ArtistAlbum::parse(row, &page.name, kind) {
                page.add_album(album);
            }
        }
    }
    let highlight = &root["HIGHLIGHT"];
    if highlight["TYPE"] == "album"
        && let Some(album) = ArtistAlbum::parse(&highlight["ITEM"], &page.name, AlbumKind::Album)
    {
        page.add_album(album);
    } else if highlight["TYPE"] == "playlist"
        && let Some(playlist) = ArtistPlaylist::parse(&highlight["ITEM"], true)
    {
        page.add_playlist(playlist);
    }
    page.update_latest();
    for artist in rows(&root["RELATED_ARTISTS"])
        .iter()
        .filter_map(RelatedArtist::parse)
        .take(MAX_RELATED)
    {
        page.add_related(artist);
    }
    for (key, selected) in [
        ("SELECTED_PLAYLIST", true),
        ("RELATED_PLAYLIST", false),
        ("RELATED_PLAYLISTS", false),
        ("PLAYLISTS", false),
    ] {
        for playlist in rows(&root[key])
            .iter()
            .filter_map(|row| ArtistPlaylist::parse(row, selected))
            .take(MAX_PLAYLISTS)
        {
            page.add_playlist(playlist);
        }
    }
    page
}

pub(super) fn val_to_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

pub(super) fn val_to_u64(v: &Value) -> Option<u64> {
    match v {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.parse::<u64>().ok(),
        _ => None,
    }
}
