use super::{
    GUTTER, SVG_MEDIA_PAUSE, SVG_MEDIA_PLAY, card_layout, empty_state, explicit_mark, heading,
    loading, media_icon, render_cover_art,
};
use crate::covers::MAX_COVERS_IN_FLIGHT;
use crate::deezer::{HomeCard, HomeItemTarget, HomeShelfLayout};
use crate::{DeezerApp, NavSection, format};
use gpui_kit::assets::IconName as Glyph;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::f32::consts::TAU;
use std::ops::Range;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

macro_rules! flow_sticker_asset {
    ($file:literal) => {
        LazyLock::new(|| {
            Arc::new(Image::from_bytes(
                ImageFormat::Jpeg,
                include_bytes!(concat!("../../assets/flow/", $file)).to_vec(),
            ))
        })
    };
}

static FLOW_STICKERS: [LazyLock<Arc<Image>>; 16] = [
    flow_sticker_asset!("default.jpg"),
    flow_sticker_asset!("rap.jpg"),
    flow_sticker_asset!("pop.jpg"),
    flow_sticker_asset!("jazz.jpg"),
    flow_sticker_asset!("rock.jpg"),
    flow_sticker_asset!("rnb.jpg"),
    flow_sticker_asset!("french_rap.jpg"),
    flow_sticker_asset!("alternative.jpg"),
    flow_sticker_asset!("love.jpg"),
    flow_sticker_asset!("discovery.jpg"),
    flow_sticker_asset!("happy.jpg"),
    flow_sticker_asset!("motivation.jpg"),
    flow_sticker_asset!("chill.jpg"),
    flow_sticker_asset!("party.jpg"),
    flow_sticker_asset!("focus.jpg"),
    flow_sticker_asset!("melancholy.jpg"),
];

const FLOW_STICKER_ACCENTS: &[u32] = &[
    0xa238ff, // default
    0xff5800, // rap
    0x1d63ff, // pop
    0x9e0b48, // jazz
    0xe61919, // rock
    0x7b1aff, // rnb
    0xff00a8, // french_rap
    0x84cc16, // alternative
    0xff5cc8, // love
    0xff6200, // discovery
    0x2ea8ff, // happy
    0xff3b10, // motivation
    0x00c7c7, // chill
    0xff5ec4, // party
    0x4eb800, // focus
    0x6282ff, // melancholy
];

fn flow_sticker_index(id: &str, title: &str, fallback_ix: usize) -> usize {
    if id.is_empty() {
        return 0;
    }
    let key = format!("{} {}", id.to_lowercase(), title.to_lowercase());
    if key.contains("фр.")
        || key.contains("франц")
        || key.contains("french")
        || key.contains("rap_fr")
        || key.contains("rap fr")
    {
        6
    } else if key.contains("рэп") || key.contains("rap") || key.contains("hip") {
        1
    } else if key.contains("поп") || key.contains("pop") {
        2
    } else if key.contains("джаз") || key.contains("jazz") {
        3
    } else if key.contains("рок") || key.contains("rock") || key.contains("metal") {
        4
    } else if key.contains("r&b") || key.contains("rnb") || key.contains("soul") {
        5
    } else if key.contains("alt")
        || key.contains("альтерн")
        || key.contains("indie")
        || key.contains("инди")
        || key.contains("punk")
    {
        7
    } else if key.contains("you_and_me")
        || key.contains("любов")
        || key.contains("love")
        || key.contains("романт")
    {
        8
    } else if key.contains("открыт")
        || key.contains("находк")
        || key.contains("discover")
        || key.contains("fresh")
        || key.contains("нов")
    {
        9
    } else if key.contains("настроен")
        || key.contains("happy")
        || key.contains("feel")
        || key.contains("позит")
        || key.contains("радост")
    {
        10
    } else if key.contains("motivation")
        || key.contains("энерг")
        || key.contains("спорт")
        || key.contains("тренир")
        || key.contains("workout")
        || key.contains("мотивац")
    {
        11
    } else if key.contains("chill")
        || key.contains("релакс")
        || key.contains("расслаб")
        || key.contains("спокой")
    {
        12
    } else if key.contains("party")
        || key.contains("вечерин")
        || key.contains("танц")
        || key.contains("dance")
        || key.contains("club")
    {
        13
    } else if key.contains("focus")
        || key.contains("фокус")
        || key.contains("работ")
        || key.contains("концентр")
        || key.contains("study")
    {
        14
    } else if key.contains("melancholy")
        || key.contains("меланхол")
        || key.contains("груст")
        || key.contains("sad")
        || key.contains("печал")
    {
        15
    } else if key.contains("для вас") || key.contains("for you") {
        0
    } else {
        fallback_ix % FLOW_STICKERS.len()
    }
}

fn flow_sticker(id: &str, title: &str, fallback_ix: usize) -> (Arc<Image>, u32) {
    let idx = flow_sticker_index(id, title, fallback_ix);
    (FLOW_STICKERS[idx].clone(), FLOW_STICKER_ACCENTS[idx])
}

fn flow_hue(accent: Hsla, delta: f32, sat_scale: f32, lightness: f32, alpha: f32) -> Hsla {
    hsla(
        (accent.h + delta).rem_euclid(1.0),
        (accent.s * sat_scale).clamp(0.0, 1.0),
        lightness,
        alpha,
    )
}

fn flow_gradients(accent: Hsla, phase: f32) -> [Background; 3] {
    let (s, c) = (phase.rem_euclid(1.0) * TAU).sin_cos();
    let deep = flow_hue(accent, 0.0, 0.50, 0.11, 1.0);
    let glow = flow_hue(accent, 0.03 * s, 1.0, accent.l.clamp(0.46, 0.62), 1.0);
    let wave_a = flow_hue(
        accent,
        0.08 + 0.05 * s,
        0.95,
        (accent.l + 0.06).min(0.72),
        0.58,
    );
    let wave_b = flow_hue(
        accent,
        -0.08 + 0.05 * c,
        0.95,
        (accent.l + 0.04).min(0.70),
        0.50,
    );
    [
        linear_gradient(
            (108. + 14. * s).rem_euclid(360.),
            linear_color_stop(deep, 0.06),
            linear_color_stop(glow, 1.0),
        )
        .color_space(ColorSpace::Oklab),
        linear_gradient(
            (232. + 42. * s).rem_euclid(360.),
            linear_color_stop(wave_a, 0.0),
            linear_color_stop(wave_a.opacity(0.0), 0.78),
        )
        .color_space(ColorSpace::Oklab),
        linear_gradient(
            (316. + 38. * c).rem_euclid(360.),
            linear_color_stop(wave_b, 0.0),
            linear_color_stop(wave_b.opacity(0.0), 0.76),
        )
        .color_space(ColorSpace::Oklab),
    ]
}

fn apply_flow_layers(el: Div, accent: Hsla, phase: f32) -> Div {
    let [base, wave_a, wave_b] = flow_gradients(accent, phase);
    el.bg(base)
        .child(div().absolute().inset_0().rounded(px(20.)).bg(wave_a))
        .child(div().absolute().inset_0().rounded(px(20.)).bg(wave_b))
}

fn flow_backdrop(accent: Hsla, playing: bool) -> AnyElement {
    let layer = div().absolute().inset_0().rounded(px(20.));
    if playing {
        // Pause animation when idle so the banner doesn't wake the GPU.
        layer
            .with_animation(
                "flow-gradient",
                Animation::new(Duration::from_secs(10))
                    .repeat()
                    .with_max_fps(30.),
                move |el, delta| apply_flow_layers(el, accent, delta),
            )
            .into_any_element()
    } else {
        apply_flow_layers(layer, accent, 0.0).into_any_element()
    }
}

impl DeezerApp {
    pub(super) fn render_feed(&self, width: f32, cx: &Context<Self>) -> AnyElement {
        let library = &self.library;
        let home = library.active_section == NavSection::Home;
        let (feed, offsets, busy, scroll_id, top) = match &library.active_section {
            NavSection::Channel(path, title) => {
                let title = heading(title.clone(), if width < 800. { 36. } else { 46. });
                if let [shelf] = library.channel_shelves.as_slice()
                    && shelf.layout == HomeShelfLayout::Grid
                {
                    return v_flex()
                        .flex_1()
                        .min_h_0()
                        .px(px(GUTTER))
                        .pt_2()
                        .gap_6()
                        .child(title)
                        .child(self.card_grid(width, shelf.items.len(), cx))
                        .into_any_element();
                }
                (
                    &library.channel_shelves,
                    &library.channel_offsets,
                    library.is_loading_tracks,
                    SharedString::from(path.clone()),
                    title,
                )
            }
            _ => (
                &library.home_feed.shelves,
                &library.home_shelf_offsets,
                library.is_loading_home,
                SharedString::from("home-scroll"),
                self.flow_banner(cx),
            ),
        };
        let (cols, card_w, gap) = card_layout(width);
        let tile_cols = if width >= 980. { 3 } else { 2 };
        let tile_w = ((width - 12. * (tile_cols - 1) as f32) / tile_cols as f32).floor();
        let shelves = feed.iter().enumerate().map(|(index, shelf)| {
            let max = shelf.items.len().saturating_sub(cols);
            let offset = offsets.get(&index).copied().unwrap_or_default().min(max);
            let step = (cols / 2).max(2);
            let pager = |back: bool, icon: Glyph, hint: &'static str, dest: usize| {
                Button::new((if back { "shelf-prev" } else { "shelf-next" }, index))
                    .secondary()
                    .small()
                    .rounded_full()
                    .icon(icon)
                    .tooltip(hint)
                    .accessibility_label(hint)
                    .disabled(dest == offset)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let offsets = if home {
                            &mut this.library.home_shelf_offsets
                        } else {
                            &mut this.library.channel_offsets
                        };
                        offsets.insert(index, dest);
                        cx.notify();
                    }))
            };
            let cards = shelf.layout == HomeShelfLayout::Cards;
            let header = h_flex()
                .w_full()
                .items_center()
                .gap_3()
                .child(heading(shelf.title.clone(), if home { 24. } else { 22. }))
                .when_some(shelf.more.clone(), |row, path| {
                    let title = shelf.title.clone();
                    row.child(
                        Button::new(("view-all", index))
                            .secondary()
                            .small()
                            .rounded_full()
                            .px_3()
                            .label("View all")
                            .accessibility_label(format!("View all {title}"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.navigate_to(NavSection::Channel(path.clone(), title.clone()));
                                cx.notify();
                            })),
                    )
                })
                .when(cards && max > 0, |el| {
                    el.child(
                        h_flex()
                            .ml_auto()
                            .flex_shrink_0()
                            .gap_2()
                            .child(pager(
                                true,
                                Glyph::ChevronLeft,
                                "Previous",
                                offset.saturating_sub(step),
                            ))
                            .child(pager(
                                false,
                                Glyph::ChevronRight,
                                "Next",
                                (offset + step).min(max),
                            )),
                    )
                });
            let body = match shelf.layout {
                HomeShelfLayout::Grid | HomeShelfLayout::Cards => h_flex()
                    .w_full()
                    .items_start()
                    .flex_wrap()
                    .gap(px(gap))
                    .children(
                        shelf
                            .items
                            .iter()
                            .enumerate()
                            .skip(offset)
                            .take(if cards { cols } else { shelf.items.len() })
                            .map(|(i, card)| {
                                self.media_card(("card", i), card.clone(), card_w, cx)
                            }),
                    ),
                HomeShelfLayout::Featured => self.featured_card(&shelf.items[0], card_w, cx),
                HomeShelfLayout::Channels => {
                    let count = shelf.items.len();
                    let n = channel_columns(width, count);
                    let w = ((width + 12.) / n as f32).floor() - 12.;
                    h_flex().w_full().flex_wrap().gap(px(12.)).children(
                        shelf.items.iter().enumerate().map(|(i, card)| {
                            self.channel_tile(i, card, w, cx)
                                .when(count <= 6, |tile| tile.flex_grow(1.))
                        }),
                    )
                }
                HomeShelfLayout::TrackGrid => h_flex().w_full().flex_wrap().gap(px(12.)).children(
                    shelf
                        .items
                        .iter()
                        .enumerate()
                        .map(|(i, card)| self.home_tile(index, i, card.clone(), tile_w, cx)),
                ),
            };
            v_flex()
                .id(("shelf", index))
                .w_full()
                .flex_shrink_0()
                .gap_4()
                .when(!shelf.title.is_empty() || (cards && max > 0), |el| {
                    el.child(v_flex().gap_1().child(header).when(
                        !shelf.subtitle.is_empty(),
                        |el| {
                            el.child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(shelf.subtitle.clone()),
                            )
                        },
                    ))
                })
                .child(body)
        });
        self.scroll_page(
            scroll_id,
            v_flex()
                .px(px(GUTTER))
                .pt_2()
                .pb_8()
                .gap_8()
                .child(top.flex_shrink_0())
                .when(feed.is_empty() && busy, |el| {
                    el.child(loading(
                        if home {
                            "Finding recommendations…"
                        } else {
                            "Loading music…"
                        },
                        cx,
                    ))
                })
                .children(shelves),
        )
        .into_any_element()
    }

    fn featured_card(&self, card: &HomeCard, width: f32, cx: &Context<Self>) -> Div {
        let target = card.target.clone();
        let hover = cx.theme().list_hover;
        h_flex().w_full().child(
            h_flex()
                .id("featured")
                .w_full()
                .gap_5()
                .items_center()
                .rounded(px(12.))
                .bg(cx.theme().muted)
                .cursor_pointer()
                .hover(move |el| el.bg(hover))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_home_target(&target, cx);
                    cx.notify();
                }))
                .child(render_cover_art(
                    self.cover(&card.cover_key, cx),
                    width.min(174.),
                    12.,
                    cx,
                ))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_2()
                        .pr_4()
                        .child(heading(card.title.clone(), 26.))
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(card.subtitle.clone()),
                        )
                        .when(!card.detail.is_empty(), |el| {
                            el.child(div().text_sm().line_clamp(2).child(card.detail.clone()))
                        }),
                ),
        )
    }

    fn channel_tile(
        &self,
        index: usize,
        card: &HomeCard,
        width: f32,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let HomeItemTarget::Channel { color, path, .. } = &card.target else {
            unreachable!()
        };
        let target = card.target.clone();
        let mut bg = color
            .map(|c| Hsla::from(rgb(c)))
            .unwrap_or(cx.theme().muted);
        if color.is_some() {
            bg.l = bg.l.min(0.29);
        }
        h_flex()
            .id(("channel", index))
            .w(px(width))
            .h(px(if color.is_some() { 88. } else { 74. }))
            .pl_4()
            .pr_3()
            .gap_2()
            .items_center()
            .rounded(px(12.))
            .bg(bg)
            .cursor_pointer()
            .when(color.is_some(), |el| el.text_color(white()))
            .hover(|el| el.opacity(0.86))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_home_target(&target, cx);
                cx.notify();
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(17.))
                    .line_clamp(3)
                    .child(card.title.clone()),
            )
            .when(web_channel(path), |el| {
                el.child(Icon::new(Glyph::ExternalLink).with_size(px(14.)))
            })
            .when(!card.cover_key.is_empty(), |el| {
                let edge = if color.is_some() { 60. } else { 46. };
                el.child(render_cover_art(
                    self.thumbnail(&card.cover_key, cx),
                    edge,
                    8.,
                    cx,
                ))
            })
    }

    fn flow_banner(&self, cx: &Context<Self>) -> Div {
        let moods = &self.library.home_feed.moods;
        let selected = self
            .library
            .selected_flow_mood
            .min(moods.len().saturating_sub(1));
        let Some(mood) = moods.get(selected) else {
            return div();
        };
        let id = mood.id.clone();
        let name = format!("Flow · {}", mood.title);
        let playing = self.playback.active_flow_mood_id.as_ref() == Some(&id)
            && (self.playback.snap.is_playing || self.playback.flow_refill.waiting);
        let (_, sticker_hex) = flow_sticker(&mood.id, &mood.title, selected);
        let accent: Hsla = rgb(sticker_hex).into();
        let theme = cx.theme();
        let base = theme.sidebar;
        let fg = theme.foreground;
        let dark = theme.mode.is_dark();
        let wave_color = flow_hue(accent, 0.0, 0.85, if dark { 0.72 } else { 0.30 }, 1.0);
        let glow = if dark {
            flow_hue(accent, 0.0, 0.80, 0.42, if playing { 0.34 } else { 0.24 })
        } else {
            base.blend(accent.opacity(0.20)).opacity(0.86)
        };

        let hero_top = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap_4()
            .child(
                h_flex()
                    .items_center()
                    .gap_2p5()
                    .child(
                        heading("Flow", 30.)
                            .font_weight(FontWeight::BLACK)
                            .text_color(fg),
                    )
                    .child(
                        Icon::new(Glyph::AudioLines)
                            .with_size(px(24.))
                            .text_color(wave_color),
                    ),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap_2()
                    .items_center()
                    .child(
                        Button::new("flow-play")
                            .ghost()
                            .bg(fg)
                            .text_color(base)
                            .rounded_full()
                            .px_5()
                            .h(px(40.))
                            .loading(self.playback.is_loading_flow)
                            .disabled(self.playback.is_loading_flow)
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_2()
                                    .child(media_icon(
                                        if playing {
                                            SVG_MEDIA_PAUSE
                                        } else {
                                            SVG_MEDIA_PLAY
                                        },
                                        16.,
                                    ))
                                    .child(
                                        div().text_sm().font_weight(FontWeight::SEMIBOLD).child(
                                            if self.playback.is_loading_flow {
                                                "Loading…"
                                            } else if playing {
                                                "Pause"
                                            } else {
                                                "Listen to Flow"
                                            },
                                        ),
                                    ),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.trigger_flow_mood(selected);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("flow-list")
                            .ghost()
                            .bg(fg.opacity(0.12))
                            .text_color(fg)
                            .rounded_full()
                            .p_0()
                            .w(px(40.))
                            .h(px(40.))
                            .disabled(self.playback.is_loading_flow)
                            .accessibility_label("Track list")
                            .tooltip("Track list")
                            .child(Icon::new(Glyph::ListMusic).with_size(px(18.)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.navigate_to(NavSection::Flow(id.clone(), name.clone()));
                                cx.notify();
                            })),
                    ),
            );

        let tile_size = 64.;
        let mood_grid = h_flex()
            .w_full()
            .flex_wrap()
            .gap_x(px(6.))
            .gap_y(px(12.))
            .children(moods.iter().enumerate().map(|(i, m)| {
                let is_selected = i == selected;
                let (sticker, _) = flow_sticker(&m.id, &m.title, i);
                v_flex()
                    .id(("mood", i))
                    .w(px(tile_size + 6.))
                    .flex_shrink_0()
                    .items_center()
                    .gap_1p5()
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.88))
                    .child(
                        div()
                            .size(px(tile_size))
                            .rounded(px(14.))
                            .overflow_hidden()
                            .when(is_selected, |el| el.border_2().border_color(fg))
                            .child(
                                img(sticker)
                                    .size_full()
                                    .object_fit(ObjectFit::Cover)
                                    .rounded(px(if is_selected { 12. } else { 14. })),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_xs()
                            .text_center()
                            .font_weight(if is_selected {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if is_selected { fg } else { fg.opacity(0.76) })
                            .truncate()
                            .child(m.title.clone()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.library.selected_flow_mood != i {
                            this.cancel_flow_start();
                        }
                        this.library.selected_flow_mood = i;
                        cx.notify();
                    }))
            }));

        div()
            .relative()
            .w_full()
            .rounded(px(20.))
            .overflow_hidden()
            .px_6()
            .py_5()
            .bg(base)
            .border_1()
            .border_color(theme.border)
            .text_color(fg)
            .when(playing, |el| el.child(flow_backdrop(accent, true)))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(20.))
                    .bg(linear_gradient(
                        115.,
                        linear_color_stop(glow, 0.),
                        linear_color_stop(base.opacity(0.92), 0.42),
                    )),
            )
            .child(
                v_flex()
                    .relative()
                    .w_full()
                    .gap_4()
                    .child(hero_top)
                    .when(!moods.is_empty(), |col| col.child(mood_grid)),
            )
    }

    fn home_tile(
        &self,
        shelf: usize,
        index: usize,
        card: HomeCard,
        width: f32,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let cover = self.thumbnail(&card.cover_key, cx);
        let (current, actions, target) = match card.target {
            HomeItemTarget::Track(track) => (
                self.playback
                    .snap
                    .current_track
                    .as_ref()
                    .is_some_and(|t| t.id == track.id),
                Some(self.track_actions(track, None, None, cx)),
                None,
            ),
            other => (false, None, Some(other)),
        };
        let t = cx.theme();
        let hover = t.list_hover;
        h_flex()
            .id(("tile", index))
            .w(px(width))
            .p_2()
            .gap_3()
            .items_center()
            .rounded(px(12.))
            .bg(if current { t.list_active } else { t.muted })
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(target) = &target {
                    this.open_home_target(target, cx);
                } else if let Some(section) = this.library.home_feed.shelves.get(shelf) {
                    let mut tracks = Vec::new();
                    let mut selected = None;
                    for (i, c) in section.items.iter().enumerate() {
                        if let HomeItemTarget::Track(track) = &c.target {
                            if i == index {
                                selected = Some(tracks.len());
                            }
                            tracks.push(track.clone());
                        }
                    }
                    if let Some(pos) = selected {
                        this.play_tracks(tracks, pos);
                    }
                }
                cx.notify();
            }))
            .child(super::render_track_cover(
                cover,
                52.,
                8.,
                current && self.playback.snap.is_playing,
                cx,
            ))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .child(
                                div()
                                    .min_w_0()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px(15.))
                                    .truncate()
                                    .when(current, |el| el.text_color(t.primary))
                                    .child(card.title),
                            )
                            .when(card.explicit, |el| el.child(explicit_mark(cx))),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(t.muted_foreground)
                            .truncate()
                            .child(card.subtitle),
                    ),
            )
            .children(actions)
    }

    pub(super) fn open_home_target(&mut self, target: &HomeItemTarget, cx: &mut App) {
        let section = match target {
            HomeItemTarget::Channel { path, title, .. } => {
                if web_channel(path) {
                    return cx.open_url(&format!("https://www.deezer.com/{path}"));
                }
                NavSection::Channel(path.clone(), title.clone())
            }
            HomeItemTarget::Playlist { id, title } => {
                NavSection::Playlist(id.clone(), title.clone())
            }
            HomeItemTarget::Album { id, title, cover } => {
                NavSection::Album(*id, title.clone(), cover.clone())
            }
            HomeItemTarget::Artist { id, name } => NavSection::Artist(*id, name.clone()),
            HomeItemTarget::SmartTracklist { id, title } => {
                NavSection::SmartTracklist(id.clone(), title.clone())
            }
            HomeItemTarget::Radio { id, title } => NavSection::Radio(id.clone(), title.clone()),
            HomeItemTarget::Track(track) => return self.play_tracks(vec![track.clone()], 0),
        };
        self.navigate_to(section);
    }

    fn library_card(&self, i: usize) -> Option<HomeCard> {
        Some(match &self.library.active_section {
            NavSection::Channel(..) => self.library.channel_shelves.first()?.items.get(i)?.clone(),
            NavSection::Playlists => {
                let p = self.library.playlists.get(i)?;
                HomeCard {
                    title: p.title.clone(),
                    cover_key: p.cover_key.clone(),
                    subtitle: format::tracks(p.track_count),
                    detail: p.creator.clone(),
                    explicit: false,
                    is_round: false,
                    target: HomeItemTarget::Playlist {
                        id: p.id.clone(),
                        title: p.title.clone(),
                    },
                }
            }
            NavSection::Albums => {
                let a = self.library.albums.get(i)?;
                HomeCard {
                    title: a.title.clone(),
                    cover_key: a.cover_key.clone(),
                    subtitle: a.artist.clone(),
                    detail: a.year.clone(),
                    explicit: a.explicit,
                    is_round: false,
                    target: HomeItemTarget::Album {
                        id: a.id,
                        title: a.title.clone(),
                        cover: a.cover_key.clone(),
                    },
                }
            }
            NavSection::Artists => {
                let a = self.library.artists.get(i)?;
                HomeCard {
                    title: a.name.clone(),
                    cover_key: a.cover_key.clone(),
                    subtitle: if a.fans > 0 {
                        format::fans(a.fans)
                    } else {
                        String::new()
                    },
                    detail: String::new(),
                    explicit: false,
                    is_round: true,
                    target: HomeItemTarget::Artist {
                        id: a.id,
                        name: a.name.clone(),
                    },
                }
            }
            NavSection::Search(_, kind) => self.library.search.cards(*kind).get(i)?.clone(),
            _ => return None,
        })
    }

    pub(super) fn card_grid(&self, width: f32, count: usize, cx: &Context<Self>) -> Div {
        let (cols, card_w, gap) = card_layout(width);
        let grid = uniform_list(
            "library-grid",
            count.div_ceil(cols),
            cx.processor(move |this, rows: Range<usize>, _, cx| {
                if rows.len() > 1 {
                    for i in rows.start * cols..((rows.end + 1) * cols).min(count) {
                        if i >= rows.end * cols
                            && this.cover_tracker.in_flight_len() >= MAX_COVERS_IN_FLIGHT / 2
                        {
                            break;
                        }
                        let key = match this.library.active_section {
                            NavSection::Channel(..) => this
                                .library
                                .channel_shelves
                                .first()
                                .and_then(|s| s.items.get(i))
                                .map(|c| &c.cover_key),
                            NavSection::Playlists => {
                                this.library.playlists.get(i).map(|p| &p.cover_key)
                            }
                            NavSection::Albums => this.library.albums.get(i).map(|a| &a.cover_key),
                            NavSection::Artists => {
                                this.library.artists.get(i).map(|a| &a.cover_key)
                            }
                            NavSection::Search(_, kind) => {
                                this.library.search.cards(kind).get(i).map(|c| &c.cover_key)
                            }
                            _ => break,
                        };
                        if let Some(key) = key
                            && !key.is_empty()
                            && !this.covers.contains_key(key)
                        {
                            this.ensure_cover_key(&key.clone());
                        }
                    }
                }
                rows.map(|row| {
                    let start = row * cols;
                    h_flex()
                        .w_full()
                        .h(px(card_w + 102.))
                        .items_start()
                        .gap(px(gap))
                        .children((start..(start + cols).min(count)).filter_map(|i| {
                            this.library_card(i)
                                .map(|card| this.media_card(("library-card", i), card, card_w, cx))
                        }))
                })
                .collect()
            }),
        );
        div()
            .flex_1()
            .min_h_0()
            .child(grid.track_scroll(&self.page_scroll).size_full())
    }

    pub(super) fn render_library_grid_view(
        &self,
        width: f32,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let (title, icon, count) = match self.library.active_section {
            NavSection::Playlists => ("Playlists", Glyph::ListMusic, self.library.playlists.len()),
            NavSection::Albums => ("Albums", Glyph::Disc3, self.library.albums.len()),
            NavSection::Artists => ("Artists", Glyph::MicVocal, self.library.artists.len()),
            _ => unreachable!(),
        };
        let busy = self.library.is_loading_tracks
            || (self.library.active_section == NavSection::Playlists
                && self.library.loading_playlists);
        let grid = (count > 0).then(|| self.card_grid(width, count, cx));
        let t = cx.theme();
        v_flex()
            .flex_1()
            .min_h_0()
            .px(px(GUTTER))
            .pt_4()
            .gap_6()
            .child(
                h_flex()
                    .items_center()
                    .gap_3()
                    .child(heading(title, 34.))
                    .when(count > 0, |row| {
                        row.child(
                            div()
                                .rounded_full()
                                .bg(t.muted)
                                .text_color(t.muted_foreground)
                                .px_3()
                                .py_1()
                                .text_sm()
                                .child(count.to_string()),
                        )
                    })
                    .when(
                        self.library.active_section == NavSection::Playlists,
                        |row| {
                            row.child(
                                Button::new("new-playlist")
                                    .ml_auto()
                                    .primary()
                                    .rounded_full()
                                    .px_4()
                                    .h(px(38.))
                                    .icon(Glyph::Plus)
                                    .label("New playlist")
                                    .disabled(busy || self.library.saving_playlist)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.playlist_name(None, None, window, cx);
                                    })),
                            )
                        },
                    )
                    .when(self.library.active_section == NavSection::Artists, |row| {
                        row.child(
                            Button::new("add-artists")
                                .ml_auto()
                                .primary()
                                .rounded_full()
                                .px_4()
                                .h(px(38.))
                                .icon(Glyph::Plus)
                                .label("Add artists")
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.pick_genre(0, window, cx);
                                })),
                        )
                    }),
            )
            .children(grid)
            .when(count == 0 && busy, |el| {
                el.child(loading("Loading library…", cx))
            })
            .when(
                count == 0 && !busy && self.library.status_error.is_none(),
                |el| {
                    if self.library.active_section == NavSection::Albums {
                        return el.child(
                            empty_state(
                                icon,
                                "No favorite albums yet",
                                "Find a new release and tap the heart to save it here.",
                                cx,
                            )
                            .child(
                                Button::new("add-album")
                                    .mt_3()
                                    .primary()
                                    .rounded_full()
                                    .px_4()
                                    .h(px(38.))
                                    .icon(Glyph::Plus)
                                    .label("Add an album")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.navigate_to(NavSection::new_releases());
                                        cx.notify();
                                    })),
                            ),
                        );
                    }
                    if self.library.active_section == NavSection::Artists {
                        return el.child(empty_state(
                            icon,
                            "No favorite artists yet",
                            "Choose Add artists to find your favorites by name or genre.",
                            cx,
                        ));
                    }
                    el.child(empty_state(
                        icon,
                        "No playlists yet",
                        "Choose New playlist or save one from Deezer.",
                        cx,
                    ))
                },
            )
    }
}

fn channel_columns(width: f32, count: usize) -> usize {
    if (1..=6).contains(&count) {
        let capacity = ((width + 12.) / 194.).floor().max(2.) as usize;
        let rows = count.div_ceil(capacity);
        count.div_ceil(rows)
    } else {
        ((width + 12.) / 222.).floor().max(2.) as usize
    }
}

fn web_channel(path: &str) -> bool {
    matches!(
        path,
        "concerts" | "channels/games" | "channels/radios" | "channels/podcasts"
    )
}

#[cfg(test)]
mod tests {
    use super::{flow_gradients, flow_hue, flow_sticker_index};
    use crate::deezer::default_flow_moods;
    use gpui_kit::{Hsla, rgb};

    #[test]
    fn explore_shortcuts_balance_across_rows() {
        assert_eq!(super::channel_columns(1060., 5), 5);
        assert_eq!(super::channel_columns(800., 5), 3);
        assert_eq!(super::channel_columns(1060., 47), 4);
    }

    #[test]
    fn flow_gradient_wraps_hue_and_loops_seamlessly() {
        for mood in default_flow_moods() {
            let accent: Hsla = rgb(mood.accent_hex).into();
            let shifted_neg = flow_hue(accent, -0.08, 0.95, 0.6, 0.5);
            let shifted_pos = flow_hue(accent, 0.08, 0.95, 0.6, 0.5);
            assert!((0.0..=1.0).contains(&shifted_neg.h));
            assert!((0.0..=1.0).contains(&shifted_pos.h));
            assert!((shifted_neg.h - shifted_pos.h).abs() > 0.05);

            // Phase 0.0 and 1.0 must produce matching gradients for seamless looping.
            let at_start = flow_gradients(accent, 0.0);
            let at_end = flow_gradients(accent, 1.0);
            assert_eq!(format!("{at_start:?}"), format!("{at_end:?}"));
        }
    }

    #[test]
    fn flow_stickers_map_genres_and_distinguish_french_rap() {
        assert_eq!(flow_sticker_index("", "Для вас", 0), 0);
        assert_eq!(flow_sticker_index("g-rap", "Рэп", 1), 1);
        assert_eq!(flow_sticker_index("g-fr", "Фр. рэп", 2), 6);
        assert_eq!(flow_sticker_index("g-alt", "Alternative", 3), 7);
        assert_eq!(flow_sticker_index("chill", "Релакс", 4), 12);
    }
}
