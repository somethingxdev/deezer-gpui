use super::{
    GUTTER, SVG_DEEZER_HEART_SOLID, SVG_MEDIA_PAUSE, SVG_MEDIA_PLAY, TrackRowCols, empty_state,
    explicit_mark, heading, heart_icon, like_color, loading, media_icon, render_cover_art,
};
use crate::deezer::{AlbumSummary, PlaylistSummary, Track};
use crate::{DeezerApp, NavSection, format};
use gpui_kit::assets::IconName as Glyph;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _,
    avatar::Avatar,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::Input,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::ops::Range;
use std::sync::Arc;

fn duration(seconds: u64) -> String {
    match seconds {
        0 => String::new(),
        1..60 => format!("{seconds} s"),
        60..3600 => format!("{} min", seconds / 60),
        _ if seconds % 3600 < 60 => format!("{} h", seconds / 3600),
        _ => format!("{} h {} min", seconds / 3600, seconds % 3600 / 60),
    }
}

enum CollectionLike {
    Playlist {
        summary: PlaylistSummary,
        liked: bool,
        owned: bool,
    },
    Album {
        summary: AlbumSummary,
        liked: bool,
    },
}

fn contains_case_insensitive(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if needle_lower.is_ascii() && haystack.is_ascii() {
        let nb = needle_lower.as_bytes();
        return haystack
            .as_bytes()
            .windows(nb.len())
            .any(|w| w.eq_ignore_ascii_case(nb));
    }
    haystack.to_lowercase().contains(needle_lower)
}

fn filter_track_indices(tracks: &[Track], needle: &str) -> Option<Arc<Vec<usize>>> {
    (!needle.is_empty()).then(|| {
        Arc::new(
            tracks
                .iter()
                .enumerate()
                .filter_map(|(i, tr)| {
                    (contains_case_insensitive(&tr.title, needle)
                        || contains_case_insensitive(&tr.artist, needle)
                        || contains_case_insensitive(&tr.album, needle))
                    .then_some(i)
                })
                .collect(),
        )
    })
}

impl DeezerApp {
    pub(crate) fn refresh_track_filter(&mut self) {
        self.library.filtered_tracks = filter_track_indices(
            &self.library.tracks,
            &self.library.track_filter.trim().to_lowercase(),
        );
    }

    pub(super) fn render_tracklist_view(
        &self,
        width: f32,
        short: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let info = self.library.collection.as_deref();
        let first = self.library.tracks.first();
        let mut cover = first.map_or("", |t| &t.cover_id);
        let mut creator = "";
        let mut artist_id = None;
        let is_playlist = matches!(self.library.active_section, NavSection::Playlist(..));
        let (kind, fallback_title) = match &self.library.active_section {
            NavSection::Loved => ("Library", "Favorite Tracks"),
            NavSection::History => ("Deezer", "Listening history"),
            NavSection::Playlist(id, title) => {
                if let Some(p) = self.library.playlists.iter().find(|p| &p.id == id) {
                    if !p.cover_key.is_empty() {
                        cover = &p.cover_key;
                    }
                    creator = &p.creator;
                }
                ("Playlist", title.as_str())
            }
            NavSection::Album(_, title, key) => {
                if !key.is_empty() {
                    cover = key;
                }
                if let Some(track) = first {
                    creator = &track.artist;
                    artist_id = track.artist_id;
                }
                (
                    info.and_then(|m| m.record_type)
                        .map(format::album_kind)
                        .unwrap_or("Album"),
                    title.as_str(),
                )
            }
            NavSection::SmartTracklist(_, title) => ("Mix", title.as_str()),
            NavSection::Radio(_, title) => ("Radio", title.as_str()),
            NavSection::ArtistRadio(_, title, key) => {
                cover = key;
                ("Artist Radio", title.as_str())
            }
            NavSection::TrackRadio(_, title, key) => {
                if !key.is_empty() {
                    cover = key;
                }
                ("Track Radio", title.as_str())
            }
            NavSection::Flow(_, title) => ("Personal Mix", title.as_str()),
            _ => unreachable!(),
        };
        let mut kind_line = vec![kind.to_owned()];
        if let Some(meta) = info {
            if !meta.cover_key.is_empty() {
                cover = &meta.cover_key;
            }
            if !meta.creator.is_empty() {
                creator = &meta.creator;
                artist_id = meta.artist_id;
            }
            if !is_playlist {
                kind_line.push(format::date(&meta.release_date));
                kind_line.push(meta.genres.join(", "));
            }
        }
        let title = info
            .map(|m| m.title.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback_title)
            .to_owned();
        let cover_owned = cover.to_owned();
        let creator_owned = creator.to_owned();
        let busy = self.library.is_loading_tracks;
        let count = self.library.tracks.len();
        let stats = if busy && count == 0 {
            "Loading…".into()
        } else {
            format::details([
                format::tracks(count as u64),
                if self.library.active_section == NavSection::History {
                    "Most recent first".into()
                } else {
                    duration(self.library.tracklist_seconds)
                },
                info.filter(|m| m.fans > 0)
                    .map(|m| format::fans(m.fans))
                    .unwrap_or_default(),
            ])
        };
        let updated_line = info
            .and_then(|m| {
                let d = format::date(&m.mod_date);
                (!d.is_empty() && is_playlist).then(|| format!("Updated: {d}"))
            })
            .unwrap_or_default();

        let like_target = match &self.library.active_section {
            NavSection::Playlist(id, _) => Some(CollectionLike::Playlist {
                summary: PlaylistSummary {
                    id: id.clone(),
                    title: title.clone(),
                    track_count: count as u64,
                    cover_key: cover_owned.clone(),
                    creator: creator_owned.clone(),
                    creator_id: None,
                    collaborative: false,
                },
                liked: self.is_playlist_liked(id),
                owned: self.is_playlist_owned(id),
            }),
            NavSection::Album(id, _, _) => Some(CollectionLike::Album {
                summary: AlbumSummary {
                    id: *id,
                    title: title.clone(),
                    artist: creator_owned.clone(),
                    cover_key: cover_owned.clone(),
                    year: info
                        .map(|m| format::date(&m.release_date))
                        .unwrap_or_default(),
                    explicit: info.is_some_and(|m| m.explicit),
                },
                liked: self.is_album_liked(*id),
            }),
            _ => None,
        };

        let size = if short {
            136.
        } else if width < 820. {
            176.
        } else {
            216.
        };
        let heart_accent = like_color(cx);
        let t = cx.theme();
        let is_dark = t.mode.is_dark();
        let primary = t.primary;
        let muted_fg = t.muted_foreground;
        let border = t.border;
        let muted_bg = t.muted;
        let bg = t.background;
        let has_info = info.is_some();
        let description = info
            .map(|m| m.description.trim().to_owned())
            .filter(|s| !s.is_empty() && !short);
        let is_explicit = info.is_some_and(|m| m.explicit);

        let art = match self.library.active_section {
            NavSection::Loved => div()
                .size(px(size))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(16.))
                .bg(bg)
                .border_1()
                .border_color(border)
                .child(
                    Icon::default()
                        .data(SVG_DEEZER_HEART_SOLID)
                        .w(px(size * 0.84))
                        .h(px(size * 0.84))
                        .text_color(primary),
                )
                .into_any_element(),
            _ => render_cover_art(self.cover(&cover_owned, cx), size, 16., cx).into_any_element(),
        };

        let title_size = if short {
            26.
        } else if width < 820. || title.chars().count() > 26 {
            34.
        } else {
            44.
        };

        let active_queue = Arc::ptr_eq(self.playback.queue.tracks(), &self.library.tracks)
            && self.playback.snap.current_track.is_some();
        let is_playing =
            active_queue && (self.playback.snap.is_playing || self.playback.flow_refill.waiting);

        let filtered_indices = self.library.filtered_tracks.clone();
        let first_playable = filtered_indices
            .as_ref()
            .and_then(|ixs| ixs.first().copied())
            .unwrap_or(0);

        let controls = (count > 0 || has_info || like_target.is_some()).then(|| {
            h_flex()
                .w_full()
                .pt(px(if short { 4. } else { 8. }))
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap_3()
                .child(
                    h_flex()
                        .items_center()
                        .gap_2p5()
                        .when(count > 0, |bar| {
                            bar.child(
                                Button::new("collection-play")
                                    .primary()
                                    .rounded_full()
                                    .h(px(42.))
                                    .px_5()
                                    .disabled(
                                        filtered_indices.as_ref().is_some_and(|ixs| ixs.is_empty()),
                                    )
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap_2()
                                            .child(media_icon(
                                                if is_playing {
                                                    SVG_MEDIA_PAUSE
                                                } else {
                                                    SVG_MEDIA_PLAY
                                                },
                                                18.,
                                            ))
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .child(if is_playing {
                                                        "Pause"
                                                    } else if active_queue {
                                                        "Resume"
                                                    } else {
                                                        "Listen"
                                                    }),
                                            ),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if active_queue {
                                            this.play_or_toggle(true);
                                        } else {
                                            this.play_from_visible(first_playable);
                                        }
                                        cx.notify();
                                    })),
                            )
                        })
                        .when(count > 1, |bar| {
                            bar.child(
                                Button::new("collection-shuffle")
                                    .secondary()
                                    .rounded_full()
                                    .h(px(42.))
                                    .px_4()
                                    .disabled(
                                        filtered_indices.as_ref().is_some_and(|ixs| ixs.is_empty()),
                                    )
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap_2()
                                            .child(Icon::new(Glyph::Shuffle).with_size(px(17.)))
                                            .when(width >= 760., |row| {
                                                row.child(
                                                    div()
                                                        .text_sm()
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .child("Shuffle"),
                                                )
                                            }),
                                    )
                                    .accessibility_label("Shuffle play")
                                    .tooltip("Shuffle play")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let pick = if let Some(ixs) = &this.library.filtered_tracks
                                        {
                                            if ixs.is_empty() {
                                                return;
                                            }
                                            ixs[fastrand::usize(..ixs.len())]
                                        } else {
                                            fastrand::usize(..this.library.tracks.len())
                                        };
                                        this.play_from_visible(pick);
                                        if this.playback.queue.order().is_none() {
                                            this.toggle_shuffle();
                                        }
                                        cx.notify();
                                    })),
                            )
                        })
                        .when_some(like_target, |bar, target| match target {
                            CollectionLike::Playlist {
                                summary,
                                liked,
                                owned,
                            } => {
                                if owned
                                    && self.auth.session.as_ref().is_some_and(|user| {
                                        summary.id != user.loved_playlist_id && user.user_id != 0
                                    })
                                {
                                    return bar.child(
                                        Button::new("rename-playlist")
                                            .secondary()
                                            .rounded_full()
                                            .icon(Glyph::Pencil)
                                            .tooltip("Rename playlist")
                                            .accessibility_label("Rename playlist")
                                            .disabled(
                                                self.library.saving_playlist
                                                    || self.library.loading_playlists,
                                            )
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.playlist_name(
                                                    Some((
                                                        summary.id.clone(),
                                                        summary.title.clone(),
                                                    )),
                                                    None,
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    );
                                }
                                let tip = if owned {
                                    "Your playlist"
                                } else if liked {
                                    "Remove playlist from favorites"
                                } else {
                                    "Add playlist to favorites"
                                };
                                bar.child(
                                    Button::new("like-playlist")
                                        .secondary()
                                        .rounded_full()
                                        .p_0()
                                        .w(px(42.))
                                        .h(px(42.))
                                        .disabled(owned)
                                        .when(liked || owned, |b| b.text_color(heart_accent))
                                        .child(heart_icon(liked || owned, 19.))
                                        .accessibility_label(tip)
                                        .tooltip(tip)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.toggle_playlist_like(summary.clone(), cx);
                                        })),
                                )
                            }
                            CollectionLike::Album { summary, liked } => {
                                let tip = if liked {
                                    "Remove album from favorites"
                                } else {
                                    "Add album to favorites"
                                };
                                bar.child(
                                    Button::new("like-album")
                                        .secondary()
                                        .rounded_full()
                                        .p_0()
                                        .w(px(42.))
                                        .h(px(42.))
                                        .when(liked, |b| b.text_color(heart_accent))
                                        .child(heart_icon(liked, 19.))
                                        .accessibility_label(tip)
                                        .tooltip(tip)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.toggle_album_like(summary.clone(), cx);
                                        })),
                                )
                            }
                        })
                        .when(has_info, |bar| {
                            bar.child(
                                Button::new("collection-info")
                                    .secondary()
                                    .rounded_full()
                                    .p_0()
                                    .w(px(42.))
                                    .h(px(42.))
                                    .child(Icon::new(Glyph::Info).with_size(px(18.)))
                                    .accessibility_label("Details")
                                    .tooltip("Details")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.show_collection(window, cx)
                                    })),
                            )
                        }),
                )
                .when(count > 0, |bar| {
                    bar.child(
                        h_flex()
                            .w(px(if width < 680. { 186. } else { 248. }))
                            .h(px(40.))
                            .items_center()
                            .gap_2()
                            .px_3p5()
                            .rounded_full()
                            .bg(if is_dark {
                                black().opacity(0.28)
                            } else {
                                bg.opacity(0.85)
                            })
                            .border_1()
                            .border_color(if is_dark {
                                white().opacity(0.10)
                            } else {
                                border
                            })
                            .child(
                                Icon::new(Glyph::Search)
                                    .with_size(px(16.))
                                    .text_color(muted_fg),
                            )
                            .child(
                                div().flex_1().min_w_0().child(
                                    Input::new(&self.track_filter_input)
                                        .appearance(false)
                                        .small()
                                        .aria_label("Search tracks")
                                        .cleanable(true),
                                ),
                            ),
                    )
                })
        });

        let hero_bg = linear_gradient(
            118.,
            linear_color_stop(t.secondary, 0.),
            linear_color_stop(muted_bg, 0.72),
        );

        let header = div()
            .flex_shrink_0()
            .w_full()
            .mt(px(if short { 2. } else { 6. }))
            .mb(px(if short { 8. } else { 16. }))
            .p(px(if short { 14. } else { 24. }))
            .rounded(px(20.))
            .bg(hero_bg)
            .border_1()
            .border_color(if is_dark {
                white().opacity(0.07)
            } else {
                border
            })
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(if short { 16. } else { 26. }))
                    .child(art)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(if short { 4. } else { 7. }))
                            .when(!is_playlist, |col| {
                                col.child(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .text_color(primary)
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(div().truncate().child(format::details(kind_line)))
                                        .when(is_explicit, |el| el.child(explicit_mark(cx))),
                                )
                            })
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .items_center()
                                    .gap_2p5()
                                    .child(
                                        heading(title.clone(), title_size)
                                            .font_weight(FontWeight::BLACK),
                                    )
                                    .when(is_playlist && is_explicit, |el| {
                                        el.child(explicit_mark(cx))
                                    }),
                            )
                            .when(!creator_owned.is_empty(), |col| {
                                let creator_for_nav = creator_owned.clone();
                                col.child(
                                    h_flex()
                                        .items_center()
                                        .gap_2()
                                        .min_w_0()
                                        .text_sm()
                                        .child(
                                            Avatar::new()
                                                .name(creator_owned.clone())
                                                .with_size(px(22.)),
                                        )
                                        .child(
                                            div()
                                                .id("collection-creator")
                                                .truncate()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(creator_owned.clone())
                                                .when_some(artist_id, |el, id| {
                                                    el.cursor_pointer()
                                                        .hover(move |s| {
                                                            s.underline().text_color(primary)
                                                        })
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.navigate_to(
                                                                    NavSection::Artist(
                                                                        id,
                                                                        creator_for_nav.clone(),
                                                                    ),
                                                                );
                                                                cx.notify();
                                                            },
                                                        ))
                                                }),
                                        ),
                                )
                            })
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_2()
                                    .text_sm()
                                    .text_color(muted_fg)
                                    .child(div().truncate().child(stats))
                                    .when(!updated_line.is_empty() && !short, |el| {
                                        el.child("·").child(
                                            div()
                                                .text_xs()
                                                .text_color(muted_fg.opacity(0.85))
                                                .truncate()
                                                .child(updated_line),
                                        )
                                    }),
                            )
                            .when_some(description, |el, desc| {
                                el.child(
                                    div()
                                        .max_w(px(680.))
                                        .text_sm()
                                        .line_height(px(20.))
                                        .text_color(muted_fg)
                                        .line_clamp(2)
                                        .child(desc),
                                )
                            })
                            .children(controls),
                    ),
            );

        let table = (count > 0).then(|| {
            if let Some(ref indices) = filtered_indices
                && indices.is_empty()
            {
                return empty_state(
                    Glyph::SearchX,
                    "No tracks found",
                    "Try changing your filter query.",
                    cx,
                );
            }
            self.track_list_filtered(width, filtered_indices, cx)
        });

        v_flex()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .px(px(GUTTER))
            .child(header)
            .when(busy && count == 0, |el| {
                el.child(loading("Loading tracks…", cx))
            })
            .when(
                !busy && count == 0 && self.library.status_error.is_none(),
                |el| {
                    el.child(empty_state(
                        Glyph::Music,
                        "No tracks here yet",
                        if self.library.active_section == NavSection::History {
                            "Deezer hasn’t returned any recently played tracks."
                        } else if is_playlist {
                            "Use Add to playlist in a track’s menu to add music."
                        } else {
                            "Heart your favorite tracks and they will appear in your library."
                        },
                        cx,
                    ))
                },
            )
            .children(table)
    }

    pub(super) fn track_list(&self, width: f32, cx: &Context<Self>) -> Div {
        self.track_list_filtered(width, None, cx)
    }

    fn track_list_filtered(
        &self,
        width: f32,
        filtered: Option<Arc<Vec<usize>>>,
        cx: &Context<Self>,
    ) -> Div {
        let album_page = matches!(self.library.active_section, NavSection::Album(..));
        let sample = self.library.tracks.iter().take(24);
        let has_added = sample.clone().any(|t| !t.added_at.is_empty());
        let has_pop = sample.into_iter().any(|t| t.rank > 0);
        let cols = TrackRowCols {
            separate_artist: width >= 780. && !album_page,
            show_album: width >= 680. && !album_page,
            show_added: width >= 960.
                && has_added
                && self.library.active_section != NavSection::History,
            show_popularity: width >= 1040. && has_pop,
        };
        let row_count = filtered
            .as_ref()
            .map_or(self.library.tracks.len(), |ixs| ixs.len());
        let t = cx.theme();
        let header = h_flex()
            .w_full()
            .h(px(36.))
            .gap_3()
            .px_2p5()
            .items_center()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t.muted_foreground)
            .border_b_1()
            .border_color(t.border)
            .flex_shrink_0()
            .child(div().w(px(26.)).text_center().child("#"))
            .child(div().flex_1().child("TRACK"))
            .child(div().w(px(30.)))
            .when(cols.separate_artist, |row| {
                row.child(div().w(relative(0.19)).child("ARTIST"))
            })
            .when(cols.show_album, |row| {
                row.child(
                    div()
                        .w(relative(if cols.separate_artist { 0.21 } else { 0.28 }))
                        .child("ALBUM"),
                )
            })
            .when(cols.show_added, |row| {
                row.child(div().w(px(86.)).child("ADDED"))
            })
            .child(
                div()
                    .w(px(48.))
                    .flex()
                    .justify_end()
                    .child(Icon::new(Glyph::Clock).xsmall()),
            )
            .when(cols.show_popularity, |row| {
                row.child(div().w(px(36.)).text_right().child("POP."))
            })
            .child(div().w(px(28.)));

        let list = uniform_list(
            "track-list",
            row_count,
            cx.processor(move |this, range: Range<usize>, _, cx| {
                if let Some(ref indices) = filtered {
                    range
                        .filter_map(|pos| {
                            let source_ix = *indices.get(pos)?;
                            if !album_page
                                && let Some(tr) = this.library.tracks.get(source_ix)
                                && !tr.cover_id.is_empty()
                            {
                                this.ensure_cover_key(&format!("thumb/{}", tr.cover_id));
                            }
                            Some(this.render_track_row_cols(source_ix, cols, cx))
                        })
                        .collect()
                } else {
                    if !album_page {
                        this.ensure_covers_for_range(&range);
                    }
                    range
                        .map(|ix| this.render_track_row_cols(ix, cols, cx))
                        .collect()
                }
            }),
        );

        v_flex()
            .flex_1()
            .min_h_0()
            .gap_1()
            .pb_2()
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(list.track_scroll(&self.page_scroll).size_full()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{duration, filter_track_indices};
    use crate::deezer::Track;

    #[test]
    fn collection_duration_uses_hours_and_omits_unknown_totals() {
        assert_eq!(duration(0), "");
        assert_eq!(duration(34), "34 s");
        assert_eq!(duration(3600), "1 h");
        assert_eq!(duration(3700), "1 h 1 min");
    }

    #[test]
    fn track_filter_matches_title_artist_and_album_case_insensitively() {
        let track = |id: &str, title: &str, artist: &str, album: &str| Track {
            id: id.into(),
            title: title.into(),
            artist: artist.into(),
            artist_id: None,
            album: album.into(),
            album_id: None,
            cover_id: String::new(),
            duration_secs: 180,
            explicit: false,
            added_at: Default::default(),
            rank: 0,
            track_token: String::new(),
            fallback_id: None,
            preview_url: None,
        };
        let tracks = vec![
            track("1", "Группа крови", "Кино", "Группа крови"),
            track("2", "Runaway", "AURORA", "All My Demons"),
        ];
        assert!(filter_track_indices(&tracks, "").is_none());
        assert_eq!(
            filter_track_indices(&tracks, "кино").as_deref(),
            Some(&vec![0])
        );
        assert_eq!(
            filter_track_indices(&tracks, "demons").as_deref(),
            Some(&vec![1])
        );
        assert_eq!(
            filter_track_indices(&tracks, "missing").as_deref(),
            Some(&Vec::new())
        );
    }
}
