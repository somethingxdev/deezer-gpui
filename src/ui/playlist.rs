use crate::deezer::{PlaylistEdit, PlaylistSaved, Track};
use crate::{BackendEvent, DeezerApp, NavSection, storage};
use gpui_kit::assets::IconName as Glyph;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    notification::Notification,
    popover::{Popover, PopoverState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::sync::Arc;

struct PlaylistPicker {
    owner: WeakEntity<DeezerApp>,
    track_id: u64,
    track: Track,
    popover: Option<WeakEntity<PopoverState>>,
    search: Entity<InputState>,
    choices: Vec<crate::PlaylistSummary>,
}

impl PlaylistPicker {
    fn new(
        owner: WeakEntity<DeezerApp>,
        track_id: u64,
        track: Track,
        popover: Option<WeakEntity<PopoverState>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let choices = owner
            .upgrade()
            .map(|app| {
                let app = app.read(cx);
                app.library
                    .playlists
                    .iter()
                    .filter(|p| app.auth.session.as_ref().is_some_and(|s| p.writable_by(s)))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search playlists"));
        cx.subscribe(&search, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            owner,
            track_id,
            track,
            popover,
            search,
            choices,
        }
    }

    fn close(&self, window: &mut Window, cx: &mut App) {
        if let Some(popover) = &self.popover {
            let _ = popover.update(cx, |state, cx| state.dismiss(window, cx));
        } else {
            window.close_dialog(cx);
        }
    }
}

impl Render for PlaylistPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let rows: Vec<_> = self
            .choices
            .iter()
            .enumerate()
            .filter_map(|(i, p)| p.title.to_lowercase().contains(&query).then_some(i))
            .collect();
        let count = rows.len();
        let liked = self
            .owner
            .upgrade()
            .is_some_and(|owner| owner.read(cx).is_track_liked(&self.track.id));
        v_flex()
            .gap_2()
            .min_h(px(120. + 44. * self.choices.len().min(6) as f32))
            .child(
                Input::new(&self.search)
                    .aria_label("Search playlists")
                    .cleanable(true),
            )
            .child(
                Button::new("create-with-track")
                    .ghost()
                    .icon(Glyph::Plus)
                    .accessibility_label("New playlist")
                    .child(div().flex_1().child("New playlist"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.close(window, cx);
                        let _ = this.owner.update(cx, |app, cx| {
                            app.playlist_name(None, Some(this.track_id), window, cx)
                        });
                    })),
            )
            .when("favorite tracks".contains(&query), |col| {
                col.child(
                    Button::new("add-to-loved")
                        .ghost()
                        .icon(Glyph::Heart)
                        .accessibility_label("Favorite Tracks")
                        .child(div().flex_1().child(if liked {
                            "Already in Favorite Tracks"
                        } else {
                            "Favorite Tracks"
                        }))
                        .disabled(liked)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close(window, cx);
                            let _ = this.owner.update(cx, |app, cx| {
                                if !app.is_track_liked(&this.track.id) {
                                    app.toggle_track_like(this.track.clone(), cx);
                                }
                            });
                        })),
                )
            })
            .when(
                count == 0 && !query.is_empty() && !"favorite tracks".contains(&query),
                |col| {
                    col.child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("No matching playlists"),
                    )
                },
            )
            .when(count > 0, |col| {
                col.child(
                    uniform_list(
                        "playlist-choices",
                        count,
                        cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                            range
                                .map(|pos| {
                                    let playlist = &this.choices[rows[pos]];
                                    let id = playlist.id.clone();
                                    let cover = this
                                        .owner
                                        .update(cx, |app, cx| {
                                            app.thumbnail(&playlist.cover_key, cx)
                                        })
                                        .unwrap_or_default();
                                    Button::new(("playlist-choice", pos))
                                        .ghost()
                                        .w_full()
                                        .h(px(44.))
                                        .accessibility_label(playlist.title.clone())
                                        .child(
                                            h_flex()
                                                .w_full()
                                                .gap_2()
                                                .items_center()
                                                .child(super::render_cover_art(cover, 32., 6., cx))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .truncate()
                                                        .child(playlist.title.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(cx.theme().muted_foreground)
                                                        .child(playlist.track_count.to_string()),
                                                ),
                                        )
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            let _ = this.owner.update(cx, |app, cx| {
                                                if app.save_playlist(
                                                    PlaylistEdit::Add {
                                                        id: id.clone(),
                                                        track_id: this.track_id,
                                                    },
                                                    window,
                                                    cx,
                                                ) {
                                                    this.close(window, cx);
                                                }
                                            });
                                        }))
                                })
                                .collect()
                        }),
                    )
                    .h(px(44. * count.min(6) as f32))
                    .w_full(),
                )
            })
    }
}

impl DeezerApp {
    pub(super) fn playlist_button(
        &self,
        track_id: u64,
        track: Track,
        cx: &Context<Self>,
    ) -> Popover {
        let owner = cx.weak_entity();
        Popover::new(("player-playlists", track_id))
            .anchor(Anchor::BottomLeft)
            .trigger(
                Button::new("player-add")
                    .ghost()
                    .rounded_full()
                    .p_0()
                    .size(px(32.))
                    .flex_shrink_0()
                    .icon(Glyph::Plus)
                    .tooltip("Add to playlist")
                    .accessibility_label("Add to playlist")
                    .disabled(self.library.loading_playlists || self.library.saving_playlist),
            )
            .content(move |_, window, cx| {
                let popover = cx.weak_entity();
                let picker =
                    window.use_keyed_state(("playlist-picker", track_id), cx, |window, cx| {
                        PlaylistPicker::new(
                            owner.clone(),
                            track_id,
                            track.clone(),
                            Some(popover),
                            window,
                            cx,
                        )
                    });
                div().w(px(288.)).child(picker)
            })
    }

    pub(super) fn pick_playlist(
        &self,
        track_id: u64,
        track: Track,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let owner = cx.weak_entity();
        window.open_dialog(cx, move |dialog, window, cx| {
            let picker = window.use_keyed_state(("playlist-dialog", track_id), cx, |window, cx| {
                PlaylistPicker::new(owner.clone(), track_id, track.clone(), None, window, cx)
            });
            dialog
                .centered()
                .width(px(420.))
                .title("Add to playlist")
                .child(div().truncate().child(track.title.clone()))
                .child(picker)
        });
    }

    pub(super) fn playlist_name(
        &self,
        existing: Option<(String, String)>,
        track_id: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let owner = cx.weak_entity();
        let initial = existing
            .as_ref()
            .map(|(_, title)| title.clone())
            .unwrap_or_default();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Playlist name")
                .default_value(initial)
        });
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let input = input.clone();
            let owner = owner.clone();
            let existing = existing.clone();
            dialog
                .confirm()
                .centered()
                .width(px(400.))
                .title(if existing.is_some() {
                    "Rename playlist"
                } else {
                    "New private playlist"
                })
                .child(Input::new(&input).aria_label("Playlist name"))
                .ok_text(if existing.is_some() {
                    "Rename"
                } else {
                    "Create"
                })
                .on_ok(move |_, window, cx| {
                    let title = input.read(cx).value().trim().to_owned();
                    if title.is_empty() || title.chars().count() > 100 {
                        window.push_notification("Enter a name between 1 and 100 characters.", cx);
                        return false;
                    }
                    let edit = match &existing {
                        Some((id, previous)) => PlaylistEdit::Rename {
                            id: id.clone(),
                            previous: previous.clone(),
                            title,
                        },
                        None => PlaylistEdit::Create { title, track_id },
                    };
                    owner
                        .update(cx, |app, cx| app.save_playlist(edit, window, cx))
                        .unwrap_or(false)
                })
        });
    }

    pub(super) fn change_playlist_row(
        &mut self,
        id: String,
        displayed: Arc<Vec<Track>>,
        from: usize,
        to: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = displayed[from].title.clone();
        let edit = PlaylistEdit::ChangeRows {
            id,
            displayed,
            from,
            to,
        };
        if to.is_some() {
            self.save_playlist(edit, window, cx);
            return;
        }
        let owner = cx.weak_entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let owner = owner.clone();
            let edit = edit.clone();
            dialog
                .confirm()
                .centered()
                .title("Remove from playlist?")
                .description(format!("Remove “{title}” from this playlist on Deezer?"))
                .ok_text("Remove")
                .on_ok(move |_, window, cx| {
                    owner
                        .update(cx, |app, cx| app.save_playlist(edit.clone(), window, cx))
                        .unwrap_or(false)
                })
        });
    }

    fn save_playlist(
        &mut self,
        edit: PlaylistEdit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.library.saving_playlist || self.library.loading_playlists {
            window.push_notification("Wait for the current playlist update to finish.", cx);
            return false;
        }
        let epoch = self.playback.queue.auth_epoch();
        let request = self.library_request.clone();
        let client = self.client.clone();
        let tx = self.tx.clone();
        self.library.saving_playlist = true;
        cx.background_executor()
            .spawn(async move {
                let result = client
                    .edit_playlist(edit, || request.current())
                    .map_err(|e| e.to_string());
                let _ = tx.unbounded_send(BackendEvent::PlaylistSaved { epoch, result });
            })
            .detach();
        cx.notify();
        true
    }

    pub(crate) fn playlist_saved(
        &mut self,
        result: Result<PlaylistSaved, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let saved = match result {
            Ok(saved) => saved,
            Err(error) => {
                window.push_notification(Notification::error(error), cx);
                return;
            }
        };
        let PlaylistSaved {
            summary,
            tracks,
            message,
        } = saved;
        let section = NavSection::Playlist(summary.id.clone(), summary.title.clone());
        if matches!(&self.library.active_section, NavSection::Playlist(id, _) if id == &summary.id)
        {
            self.library.active_section = section.clone();
            if let Some(info) = &mut self.library.collection {
                info.title = summary.title.clone();
            }
            if let Some(tracks) = &tracks {
                self.navigation.cancel();
                self.library.is_loading_tracks = false;
                self.set_tracklist(tracks.clone());
            }
        }
        for entry in self
            .library
            .nav_back
            .iter_mut()
            .chain(&mut self.library.nav_forward)
        {
            if matches!(&entry.section, NavSection::Playlist(id, _) if id == &summary.id) {
                entry.section = section.clone();
            }
        }
        if let Some(p) = self
            .library
            .playlists
            .iter_mut()
            .find(|p| p.id == summary.id)
        {
            *p = summary;
        } else {
            self.library.playlists.insert(0, summary);
        }
        if let Some(dir) = self
            .auth
            .session
            .as_ref()
            .and_then(|s| storage::account_dir(s.user_id))
        {
            let list = self.library.playlists.clone();
            let request = self.library_request.clone();
            cx.background_executor()
                .spawn(async move {
                    if request.save(&dir.join("playlists.json"), &list).is_err() {
                        tracing::warn!("playlist_cache_write_failed");
                    }
                    if let Some(tracks) = tracks
                        && let Some(path) = storage::page_path(&dir, &section)
                    {
                        storage::cache_page(&path, &tracks, &request);
                    }
                })
                .detach();
        }
        window.push_notification(Notification::success(message), cx);
    }
}
