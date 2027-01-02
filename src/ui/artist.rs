use super::{
    GUTTER, card_layout, chip, empty_state, explicit_mark, heading, heart_icon, like_color,
    loading, render_cover_art, render_round_avatar,
};
use crate::deezer::{
    ArtistAlbum, ArtistPage, ArtistPlaylist, ArtistSummary, HomeCard, HomeItemTarget,
};
use crate::{DeezerApp, NavSection, format};
use gpui_kit::assets::IconName as Glyph;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::ops::Range;

const OVERVIEW: usize = 0;
const TOP: usize = 1;
const DISCOGRAPHY: usize = 2;
const RELATED: usize = 3;
const PLAYLISTS: usize = 4;
const BIO: usize = 5;

fn release_card(a: &ArtistAlbum) -> HomeCard {
    HomeCard {
        title: a.title.clone(),
        subtitle: format::details([
            format::album_kind(a.record_type).into(),
            format::date(&a.release_date),
        ]),
        detail: format::details([
            a.artist.clone(),
            if a.nb_tracks > 0 {
                format::tracks(a.nb_tracks)
            } else {
                String::new()
            },
        ]),
        explicit: a.explicit,
        is_round: false,
        cover_key: a.cover_key.clone(),
        target: HomeItemTarget::Album {
            id: a.id,
            title: a.title.clone(),
            cover: a.cover_key.clone(),
        },
    }
}

fn playlist_card(p: &ArtistPlaylist) -> HomeCard {
    HomeCard {
        title: p.title.clone(),
        subtitle: if p.selected {
            "Artist's Pick".into()
        } else {
            p.creator.clone()
        },
        detail: format::details([
            p.nb_tracks.map(format::tracks).unwrap_or_default(),
            if p.nb_fan > 0 {
                format::fans(p.nb_fan)
            } else {
                String::new()
            },
        ]),
        is_round: false,
        explicit: false,
        cover_key: p.cover_key.clone(),
        target: HomeItemTarget::Playlist {
            id: p.id.clone(),
            title: p.title.clone(),
        },
    }
}

impl DeezerApp {
    pub(super) fn render_artist_view(&self, width: f32, cx: &Context<Self>) -> AnyElement {
        let NavSection::Artist(id, _) = self.library.active_section else {
            unreachable!()
        };
        let Some(page) = &self.library.artist_page else {
            return if self.library.is_loading_tracks {
                loading("Loading artist page…", cx)
            } else {
                empty_state(
                    Glyph::MicVocal,
                    "Artist unavailable",
                    "Try opening this page again.",
                    cx,
                )
            }
            .into_any_element();
        };
        let links = [
            ("Website", &page.website),
            ("X / Twitter", &page.twitter),
            ("Facebook", &page.facebook),
        ];
        let has_info = !page.bio.is_empty()
            || !page.status.is_empty()
            || !page.genres.is_empty()
            || links.iter().any(|(_, url)| !url.is_empty())
            || !page.photo_credit.is_empty();
        let tabs = [
            (OVERVIEW, "Overview", true),
            (TOP, "Tracks", !self.library.tracks.is_empty()),
            (DISCOGRAPHY, "Discography", !page.albums.is_empty()),
            (RELATED, "Similar", !page.related_artists.is_empty()),
            (PLAYLISTS, "Playlists", !page.playlists.is_empty()),
            (BIO, "About", has_info),
        ];
        let active = self.library.artist_tab;
        let header = self.artist_header(id, page, width, cx);
        let buttons = h_flex().flex_wrap().gap_2().items_center().children(
            tabs.into_iter()
                .filter(|(_, _, available)| *available)
                .map(|(i, title, _)| {
                    chip(("artist-tab", i), title, i == active).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.library.artist_tab = i;
                            this.page_scroll = UniformListScrollHandle::new();
                            cx.notify();
                        },
                    ))
                }),
        );
        // Keep header and tab bar in one shared shell across all tabs so switching tabs never shifts them.
        let mut shell = v_flex()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .gap_4()
            .px(px(GUTTER))
            .pt_2()
            .child(header.flex_shrink_0())
            .child(buttons.flex_shrink_0());
        if matches!(active, TOP | DISCOGRAPHY | PLAYLISTS) {
            return match active {
                TOP => shell.child(self.track_list(width, cx)).into_any_element(),
                DISCOGRAPHY => {
                    shell = shell.child(self.discography_filters(cx));
                    let count = self.library.artist_album_indices.len();
                    if count == 0 {
                        shell
                            .child(
                                div()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("No releases of this type yet."),
                            )
                            .into_any_element()
                    } else {
                        shell
                            .child(self.artist_virtual_grid(
                                "artist-discography",
                                width,
                                count,
                                true,
                                cx,
                            ))
                            .into_any_element()
                    }
                }
                PLAYLISTS => {
                    let count = page.playlists.len();
                    shell
                        .child(self.artist_virtual_grid(
                            "artist-playlists",
                            width,
                            count,
                            false,
                            cx,
                        ))
                        .into_any_element()
                }
                _ => unreachable!(),
            };
        }

        let mut content = v_flex().gap_5().pb_8();
        if active == OVERVIEW {
            let take = self.library.tracks.len().min(5);
            let latest = page.latest_release.as_ref();
            let side = width >= 790. && latest.is_some() && take >= 4;
            let tracks = v_flex()
                .flex_1()
                .min_w_0()
                .gap_2()
                .child(self.artist_heading(TOP, "Top Tracks", take < self.library.tracks.len(), cx))
                .children((0..take).map(|i| self.render_track_row(i, !side && width >= 780., cx)));
            if side {
                content = content.child(
                    h_flex()
                        .items_start()
                        .gap_7()
                        .child(tracks)
                        .when_some(latest, |row, a| row.child(self.latest_release(a, true, cx))),
                );
            } else {
                if take > 0 {
                    content = content.child(tracks.w_full().flex_none());
                }
                if let Some(a) = latest {
                    content = content.child(self.latest_release(a, false, cx));
                }
            }
        }
        let (cols, size, gap) = card_layout(width);
        let limit = if active == OVERVIEW { cols } else { usize::MAX };
        for (tab, label, available) in tabs.into_iter().skip(2).take(3) {
            if !available || (active != OVERVIEW && active != tab) {
                continue;
            }
            let count = match tab {
                DISCOGRAPHY => page.albums.len(),
                RELATED => page.related_artists.len(),
                _ => page.playlists.len(),
            };
            let mut section =
                v_flex()
                    .id(("artist-section", tab))
                    .w_full()
                    .gap_4()
                    .child(self.artist_heading(
                        tab,
                        if tab == RELATED {
                            "Similar Artists"
                        } else {
                            label
                        },
                        active == OVERVIEW && count > cols,
                        cx,
                    ));
            let cards: Vec<_> = match tab {
                DISCOGRAPHY => self
                    .library
                    .artist_album_indices
                    .iter()
                    .take(limit)
                    .filter_map(|&idx| page.albums.get(idx))
                    .map(release_card)
                    .collect(),
                RELATED => page
                    .related_artists
                    .iter()
                    .take(limit)
                    .map(|a| HomeCard {
                        title: a.name.clone(),
                        subtitle: if a.nb_fan > 0 {
                            format::fans(a.nb_fan)
                        } else {
                            String::new()
                        },
                        detail: if a.nb_album > 0 {
                            format::releases(a.nb_album)
                        } else {
                            String::new()
                        },
                        is_round: true,
                        explicit: false,
                        cover_key: a.cover_key.clone(),
                        target: HomeItemTarget::Artist {
                            id: a.id,
                            name: a.name.clone(),
                        },
                    })
                    .collect(),
                _ => page
                    .playlists
                    .iter()
                    .take(limit)
                    .map(playlist_card)
                    .collect(),
            };
            if cards.is_empty() {
                section = section.child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child("No releases of this type yet."),
                );
            } else {
                section =
                    section.child(
                        h_flex()
                            .w_full()
                            .flex_wrap()
                            .gap(px(gap))
                            .items_start()
                            .children(cards.into_iter().enumerate().map(|(i, card)| {
                                self.media_card(("artist-card", i), card, size, cx)
                            })),
                    );
            }
            content = content.child(section);
        }
        if matches!(active, BIO | OVERVIEW) && has_info {
            let t = cx.theme();
            let summary = active == OVERVIEW;
            let text = if summary && !page.bio_summary.is_empty() {
                &page.bio_summary
            } else {
                &page.bio
            };
            let mut about = v_flex()
                .gap_4()
                .w_full()
                .max_w(px(850.))
                .child(self.artist_heading(BIO, "About Artist", summary, cx))
                .child(
                    h_flex()
                        .items_center()
                        .gap_4()
                        .child(render_round_avatar(
                            self.cover(&page.cover_key, cx),
                            &page.name,
                            86.,
                        ))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_1()
                                .child(heading(page.name.clone(), 20.))
                                .when(!page.genres.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .text_sm()
                                            .text_color(t.primary)
                                            .child(page.genres.join("  ·  ")),
                                    )
                                })
                                .when(!page.status.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .text_sm()
                                            .text_color(t.muted_foreground)
                                            .child(page.status.clone()),
                                    )
                                }),
                        ),
                )
                .when(!text.is_empty(), |el| {
                    el.child(
                        div()
                            .text_color(t.foreground.opacity(0.87))
                            .line_height(px(26.))
                            .when(summary, |el| el.line_clamp(4))
                            .child(text.clone()),
                    )
                });
            if !summary {
                let mut sources = Vec::new();
                if !page.bio_source.is_empty() {
                    sources.push(format!("Biography: {}", page.bio_source));
                }
                if !page.photo_credit.is_empty() {
                    sources.push(format!("Photo: {}", page.photo_credit));
                }
                about =
                    about
                        .when(!sources.is_empty(), |el| {
                            el.child(
                                div()
                                    .text_xs()
                                    .text_color(t.muted_foreground)
                                    .child(format::details(sources)),
                            )
                        })
                        .child(h_flex().gap_2().flex_wrap().children(
                            links.into_iter().filter(|(_, url)| !url.is_empty()).map(
                                |(label, url)| {
                                    let url = url.clone();
                                    Button::new(label)
                                        .secondary()
                                        .small()
                                        .rounded_full()
                                        .icon(Glyph::ArrowUpRight)
                                        .tooltip(url.clone())
                                        .label(label)
                                        .on_click(move |_, _, cx| cx.open_url(&url))
                                },
                            ),
                        ));
            }
            content = content.child(about);
        }
        shell
            .child(self.scroll_page(("artist-tab-view", active), content))
            .into_any_element()
    }

    fn artist_header(&self, id: u64, page: &ArtistPage, width: f32, cx: &Context<Self>) -> Div {
        let heart_accent = like_color(cx);
        let t = cx.theme();
        let is_dark = t.mode.is_dark();
        let banner = self.cover(&page.banner_key, cx);
        let portrait = self.cover(&page.cover_key, cx);
        let avatar_px = if width < 790. { 128. } else { 164. };
        let mut stats = Vec::new();
        if page.nb_fan > 0 {
            stats.push(format::fans(page.nb_fan));
        }
        if page.nb_album > 0 {
            stats.push(format::releases(page.nb_album));
        }
        let size = if width < 790. || page.name.chars().count() > 18 {
            34.
        } else {
            48.
        };
        let is_liked = self.is_artist_liked(id);
        let summary = ArtistSummary {
            id,
            name: page.name.clone(),
            cover_key: page.cover_key.clone(),
            fans: page.nb_fan,
        };
        let radio = NavSection::ArtistRadio(id, page.name.clone(), page.cover_key.clone());
        let genres = page
            .genres
            .iter()
            .take(if width < 790. { 2 } else { 3 })
            .cloned()
            .collect::<Vec<_>>()
            .join(" · ");
        let card_bg = t.muted;

        h_flex()
            .relative()
            .w_full()
            .min_h(px(avatar_px + 48.))
            .rounded(px(22.))
            .bg(card_bg)
            .border_1()
            .border_color(t.border)
            .overflow_hidden()
            .items_center()
            .child(div().absolute().inset_0().bg(linear_gradient(
                120.,
                linear_color_stop(t.secondary, 0.),
                linear_color_stop(card_bg.opacity(0.0), 0.72),
            )))
            .children(banner.watch)
            .when_some(banner.path, |hero, path| {
                hero.child(
                    div()
                        .absolute()
                        .right_0()
                        .top_0()
                        .bottom_0()
                        .w(relative(0.55))
                        .opacity(if is_dark { 0.36 } else { 0.18 })
                        .child(
                            img(path)
                                .size_full()
                                .object_fit(ObjectFit::Cover)
                                .rounded_r(px(22.)),
                        )
                        .child(div().absolute().inset_0().bg(linear_gradient(
                            90.,
                            linear_color_stop(card_bg, 0.),
                            linear_color_stop(card_bg.opacity(0.0), 0.65),
                        ))),
                )
            })
            .child(
                h_flex()
                    .relative()
                    .w_full()
                    .px_7()
                    .py_6()
                    .gap_6()
                    .items_center()
                    .child(
                        div()
                            .p(px(3.))
                            .rounded_full()
                            .bg(t.border)
                            .flex_shrink_0()
                            .child(render_round_avatar(portrait, &page.name, avatar_px)),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .child(
                                h_flex().items_center().gap_2().child(
                                    div()
                                        .px_2p5()
                                        .py_0p5()
                                        .rounded_full()
                                        .bg(t.accent)
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.primary)
                                        .truncate()
                                        .child(format::details(["Artist".into(), genres])),
                                ),
                            )
                            .child(heading(page.name.clone(), size).font_weight(FontWeight::BLACK))
                            .when(!stats.is_empty(), |el| {
                                el.child(
                                    div()
                                        .text_sm()
                                        .text_color(t.muted_foreground)
                                        .truncate()
                                        .child(format::details(stats)),
                                )
                            })
                            .child(
                                h_flex()
                                    .pt_1p5()
                                    .gap_2p5()
                                    .items_center()
                                    .flex_wrap()
                                    .when(!self.library.tracks.is_empty(), |row| {
                                        row.child(self.listen_button(cx))
                                    })
                                    .when(page.radio, |row| {
                                        row.child(
                                            Button::new("artist-radio")
                                                .secondary()
                                                .rounded_full()
                                                .px_4()
                                                .h(px(38.))
                                                .icon(Glyph::Radio)
                                                .label("Radio")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.navigate_to(radio.clone());
                                                    cx.notify();
                                                })),
                                        )
                                    })
                                    .child(
                                        Button::new("artist-like")
                                            .secondary()
                                            .rounded_full()
                                            .px_4()
                                            .h(px(38.))
                                            .when(is_liked, |b| b.text_color(heart_accent))
                                            .icon(heart_icon(is_liked, 17.))
                                            .label(if is_liked {
                                                "Favorited"
                                            } else {
                                                "Add to favorites"
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.toggle_artist_like(summary.clone(), cx);
                                            })),
                                    ),
                            ),
                    ),
            )
    }

    fn artist_heading(
        &self,
        tab: usize,
        label: &'static str,
        more: bool,
        cx: &Context<Self>,
    ) -> Div {
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap_2()
            .child(heading(label, 22.))
            .when(more, |row| {
                row.child(
                    Button::new(("more", tab))
                        .ghost()
                        .small()
                        .text_color(cx.theme().primary)
                        .label(if tab == BIO { "Read" } else { "All" })
                        .icon(Glyph::ChevronRight)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.library.artist_tab = tab;
                            this.page_scroll = UniformListScrollHandle::new();
                            cx.notify();
                        })),
                )
            })
    }

    fn latest_release(&self, a: &ArtistAlbum, side: bool, cx: &Context<Self>) -> Div {
        let t = cx.theme();
        let card = release_card(a);
        let hover = t.list_hover;
        v_flex()
            .gap_3()
            .when(side, |el| el.w(px(294.)).flex_shrink_0())
            .child(heading("Latest Release", 22.))
            .child(
                h_flex()
                    .id("latest")
                    .w_full()
                    .items_center()
                    .gap_4()
                    .rounded(px(16.))
                    .p_4()
                    .when(side, |el| el.flex_col().h(px(302.)).justify_center())
                    .bg(t.muted)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_home_target(&card.target, cx);
                        cx.notify();
                    }))
                    .child(render_cover_art(
                        self.cover(&a.cover_key, cx),
                        if side { 198. } else { 88. },
                        12.,
                        cx,
                    ))
                    .child(
                        v_flex()
                            .max_w_full()
                            .min_w_0()
                            .gap_1()
                            .when(side, |el| el.items_center())
                            .child(
                                h_flex()
                                    .max_w_full()
                                    .items_center()
                                    .gap_2()
                                    .child(heading(card.title, 18.))
                                    .when(a.explicit, |el| el.child(explicit_mark(cx))),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(t.muted_foreground)
                                    .truncate()
                                    .child(card.subtitle),
                            ),
                    ),
            )
    }

    fn discography_filters(&self, cx: &Context<Self>) -> Div {
        h_flex()
            .gap_2()
            .flex_wrap()
            .items_center()
            .children(
                [
                    "All",
                    "Albums",
                    "Singles & EP",
                    "Compilations",
                    "Featured on",
                ]
                .into_iter()
                .enumerate()
                .filter(|(i, _)| {
                    *i != 4
                        || self
                            .library
                            .artist_page
                            .as_ref()
                            .is_some_and(|p| p.albums.iter().any(|a| a.is_featured))
                })
                .map(|(i, label)| {
                    chip(("albums", i), label, self.library.artist_album_filter == i).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.library.artist_album_filter = i;
                            this.page_scroll = UniformListScrollHandle::new();
                            this.refresh_artist_albums();
                            cx.notify();
                        }),
                    )
                }),
            )
            .child(
                Button::new("album-sort")
                    .ghost()
                    .small()
                    .icon(Glyph::ArrowUpDown)
                    .label(if self.library.artist_album_sort_newest {
                        "Newest first"
                    } else {
                        "Most popular"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.library.artist_album_sort_newest =
                            !this.library.artist_album_sort_newest;
                        this.refresh_artist_albums();
                        cx.notify();
                    })),
            )
    }

    fn artist_virtual_grid(
        &self,
        id: &'static str,
        width: f32,
        count: usize,
        is_albums: bool,
        cx: &Context<Self>,
    ) -> Div {
        let (cols, card_w, gap) = card_layout(width);
        let grid = uniform_list(
            id,
            count.div_ceil(cols),
            cx.processor(move |this, rows: Range<usize>, _, cx| {
                rows.map(|row| {
                    let start = row * cols;
                    h_flex()
                        .w_full()
                        .h(px(card_w + 102.))
                        .items_start()
                        .gap(px(gap))
                        .children((start..(start + cols).min(count)).filter_map(|i| {
                            let page = this.library.artist_page.as_ref()?;
                            let card = if is_albums {
                                let idx = *this.library.artist_album_indices.get(i)?;
                                release_card(page.albums.get(idx)?)
                            } else {
                                playlist_card(page.playlists.get(i)?)
                            };
                            Some(this.media_card(("artist-vcard", i), card, card_w, cx))
                        }))
                })
                .collect()
            }),
        );
        div()
            .flex_1()
            .min_h_0()
            .pb_4()
            .child(grid.track_scroll(&self.page_scroll).size_full())
    }
}
