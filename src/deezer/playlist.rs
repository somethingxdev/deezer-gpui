use super::{
    DeezerClient, PlaylistSummary, Track, UserSession, parse_profile_playlist, val_to_u64,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(Clone)]
pub(crate) enum PlaylistEdit {
    Create {
        title: String,
        track_id: Option<u64>,
    },
    Rename {
        id: String,
        previous: String,
        title: String,
    },
    Add {
        id: String,
        track_id: u64,
    },
    ChangeRows {
        id: String,
        displayed: Arc<Vec<Track>>,
        from: usize,
        to: Option<usize>,
    },
}

pub(crate) struct PlaylistSaved {
    pub summary: PlaylistSummary,
    pub tracks: Option<Arc<Vec<Track>>>,
    pub message: &'static str,
}

const CHANGED: &str = "The playlist changed. Refresh it before editing.";
const UNCONFIRMED: &str = "Couldn’t confirm the change. Refresh the playlist before trying again.";

fn title(value: &str) -> Result<&str> {
    let value = value.trim();
    ensure!(
        !value.is_empty() && value.chars().count() <= 100 && !value.chars().any(char::is_control),
        "Use a playlist name between 1 and 100 characters."
    );
    Ok(value)
}

fn same_order(tracks: &[Track], ids: &[&str]) -> bool {
    tracks.iter().map(|t| t.id.as_str()).eq(ids.iter().copied())
}

impl DeezerClient {
    fn editable_playlist(&self, id: &str, user: &UserSession) -> Result<PlaylistSummary> {
        ensure!(
            id.parse::<u64>()
                .is_ok_and(|v| v > 0 && v.to_string() == id)
                && id != user.loved_playlist_id,
            "Invalid playlist"
        );
        let page = self
            .gw_call(
                "deezer.pagePlaylist",
                json!({
                    "playlist_id": id, "lang":"en", "start":0, "nb":1, "header":true, "tab":0
                }),
            )
            .context("Couldn’t check playlist permissions.")?;
        let data = &page["DATA"];
        let (_, playlist) = parse_profile_playlist(data).context("Playlist unavailable.")?;
        ensure!(
            playlist.id == id && playlist.writable_by(user),
            "You can’t edit this playlist."
        );
        ensure!(
            val_to_u64(&data["NB_SONG"]).is_some() && data["TITLE"].is_string(),
            "{CHANGED}"
        );
        Ok(playlist)
    }

    pub(crate) fn edit_playlist(
        &self,
        edit: PlaylistEdit,
        current: impl Fn() -> bool,
    ) -> Result<PlaylistSaved> {
        let user = self
            .session
            .read()
            .ok()
            .and_then(|s| s.as_ref().map(|s| s.public.clone()))
            .filter(|s| s.user_id != 0 && current())
            .context("Please sign in again.")?;
        // A dropped reply could mean the server committed the edit. Never replay a write.
        let write = |method: &str, body: Value| {
            let token = self
                .session
                .read()
                .ok()
                .and_then(|s| {
                    s.as_ref()
                        .filter(|s| s.public.user_id == user.user_id)
                        .map(|s| s.api_token.clone())
                })
                .filter(|t| !t.is_empty() && current())
                .context("Edit cancelled.")?;
            let response = self
                .gw_response(method, &token, &body)
                .context(UNCONFIRMED)?;
            // Only idempotent favorite operations can treat an existing entry as success.
            ensure!(
                response["error"].get("ERROR_DATA_EXISTS").is_none(),
                "{UNCONFIRMED}"
            );
            let result = super::extract_gw_results(response).context(UNCONFIRMED)?;
            ensure!(
                current() && !result.is_null() && result != false,
                "{UNCONFIRMED}"
            );
            Ok::<_, anyhow::Error>(result)
        };
        let id = match &edit {
            PlaylistEdit::Create {
                title: name,
                track_id,
            } => {
                let name = title(name)?;
                ensure!(*track_id != Some(0), "Invalid track");
                let songs: Vec<_> = track_id.iter().map(|id| (id.to_string(), 0)).collect();
                let result = write(
                    "playlist.create",
                    json!({"title":name, "status":1, "description":"", "songs":songs}),
                )?;
                let id = val_to_u64(&result)
                    .or_else(|| val_to_u64(&result["PLAYLIST_ID"]))
                    .or_else(|| val_to_u64(&result["id"]))
                    .filter(|&v| v > 0)
                    .context(UNCONFIRMED)?;
                let summary = self
                    .editable_playlist(&id.to_string(), &user)
                    .context(UNCONFIRMED)?;
                ensure!(
                    summary.creator_id == Some(user.user_id)
                        && summary.title == name
                        && summary.track_count == songs.len() as u64,
                    "{UNCONFIRMED}"
                );
                let tracks = if let Some(track) = track_id {
                    let rows = self
                        .get_playlist_tracks(&summary.id, current)
                        .context(UNCONFIRMED)?;
                    ensure!(same_order(&rows, &[&track.to_string()]), "{UNCONFIRMED}");
                    Some(rows.into())
                } else {
                    None
                };
                return Ok(PlaylistSaved {
                    summary,
                    tracks,
                    message: "Playlist created",
                });
            }
            PlaylistEdit::Rename { id, .. }
            | PlaylistEdit::Add { id, .. }
            | PlaylistEdit::ChangeRows { id, .. } => id,
        };
        let mut summary = self.editable_playlist(id, &user)?;
        ensure!(
            matches!(edit, PlaylistEdit::Add { .. }) || summary.creator_id == Some(user.user_id),
            "Only the owner can manage this playlist."
        );
        if let PlaylistEdit::Rename {
            previous,
            title: name,
            ..
        } = &edit
        {
            let name = title(name)?;
            ensure!(summary.title == *previous, "{CHANGED}");
            ensure!(previous != name, "Enter a new playlist name.");
            write("playlist.update", json!({"playlist_id":id, "title":name}))?;
            summary = self.editable_playlist(id, &user).context(UNCONFIRMED)?;
            ensure!(summary.title == name, "{UNCONFIRMED}");
            return Ok(PlaylistSaved {
                summary,
                tracks: None,
                message: "Playlist renamed",
            });
        }

        let before = self
            .get_playlist_tracks(id, &current)
            .context("Couldn’t check the playlist. Try again.")?;
        ensure!(before.len() as u64 == summary.track_count, "{CHANGED}");
        let mut ids: Vec<_> = before.iter().map(|t| t.id.as_str()).collect();
        ensure!(
            ids.iter().all(|id| id
                .parse::<i64>()
                .is_ok_and(|n| n != 0 && n.to_string() == *id)),
            "{CHANGED}"
        );
        let added;
        let (method, body, message) = match &edit {
            PlaylistEdit::Add { track_id, .. } => {
                ensure!(*track_id > 0, "Invalid track");
                added = track_id.to_string();
                ensure!(
                    !ids.contains(&added.as_str()),
                    "This track is already in the playlist."
                );
                ids.push(&added);
                (
                    "playlist.addSongs",
                    json!({"playlist_id":id,"songs":[[added,0]],"offset":-1}),
                    "Track added to playlist",
                )
            }
            PlaylistEdit::ChangeRows {
                displayed,
                from,
                to,
                ..
            } => {
                ensure!(
                    same_order(displayed, &ids) && *from < ids.len(),
                    "{CHANGED}"
                );
                if let Some(to) = *to {
                    ensure!(to < ids.len() && from.abs_diff(to) == 1, "{CHANGED}");
                    ids.swap(*from, to);
                    (
                        "playlist.updateOrder",
                        json!({"playlist_id":id,"position":"0","order":ids}),
                        "Playlist order updated",
                    )
                } else {
                    let removed = ids.remove(*from);
                    // deleteSongs addresses a song by ID and can affect every copy.
                    ensure!(
                        !ids.contains(&removed),
                        "This track appears more than once. Deezer can’t safely remove just this copy."
                    );
                    (
                        "playlist.deleteSongs",
                        json!({"playlist_id":id,"songs":[[removed,0]]}),
                        "Track removed from playlist",
                    )
                }
            }
            _ => unreachable!(),
        };
        ensure!(write(method, body)? == true, "{UNCONFIRMED}");
        let after = self.get_playlist_tracks(id, current).context(UNCONFIRMED)?;
        ensure!(same_order(&after, &ids), "{UNCONFIRMED}");
        summary.track_count = after.len() as u64;
        Ok(PlaylistSaved {
            summary,
            tracks: Some(after.into()),
            message,
        })
    }
}
