use super::{
    GUTTER, card_layout, chip, empty_state, heading, loading, render_cover_art, render_round_avatar,
};
use crate::deezer::{SearchKind, SearchResults};
use crate::{DeezerApp, NavSection};
use gpui_kit::assets::IconName as Glyph;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use SearchKind::{Albums, All, Artists, Playlists, Tracks};

const TABS: [(SearchKind, &str); 5] = [
    (All, "All"),
    (Tracks, "Tracks"),
    (Artists, "Artists"),
    (Albums, "Albums"),
    (Playlists, "Playlists"),
];

fn best_match(results: &SearchResults) -> Option<SearchKind> {
    if results.top.is_some() {
        return results.top;
    }
    let query = results.query.to_lowercase();
    [Artists, Tracks, Albums, Playlists]
        .into_iter()
        .filter_map(|kind| {
            let title: &str = if kind == Tracks {
                results.tracks.first()?.title.as_ref()
            } else {
                results.cards(kind).first()?.title.as_str()
            };
            let name = title.to_lowercase();
            let score = if name == query {
                0
            } else if name.starts_with(&query) {
                1
            } else if kind == Tracks {
                2
            } else {
                3
            };
            Some((score, kind))
        })
        .min_by_key(|(score, _)| *score)
        .map(|(_, kind)| kind)
}

impl DeezerApp {
    pub(crate) fn submit_search(
        &mut self,
        selected: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query = self.search_input.read(cx).value().trim().to_owned();
        if query.is_empty() {
            return;
        }
        let suggestions = &self.library.suggestions;
        if let Some(i) = selected {
            if suggestions.query != query {
                return;
            }
            let Some(track) = suggestions.tracks.get(i).cloned() else {
                return;
            };
            self.play_suggestion(track);
        } else {
            self.navigate_to(NavSection::Search(query, All));
        }
        self.library.suggestions.reset("");
        window.blur(cx);
        cx.notify();
    }

    pub(super) fn render_suggestions(&self, cx: &Context<Self>) -> Div {
        let state = &self.library.suggestions;
        let theme = cx.theme();
        let hover = theme.list_hover;
        let muted = theme.muted_foreground;
        let primary = theme.primary;
        let mut menu = v_flex()
            .absolute()
            .top(px(46.))
            .left_0()
            .w_full()
            .occlude()
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .border_1()
            .border_color(theme.border)
            .rounded(px(14.))
            .shadow_lg()
            .p_1p5()
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
            });
        if state.tracks.is_empty() {
            let label = if state.loading {
                "Searching Deezer…"
            } else if state.failed {
                "Track suggestions unavailable"
            } else {
                "No matching tracks"
            };
            menu = menu.child(div().p_3().text_sm().text_color(muted).child(label));
        }
        for (i, track) in state.tracks.iter().enumerate() {
            let selected = state.selected == Some(i);
            menu = menu.child(
                h_flex()
                    .id(("suggestion", i))
                    .items_center()
                    .gap_3()
                    .h(px(56.))
                    .px_2()
                    .rounded(px(9.))
                    .cursor_pointer()
                    .aria_label(format!("Play {} by {}", track.title, track.artist))
                    .when(selected, |row| {
                        row.bg(theme.list_active).text_color(primary)
                    })
                    .hover(move |row| row.bg(hover))
                    .on_click(cx.listener(move |this, _, w, cx| this.submit_search(Some(i), w, cx)))
                    .child(render_cover_art(
                        self.thumbnail(&track.cover_id, cx),
                        40.,
                        6.,
                        cx,
                    ))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(track.title.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .text_color(muted)
                                    .child(track.artist.clone()),
                            ),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child(super::format_mm_ss(track.duration_secs)),
                    )
                    .child(Icon::new(Glyph::Play).small()),
            );
        }
        menu.child(
            h_flex()
                .id("all-search-results")
                .items_center()
                .gap_3()
                .px_3()
                .h(px(40.))
                .rounded(px(9.))
                .cursor_pointer()
                .text_sm()
                .hover(move |row| row.bg(hover))
                .on_click(cx.listener(|this, _, w, cx| this.submit_search(None, w, cx)))
                .child(Icon::new(Glyph::Search).small())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(format!("All results for “{}”", state.query)),
                )
                .child(Icon::new(Glyph::CornerDownLeft).small().text_color(muted)),
        )
    }

    pub(super) fn render_search(
        &self,
        query: String,
        kind: SearchKind,
        width: f32,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let results = &self.library.search;
        let count = match kind {
            All => usize::from(best_match(results).is_some()),
            Tracks => self.library.tracks.len(),
            _ => results.cards(kind).len(),
        };
        let failed = results.failed.contains(&kind)
            || (self.library.status_error.is_some() && results.query != query);
        let busy = self.library.is_loading_tracks;
        let mut panel = v_flex()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .px(px(GUTTER))
            .pt_2()
            .gap_4()
            .child(
                h_flex()
                    .items_center()
                    .gap_3()
                    .child(heading(format!("Search: {query}"), 30.))
                    .when(kind != All && count > 0, |row| {
                        row.child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(format!(
                                    "{count}{}",
                                    if results.more.contains(&kind) {
                                        "+"
                                    } else {
                                        ""
                                    }
                                )),
                        )
                    }),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .flex_wrap()
                    .children(TABS.into_iter().enumerate().map(|(i, (key, label))| {
                        let query = query.clone();
                        chip(("search-tab", i), label, kind == key).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.navigate_to(NavSection::Search(query.clone(), key));
                                cx.notify();
                            },
                        ))
                    }))
                    .when(results.more.contains(&kind) || failed, |row| {
                        row.child(
                            Button::new("expand-search")
                                .ghost()
                                .small()
                                .text_color(cx.theme().primary)
                                .label(if failed { "Retry" } else { "Load all" })
                                .loading(busy)
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.expand_search();
                                    cx.notify();
                                })),
                        )
                    }),
            );
        if count == 0 {
            if busy {
                return panel.child(loading("Searching Deezer…", cx));
            }
            if failed || (kind == All && !results.failed.is_empty()) {
                return panel.child(empty_state(
                    Glyph::SearchX,
                    "Section unavailable",
                    "Try again or select another category.",
                    cx,
                ));
            }
            if self.library.status_error.is_some() {
                return panel;
            }
            return panel.child(empty_state(
                Glyph::SearchX,
                "Nothing found",
                "Check your spelling or try another query.",
                cx,
            ));
        }
        if kind == All && !results.failed.is_empty() {
            let names = TABS
                .iter()
                .filter(|(k, _)| results.failed.contains(k))
                .map(|(_, s)| *s)
                .collect::<Vec<_>>()
                .join(", ");
            panel = panel.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!(
                        "Failed to load sections: {names}. Open a tab to retry."
                    )),
            );
        }
        match kind {
            All => panel.child(self.search_overview(width, cx)),
            Tracks => panel.child(self.track_list(width, cx)),
            _ => panel.child(self.card_grid(width, count, cx)),
        }
    }

    fn search_heading(&self, kind: SearchKind, label: &'static str, cx: &Context<Self>) -> Div {
        let query = self.library.search.query.clone();
        h_flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(heading(label, 22.))
            .child(
                Button::new(("open-results", kind as usize))
                    .ghost()
                    .small()
                    .text_color(cx.theme().primary)
                    .label("All")
                    .icon(Glyph::ChevronRight)
                    .accessibility_label(format!("All: {label}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.navigate_to(NavSection::Search(query.clone(), kind));
                        cx.notify();
                    })),
            )
    }

    fn search_overview(&self, width: f32, cx: &Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        let (cols, size, gap) = card_layout(width);
        let mut body = v_flex().gap_7().pt_2().pb_8();
        let tracks = &self.library.search.tracks;
        let row_limit = tracks.len().min(self.library.tracks.len());
        if row_limit > 0 {
            let feature =
                best_match(&self.library.search).filter(|k| *k != Tracks || row_limit > 1);
            let show_card = feature.is_some() && width >= 590.;
            let start = usize::from(show_card && feature == Some(Tracks));
            let rows = v_flex()
                .flex_1()
                .min_w_0()
                .gap_2()
                .child(self.search_heading(Tracks, "Tracks", cx))
                .children(
                    (start..row_limit.min(start + 4))
                        .map(|i| self.render_track_row(i, !show_card && width >= 800., cx)),
                );
            let top = h_flex()
                .items_start()
                .gap_6()
                .w_full()
                .when_some(feature.filter(|_| show_card), |el, best| {
                    let (title, subtitle, key, round, target) = if best == Tracks {
                        let track = &tracks[0];
                        (
                            track.title.to_string(),
                            format!("Track  ·  {}", track.artist),
                            &track.cover_id,
                            false,
                            None,
                        )
                    } else {
                        let card = &self.library.search.cards(best)[0];
                        let label = match best {
                            Artists => "Artist",
                            Albums => "Album",
                            _ => "Playlist",
                        };
                        let sub = if card.subtitle != label && width >= 940. {
                            crate::format::details([label.to_owned(), card.subtitle.clone()])
                        } else {
                            label.to_owned()
                        };
                        (
                            card.title.clone(),
                            sub,
                            &card.cover_key,
                            card.is_round,
                            Some(card.target.clone()),
                        )
                    };
                    let cover = self.cover(key, cx);
                    let art = if round {
                        render_round_avatar(cover, &title, 122.).into_any_element()
                    } else {
                        render_cover_art(cover, 122., 12., cx).into_any_element()
                    };
                    let hover = t.primary;
                    el.child(
                        v_flex()
                            .w(px((width * 0.34).clamp(225., 420.)))
                            .gap_3()
                            .child(heading("Top Result", if width < 720. { 18. } else { 21. }))
                            .child(
                                v_flex()
                                    .id("best")
                                    .w_full()
                                    .h(px(252.))
                                    .p_5()
                                    .rounded(px(18.))
                                    .gap_2()
                                    .justify_center()
                                    .items_start()
                                    .cursor_pointer()
                                    .bg(linear_gradient(
                                        125.,
                                        linear_color_stop(t.secondary, 0.),
                                        linear_color_stop(t.muted, 1.),
                                    ))
                                    .hover(move |s| s.text_color(hover))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(target) = &target {
                                            this.open_home_target(target, cx);
                                        } else {
                                            this.play_from_visible(0);
                                        }
                                        cx.notify();
                                    }))
                                    .child(art)
                                    .child(heading(title, 26.).w_full())
                                    .child(
                                        div()
                                            .w_full()
                                            .text_sm()
                                            .text_color(t.muted_foreground)
                                            .truncate()
                                            .child(subtitle),
                                    ),
                            ),
                    )
                })
                .child(rows);
            body = body.child(top);
        }
        for (i, (kind, label)) in TABS.into_iter().enumerate().skip(2) {
            let cards = self.library.search.cards(kind);
            if !cards.is_empty() {
                body = body.child(
                    v_flex()
                        .id(("search-shelf", i))
                        .w_full()
                        .gap_3()
                        .child(self.search_heading(kind, label, cx))
                        .child(h_flex().w_full().items_start().gap(px(gap)).children(
                            cards.iter().take(cols).enumerate().map(|(ix, c)| {
                                self.media_card(("result", ix), c.clone(), size, cx)
                            }),
                        )),
                );
            }
        }
        self.scroll_page("search-overview", body)
    }
}

#[cfg(test)]
mod tests {
    use super::{Artists, SearchResults, Tracks, best_match};

    #[test]
    fn match_prioritizes_an_exact_artist_then_an_exact_song() {
        let mut results = SearchResults::default();
        assert_eq!(best_match(&results), None);
        results.tracks = vec![
            crate::deezer::parse_gw_track(&serde_json::json!({"SNG_ID":1,"SNG_TITLE":"Луна"}))
                .unwrap(),
        ]
        .into();
        let feed = crate::deezer::HomeCard {
            title: "ЛУНА".into(),
            subtitle: String::new(),
            detail: String::new(),
            cover_key: String::new(),
            is_round: true,
            explicit: false,
            target: crate::deezer::HomeItemTarget::Artist {
                id: 9,
                name: "ЛУНА".into(),
            },
        };
        results.artists.push(feed);
        results.query = "луна".into();
        assert_eq!(best_match(&results), Some(Artists));
        results.artists[0].title.push_str(" и море");
        assert_eq!(best_match(&results), Some(Tracks));
    }
}
