use gpui_kit::SharedString;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub id: String,
    pub title: SharedString,
    pub artist: SharedString,
    #[serde(default)]
    pub artist_id: Option<u64>,
    pub album: SharedString,
    pub album_id: Option<u64>,
    pub cover_id: String,
    pub duration_secs: u32,
    #[serde(default)]
    pub explicit: bool,
    #[serde(default)]
    pub added_at: SharedString,
    #[serde(default)]
    pub rank: u32,
    #[serde(skip)]
    pub track_token: String,
    #[serde(skip)]
    pub fallback_id: Option<u64>,
    #[serde(skip)]
    pub preview_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistSummary {
    pub id: String,
    pub title: String,
    pub track_count: u64,
    #[serde(default)]
    pub cover_key: String,
    #[serde(default)]
    pub creator: String,
    #[serde(default)]
    pub creator_id: Option<u64>,
    #[serde(default)]
    pub collaborative: bool,
}

impl PlaylistSummary {
    pub fn writable_by(&self, user: &UserSession) -> bool {
        user.user_id != 0
            && self.id != user.loved_playlist_id
            && self.id.parse::<u64>().is_ok_and(|id| id > 0)
            && (self.creator_id == Some(user.user_id) || self.collaborative)
    }
}

#[derive(Clone, Debug)]
pub struct AlbumSummary {
    pub id: u64,
    pub title: String,
    pub artist: String,
    pub cover_key: String,
    pub year: String,
    pub explicit: bool,
}

#[derive(Clone, Debug)]
pub struct ArtistSummary {
    pub id: u64,
    pub name: String,
    pub cover_key: String,
    pub fans: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchKind {
    All,
    Tracks,
    Albums,
    Artists,
    Playlists,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlbumKind {
    Album,
    Single,
    Ep,
    Compilation,
}

#[derive(Clone, Debug)]
pub struct ArtistAlbum {
    pub id: u64,
    pub title: String,
    pub artist: String,
    pub cover_key: String,
    pub release_date: String,
    pub record_type: AlbumKind,
    pub explicit: bool,
    pub rank: u64,
    pub nb_tracks: u64,
    pub nb_fan: u64,
    pub genre_id: u64,
    pub is_featured: bool,
}

#[derive(Clone, Debug)]
pub struct RelatedArtist {
    pub id: u64,
    pub name: String,
    pub cover_key: String,
    pub nb_fan: u64,
    pub nb_album: u64,
    pub radio: bool,
}

#[derive(Clone, Debug)]
pub struct ArtistPlaylist {
    pub id: String,
    pub title: String,
    pub cover_key: String,
    pub nb_tracks: Option<u64>,
    pub nb_fan: u64,
    pub creator: String,
    pub selected: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ArtistPage {
    pub id: u64,
    pub name: String,
    pub cover_key: String,
    pub banner_key: String,
    pub photo_credit: String,
    pub nb_fan: u64,
    /// Public discography total, excluding guest appearances. Zero if unknown.
    pub nb_album: u64,
    pub genres: Vec<String>,
    pub radio: bool,
    pub website: String,
    pub twitter: String,
    pub facebook: String,
    pub status: String,
    pub bio: String,
    pub bio_summary: String,
    pub bio_source: String,
    pub top_tracks: Arc<Vec<Track>>,
    pub latest_release: Option<ArtistAlbum>,
    pub albums: Vec<ArtistAlbum>,
    pub related_artists: Vec<RelatedArtist>,
    pub playlists: Vec<ArtistPlaylist>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlowMood {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub accent_hex: u32,
}

#[derive(Clone, Debug)]
pub enum HomeItemTarget {
    Channel {
        path: String,
        title: String,
        color: Option<u32>,
    },
    Playlist {
        id: String,
        title: String,
    },
    Album {
        id: u64,
        title: String,
        cover: String,
    },
    Artist {
        id: u64,
        name: String,
    },
    SmartTracklist {
        id: String,
        title: String,
    },
    Radio {
        id: String,
        title: String,
    },
    Track(Track),
}

#[derive(Clone, Debug)]
pub struct HomeCard {
    pub title: String,
    pub subtitle: String,
    pub detail: String,
    pub cover_key: String,
    pub is_round: bool,
    pub explicit: bool,
    pub target: HomeItemTarget,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HomeShelfLayout {
    Cards,
    TrackGrid,
    Grid,
    Featured,
    Channels,
}

#[derive(Clone, Debug)]
pub struct HomeShelf {
    pub title: String,
    pub subtitle: String,
    pub more: Option<String>,
    pub layout: HomeShelfLayout,
    pub items: Vec<HomeCard>,
}

#[derive(Clone, Debug, Default)]
pub struct HomeFeed {
    pub moods: Vec<FlowMood>,
    pub shelves: Vec<HomeShelf>,
}

pub fn default_flow_moods() -> Vec<FlowMood> {
    vec![
        FlowMood {
            id: String::new(),
            title: "For You".into(),
            subtitle: "An endless mix of favorite tracks and fresh discoveries".into(),
            accent_hex: 0xa238ff,
        },
        FlowMood {
            id: "motivation".into(),
            title: "Motivation".into(),
            subtitle: "Upbeat tempo, driving rhythm, and steady energy".into(),
            accent_hex: 0xff6b4a,
        },
        FlowMood {
            id: "chill".into(),
            title: "Chill".into(),
            subtitle: "Smooth vocals and mellow beats with gentle transitions".into(),
            accent_hex: 0x38bdf8,
        },
        FlowMood {
            id: "focus".into(),
            title: "Focus".into(),
            subtitle: "Steady pulse for deep work and concentration".into(),
            accent_hex: 0x34d399,
        },
        FlowMood {
            id: "melancholy".into(),
            title: "Melancholy".into(),
            subtitle: "Warm minor keys, ballads, and evening moods".into(),
            accent_hex: 0x818cf8,
        },
        FlowMood {
            id: "party".into(),
            title: "Party".into(),
            subtitle: "Dance hits and high-energy tracks non-stop".into(),
            accent_hex: 0xf472b6,
        },
        FlowMood {
            id: "you_and_me".into(),
            title: "Love".into(),
            subtitle: "Romantic tracks and soulful classics".into(),
            accent_hex: 0xfb7185,
        },
    ]
}

#[derive(Clone, Debug)]
pub struct UserSession {
    pub user_id: u64,
    pub user_name: String,
    pub loved_playlist_id: String,
    pub can_lossless: bool,
}

#[derive(Clone, Debug)]
pub struct StreamInfo {
    pub sources: Vec<(String, String)>,
    pub fallback_id: Option<u64>,
    // The stream may belong to a different edition than the queue entry.
    pub encrypted_track_id: Option<String>,
}
