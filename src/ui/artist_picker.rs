use super::{
    GUTTER, card_layout, chip, empty_state, heading, heart_icon, loading, render_round_avatar,
};
use crate::{ArtistSummary, DeezerApp, NavSection};
use gpui_kit::assets::IconName as Glyph;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::Input,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::ops::Range;

const GENRES: &[(u64, &str)] = &[
    (0, "All"),
    (132, "Pop"),
    (116, "Rap"),
    (152, "Rock"),
    (197, "Latin"),
    (85, "Alternative"),
    (165, "R&B"),
    (113, "Dance"),
    (106, "Electro"),
    (464, "Metal"),
    (129, "Jazz"),
    (466, "Folk"),
];

impl DeezerApp {
    pub(super) fn pick_genre(&mut self, genre: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.artist_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.load_section(NavSection::PickArtists(genre, String::new()));
        cx.notify();
    }

    pub(super) fn render_artist_picker(
        &self,
        genre: u64,
        query: &str,
        width: f32,
        short: bool,
        cx: &Context<Self>,
    ) -> Div {
        let t = cx.theme();
        let picker = &self.library.picker;
        let saving = picker.remaining != 0;
        let selected = picker.selected.len();
        let width = width.min(1040.);
        let title = if picker.reviewing && picker.save_failed {
            "Couldn’t add these artists"
        } else if picker.reviewing {
            "Selected artists"
        } else {
            "Pick your artists"
        };
        let panel = v_flex()
            .mx_auto()
            .w(px(width))
            .flex_1()
            .min_h_0()
            .pt(px(if short { 12. } else { GUTTER }))
            .gap(px(if short { 8. } else { 16. }))
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(heading(title, if short { 26. } else { 34. }))
                    .child(
                        Button::new("cancel-picks")
                            .ghost()
                            .label("Cancel")
                            .disabled(saving)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_artist_picker();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                Input::new(&self.artist_input)
                    .aria_label("Search artists")
                    .prefix(
                        Icon::new(Glyph::Search)
                            .text_color(t.muted_foreground)
                            .small(),
                    )
                    .cleanable(true)
                    .large(),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .flex_wrap()
                    .gap_2()
                    .children(GENRES.iter().map(|&(id, name)| {
                        let active = query.is_empty() && genre == id && !picker.reviewing;
                        chip(("pick-genre", id), name, active).on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.pick_genre(id, window, cx);
                            },
                        ))
                    })),
            );
        let count = if picker.reviewing {
            selected
        } else {
            picker.results.len()
        };
        let content = if self.library.is_loading_tracks && !picker.reviewing {
            v_flex().flex_1().child(loading("Finding artists…", cx))
        } else if count > 0 {
            let (cols, side, gap) = if short {
                let cols = ((width + 12.) / 162.).ceil() as usize;
                (cols, ((width + 12.) / cols as f32).floor() - 12., 12.)
            } else {
                card_layout(width)
            };
            let grid = uniform_list(
                if picker.reviewing {
                    "picks"
                } else {
                    "suggestions"
                },
                count.div_ceil(cols),
                cx.processor(move |this, rows: Range<usize>, _, cx| {
                    rows.map(|row| {
                        let start = row * cols;
                        h_flex().h(px(side + 44.)).gap(px(gap)).children(
                            (start..(start + cols).min(count)).filter_map(|i| {
                                let artist = this.library.picker.visible(i)?;
                                Some(this.picker_tile(artist, side, cx))
                            }),
                        )
                    })
                    .collect()
                }),
            );
            div().flex_1().min_h_0().child(grid.size_full())
        } else if self.library.status_error.is_some() {
            v_flex().flex_1().items_center().justify_center().child(
                Button::new("retry-artists")
                    .secondary()
                    .label("Try again")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.load_section(this.library.active_section.clone());
                        cx.notify();
                    })),
            )
        } else {
            empty_state(
                Glyph::Search,
                "No artists found",
                "Try another name or genre.",
                cx,
            )
        };
        let action = if saving {
            format!("Adding… {} left", picker.remaining)
        } else if picker.save_failed {
            "Retry adding".to_owned()
        } else {
            "Add to favorites".to_owned()
        };
        panel.child(content).child(
            h_flex()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .border_t_1()
                .border_color(t.border)
                .py(px(if short { 8. } else { 16. }))
                .when(selected == 0, |row| {
                    row.child(
                        div()
                            .text_sm()
                            .text_color(t.muted_foreground)
                            .child("Choose artists to personalize your recommendations."),
                    )
                })
                .when(selected > 0, |row| {
                    let label = if picker.reviewing {
                        format!("Back to results · {selected} selected")
                    } else {
                        format!("Review {selected} selected")
                    };
                    row.child(
                        Button::new("review-picks")
                            .ghost()
                            .h(px(40.))
                            .disabled(saving)
                            .accessibility_label(label.clone())
                            .child(h_flex().items_center().children(
                                picker.selected.values().take(4).enumerate().map(|(i, a)| {
                                    div()
                                        .rounded_full()
                                        .border_2()
                                        .border_color(t.background)
                                        .when(i > 0, |el| el.ml(px(-9.)))
                                        .child(render_round_avatar(
                                            self.cover(&a.cover_key, cx),
                                            &a.name,
                                            28.,
                                        ))
                                }),
                            ))
                            .child(label)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let picker = &mut this.library.picker;
                                picker.reviewing = !picker.reviewing;
                                cx.notify();
                            })),
                    )
                })
                .child(
                    Button::new("save-artists")
                        .primary()
                        .rounded_full()
                        .h(px(40.))
                        .px_5()
                        .label(action)
                        .disabled(selected == 0)
                        .loading(saving)
                        .on_click(cx.listener(|this, _, _, cx| this.add_picked_artists(cx))),
                ),
        )
    }

    fn picker_tile(&self, artist: &ArtistSummary, side: f32, cx: &Context<Self>) -> Button {
        let t = cx.theme();
        let liked = self.is_artist_liked(artist.id);
        let selected = self.library.picker.selected.contains_key(&artist.id);
        let label = if liked {
            "In favorites"
        } else if selected {
            "Deselect"
        } else {
            "Select"
        };
        let artist = artist.clone();
        Button::new(("pick-artist", artist.id))
            .ghost()
            .w(px(side))
            .h(px(side + 36.))
            .p_0()
            .accessibility_label(format!("{label}: {}", artist.name))
            .tooltip(format!("{} · {label}", artist.name))
            .disabled(liked || self.library.picker.remaining != 0)
            .child(
                v_flex()
                    .w(px(side))
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .relative()
                            .size(px(side))
                            .rounded_full()
                            .p(px(6.))
                            .when(selected, |el| el.bg(t.primary))
                            .child(
                                div()
                                    .rounded_full()
                                    .border_3()
                                    .border_color(t.background)
                                    .child(render_round_avatar(
                                        self.cover(&artist.cover_key, cx),
                                        &artist.name,
                                        side - 18.,
                                    )),
                            )
                            .when(liked || selected, |el| {
                                el.child(
                                    h_flex()
                                        .absolute()
                                        .bottom(px(side * 0.1))
                                        .right(px(side * 0.1))
                                        .size(px(32.))
                                        .rounded_full()
                                        .items_center()
                                        .justify_center()
                                        .bg(if liked { t.background } else { t.primary })
                                        .text_color(if liked {
                                            t.primary
                                        } else {
                                            t.primary_foreground
                                        })
                                        .child(if liked {
                                            heart_icon(true, 18.)
                                        } else {
                                            Icon::new(Glyph::Check).with_size(px(20.))
                                        }),
                                )
                            }),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_center()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .when(selected, |el| el.text_color(t.primary))
                            .child(artist.name.clone()),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.is_artist_liked(artist.id) {
                    this.library.picker.toggle(artist.clone());
                    cx.notify();
                }
            }))
    }
}
