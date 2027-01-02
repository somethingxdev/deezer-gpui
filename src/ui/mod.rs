mod artist;
mod artist_picker;
mod chrome;
mod details;
mod equalizer;
mod home;
mod lyrics;
mod mini;
mod player;
mod playlist;
mod queue;
mod search;
mod shortcuts;
mod tracklist;

use crate::deezer::HomeCard;
use crate::{DeezerApp, NavSection};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _,
    avatar::Avatar,
    button::{Button, ButtonVariants as _},
    h_flex,
    spinner::Spinner,
    theme::{Theme, ThemeMode},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::f32::consts::TAU;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

const DISPLAY_FONT: &str = if cfg!(target_os = "windows") {
    "Segoe UI"
} else {
    "Noto Sans"
};
const GUTTER: f32 = 32.;
const SIDEBAR: f32 = 236.;
const RAIL: f32 = 68.;
pub(crate) const PLAYER_HEIGHT: f32 = 84.;

pub(super) fn apply_theme(light: bool, cx: &mut App) {
    Theme::change(
        if light {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        },
        None,
        cx,
    );
    Theme::update(cx, |theme| {
        let c = &mut theme.colors;
        if light {
            c.background = rgb(0xffffff).into();
            c.foreground = rgb(0x181818).into();
            c.muted = rgb(0xf3f3f3).into();
            c.muted_foreground = rgb(0x555555).into();
            c.border = rgb(0xdfdfdf).into();
            c.input = rgb(0xc8c8c8).into();
            c.primary = rgb(0x7023cf).into();
            c.primary_hover = rgb(0x6a1fd1).into();
            c.primary_active = rgb(0x5816b5).into();
            c.secondary = rgb(0xebebeb).into();
            c.secondary_hover = rgb(0xe0e0e0).into();
            c.secondary_active = rgb(0xd4d4d4).into();
            c.accent = rgb(0xe3e3e3).into();
            c.sidebar = rgb(0xf8f8f8).into();
            c.sidebar_foreground = rgb(0x303030).into();
            c.popover = c.background;
            c.list_hover = rgb(0xeeeeee).into();
            c.list_active_border = rgb(0xbcbcbc).into();
            c.slider_thumb = c.primary;
        } else {
            c.background = rgb(0x101010).into();
            c.foreground = rgb(0xf8f8f8).into();
            c.muted = rgb(0x1c1c1c).into();
            c.muted_foreground = rgb(0xadadad).into();
            c.border = rgb(0x2b2b2b).into();
            c.input = rgb(0x383838).into();
            c.primary = rgb(0xc29aff).into();
            c.primary_hover = rgb(0xd3b5ff).into();
            c.primary_active = rgb(0xab79fc).into();
            c.secondary = rgb(0x262626).into();
            c.secondary_hover = rgb(0x333333).into();
            c.secondary_active = rgb(0x3e3e3e).into();
            c.accent = rgb(0x303030).into();
            c.sidebar = rgb(0x161616).into();
            c.sidebar_foreground = rgb(0xd1d1d1).into();
            c.popover = rgb(0x202020).into();
            c.list_hover = rgb(0x222222).into();
            c.list_active_border = rgb(0x555555).into();
            c.slider_thumb = c.foreground;
        }
        c.primary_foreground = c.background;
        c.secondary_foreground = c.foreground;
        c.accent_foreground = c.foreground;
        c.list_active = c.accent;
        c.ring = c.primary;
        c.button_primary = c.primary;
        c.button_primary_hover = c.primary_hover;
        c.button_primary_active = c.primary_active;
        c.button_primary_foreground = c.primary_foreground;
        c.button_secondary = c.secondary;
        c.button_secondary_hover = c.secondary_hover;
        c.button_secondary_active = c.secondary_active;
        c.button_secondary_foreground = c.secondary_foreground;
        c.sidebar_border = c.border;
        c.sidebar_accent = c.accent;
        c.sidebar_accent_foreground = c.primary;
        c.sidebar_primary = c.primary;
        c.sidebar_primary_foreground = c.primary_foreground;
        c.popover_foreground = c.foreground;
        c.list = c.background;
        c.slider_bar = c.primary;
        theme.font_size = px(16.);
        theme.radius = px(10.);
        theme.radius_lg = px(18.);
        theme.sheet.margin_top = px(0.);
    });
}

// Reezer dual-tone split heart brand mark + optically centered solid rounded media transport glyphs
const SVG_REEZER_HEART_LEFT: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" fill="currentColor"><ellipse cx="15.8" cy="36" rx="2.3" ry="8.5"/><ellipse cx="23.4" cy="39" rx="4.5" ry="19.5"/><ellipse cx="30.8" cy="42" rx="5.5" ry="28"/><ellipse cx="39.8" cy="48" rx="6.2" ry="29"/><path d="M50 28.5 A7 29.5 0 0 0 50 87.5 Z"/></svg>"##;
const SVG_REEZER_HEART_RIGHT: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" fill="currentColor"><path d="M50 28.5 A7 29.5 0 0 1 50 87.5 Z"/><ellipse cx="60.2" cy="48" rx="6.2" ry="29"/><ellipse cx="69.2" cy="42" rx="5.5" ry="28"/><ellipse cx="76.6" cy="39" rx="4.5" ry="19.5"/><ellipse cx="84.2" cy="36" rx="2.3" ry="8.5"/></svg>"##;
pub(super) const SVG_DEEZER_HEART_SOLID: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" fill="currentColor"><ellipse cx="15.8" cy="36" rx="2.3" ry="8.5"/><ellipse cx="23.4" cy="39" rx="4.5" ry="19.5"/><ellipse cx="30.8" cy="42" rx="5.5" ry="28"/><ellipse cx="39.8" cy="48" rx="6.2" ry="29"/><ellipse cx="50" cy="58" rx="7" ry="29.5"/><ellipse cx="60.2" cy="48" rx="6.2" ry="29"/><ellipse cx="69.2" cy="42" rx="5.5" ry="28"/><ellipse cx="76.6" cy="39" rx="4.5" ry="19.5"/><ellipse cx="84.2" cy="36" rx="2.3" ry="8.5"/></svg>"##;
pub(super) const SVG_MEDIA_PLAY: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path d="M7.8 6.4Q7.8 4.6 9.3 5.48L18.9 11.12Q20.4 12 18.9 12.88L9.3 18.52Q7.8 19.4 7.8 17.6Z"/></svg>"##;
pub(super) const SVG_MEDIA_PAUSE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><rect x="5.6" y="4.4" width="4.6" height="15.2" rx="2"/><rect x="13.8" y="4.4" width="4.6" height="15.2" rx="2"/></svg>"##;
pub(super) const SVG_MEDIA_PREV: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><rect x="4.2" y="5.4" width="3.2" height="13.2" rx="1.6"/><path d="M19.8 6.7Q19.8 5.2 18.5 6.03L10.3 11.17Q9 12 10.3 12.83L18.5 17.97Q19.8 18.8 19.8 17.3Z"/></svg>"##;
pub(super) const SVG_MEDIA_NEXT: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><rect x="16.6" y="5.4" width="3.2" height="13.2" rx="1.6"/><path d="M4.2 6.7Q4.2 5.2 5.5 6.03L13.7 11.17Q15 12 13.7 12.83L5.5 17.97Q4.2 18.8 4.2 17.3Z"/></svg>"##;
pub(super) const SVG_HEART_FILLED: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path d="M19 14c1.49-1.46 3-3.21 3-5.5A5.5 5.5 0 0 0 16.5 3c-1.76 0-3 .5-4.5 2-1.5-1.5-2.74-2-4.5-2A5.5 5.5 0 0 0 2 8.5c0 2.3 1.5 4.05 3 5.5l7 7Z"/></svg>"##;

#[derive(Clone, Copy, Default)]
pub(super) struct TrackRowCols {
    pub separate_artist: bool,
    pub show_album: bool,
    pub show_added: bool,
    pub show_popularity: bool,
}

pub(super) fn heart_icon(liked: bool, size_px: f32) -> Icon {
    if liked {
        Icon::default()
            .data(SVG_HEART_FILLED)
            .w(px(size_px))
            .h(px(size_px))
    } else {
        Icon::new(LucideIcon::Heart).with_size(px(size_px))
    }
}

pub(super) fn like_heart_scale(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let lerp = |a: f32, b: f32, u: f32| a + (b - a) * (1.0 - (1.0 - u).powi(2));
    if t < 0.28 {
        lerp(0.62, 1.32, t / 0.28)
    } else if t < 0.58 {
        lerp(1.32, 0.90, (t - 0.28) / 0.30)
    } else if t < 0.82 {
        lerp(0.90, 1.06, (t - 0.58) / 0.24)
    } else {
        lerp(1.06, 1.0, (t - 0.82) / 0.18)
    }
}

pub(super) fn animated_heart(
    id: impl Into<ElementId>,
    liked: bool,
    pulse: Option<u64>,
    icon_px: f32,
    box_px: f32,
    accent: Hsla,
) -> AnyElement {
    if !liked || pulse.is_none() {
        return heart_icon(liked, icon_px).into_any_element();
    }
    let center = box_px * 0.5;
    div()
        .relative()
        .w(px(box_px))
        .h(px(box_px))
        .flex()
        .items_center()
        .justify_center()
        .with_animation(
            id,
            Animation::new(Duration::from_millis(450)),
            move |mut el, t| {
                if t < 0.72 {
                    let p = t / 0.72;
                    let ease = 1.0 - (1.0 - p).powi(2);
                    let ring_d = (icon_px * 0.65 + (box_px * 0.94 - icon_px * 0.65) * ease)
                        .min(box_px * 0.96);
                    let alpha = (1.0 - p).powi(2) * 0.75;
                    el = el.child(
                        div()
                            .absolute()
                            .w(px(ring_d))
                            .h(px(ring_d))
                            .left(px(center - ring_d * 0.5))
                            .top(px(center - ring_d * 0.5))
                            .rounded_full()
                            .border_2()
                            .border_color(accent.opacity(alpha)),
                    );
                }
                if t < 0.85 {
                    let p = t / 0.85;
                    let ease = 1.0 - (1.0 - p).powi(3);
                    let min_r = icon_px * 0.34;
                    let max_r = box_px * 0.44;
                    let dist = min_r + (max_r - min_r) * ease;
                    let dot_d = (3.4 * (1.0 - p * 0.65)).max(1.2);
                    let alpha = (1.0 - p).powi(2) * 0.9;
                    for i in 0..6 {
                        let angle = i as f32 * (TAU / 6.0) + 0.25;
                        let x = center + angle.cos() * dist - dot_d * 0.5;
                        let y = center + angle.sin() * dist - dot_d * 0.5;
                        el = el.child(
                            div()
                                .absolute()
                                .w(px(dot_d))
                                .h(px(dot_d))
                                .left(px(x))
                                .top(px(y))
                                .rounded_full()
                                .bg(accent.opacity(alpha)),
                        );
                    }
                }
                el.child(heart_icon(true, icon_px * like_heart_scale(t)))
            },
        )
        .into_any_element()
}

pub(super) fn like_color(cx: &App) -> Hsla {
    if cx.theme().mode.is_dark() {
        rgb(0xf45296).into()
    } else {
        rgb(0xe11d74).into()
    }
}

fn popularity_bars(rank: u32, cx: &App) -> Div {
    let active = if rank == 0 {
        0
    } else {
        ((rank as f32 / 200_000.0).ceil() as usize).clamp(1, 5)
    };
    let on = cx.theme().foreground.opacity(0.76);
    let off = cx.theme().muted_foreground.opacity(0.22);
    h_flex()
        .w(px(36.))
        .flex_shrink_0()
        .items_center()
        .justify_end()
        .gap(px(2.5))
        .children((0..5).map(|i| {
            div()
                .w(px(2.2))
                .h(px(11.))
                .rounded(px(1.))
                .bg(if i < active { on } else { off })
        }))
}

pub(super) fn card_layout(width: f32) -> (usize, f32, f32) {
    let gap = 18.;
    let columns = ((width + gap) / 188.).floor().clamp(2., 10.) as usize;
    let card = ((width - gap * (columns - 1) as f32) / columns as f32).floor();
    (columns, card, gap)
}

fn heading(title: impl Into<SharedString>, size: f32) -> Div {
    div()
        .min_w_0()
        .font_family(DISPLAY_FONT)
        .font_weight(FontWeight::BOLD)
        .text_size(px(size))
        .line_height(px((size * 1.18).ceil()))
        .truncate()
        .child(title.into())
}

fn explicit_mark(cx: &App) -> Div {
    div()
        .px(px(4.))
        .rounded(px(4.))
        .bg(cx.theme().muted_foreground.opacity(0.23))
        .text_size(px(10.))
        .line_height(px(16.))
        .font_weight(FontWeight::BOLD)
        .text_color(cx.theme().foreground)
        .child("E")
}

fn empty_state(icon: LucideIcon, title: &'static str, hint: &'static str, cx: &App) -> Div {
    v_flex()
        .flex_1()
        .min_h_0()
        .items_center()
        .justify_center()
        .gap_2()
        .text_center()
        .child(
            Icon::new(icon)
                .with_size(px(34.))
                .text_color(cx.theme().primary),
        )
        .child(heading(title, 21.))
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(hint),
        )
}

fn loading(label: &'static str, cx: &App) -> Div {
    h_flex()
        .justify_center()
        .items_center()
        .gap_3()
        .py_8()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(Spinner::new().small())
        .child(label)
}

fn chip(id: impl Into<ElementId>, title: impl Into<SharedString>, active: bool) -> Button {
    let button = Button::new(id)
        .small()
        .rounded_full()
        .px_3()
        .h(px(32.))
        .label(title);
    if active {
        button.primary()
    } else {
        button.secondary()
    }
}

pub(super) fn media_icon(data: &'static [u8], size_px: f32) -> Icon {
    Icon::default().data(data).w(px(size_px)).h(px(size_px))
}

pub(super) fn reezer_heart(size_px: f32, purple: Hsla) -> impl IntoElement {
    div()
        .relative()
        .flex_shrink_0()
        .w(px(size_px))
        .h(px(size_px))
        .child(
            Icon::default()
                .data(SVG_REEZER_HEART_LEFT)
                .absolute()
                .inset_0()
                .w(px(size_px))
                .h(px(size_px))
                .text_color(purple),
        )
        .child(
            Icon::default()
                .data(SVG_REEZER_HEART_RIGHT)
                .absolute()
                .inset_0()
                .w(px(size_px))
                .h(px(size_px))
                .text_color(rgb(0xff6200)),
        )
}

#[derive(Default)]
pub(super) struct Cover {
    path: Option<PathBuf>,
    watch: Option<AnyElement>,
}

impl DeezerApp {
    fn scroll_page(&self, id: impl Into<ElementId>, content: Div) -> impl IntoElement {
        use gpui_kit::component::scroll::ScrollableElement as _;
        let handle = self.page_scroll.0.borrow().base_handle.clone();
        div()
            .id(id)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&handle)
            .child(content)
            .vertical_scrollbar(&handle)
    }

    pub(super) fn thumbnail(&self, key: &str, cx: &Context<Self>) -> Cover {
        if key.is_empty() {
            return Cover::default();
        }
        self.cover(&format!("thumb/{key}"), cx)
    }

    pub(super) fn cover(&self, key: &str, cx: &Context<Self>) -> Cover {
        let path = self.covers.get(key).cloned();
        let watch = (path.is_none() && !key.is_empty() && self.cover_pool.is_some()).then(|| {
            let owner = cx.weak_entity();
            let key = key.to_owned();
            // Only request artwork that reaches the scroll viewport.
            canvas(
                move |bounds, window, cx| {
                    if bounds.intersects(&window.content_mask().bounds) {
                        let _ = owner.update(cx, |app, _| app.ensure_cover_key(&key));
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full()
            .into_any_element()
        });
        Cover { path, watch }
    }

    fn listen_button(&self, cx: &Context<Self>) -> Button {
        let active = Arc::ptr_eq(self.playback.queue.tracks(), &self.library.tracks)
            && self.playback.snap.current_track.is_some();
        let playing =
            active && (self.playback.snap.is_playing || self.playback.flow_refill.waiting);
        Button::new("listen")
            .primary()
            .rounded_full()
            .px_5()
            .h(px(38.))
            .icon(media_icon(
                if playing {
                    SVG_MEDIA_PAUSE
                } else {
                    SVG_MEDIA_PLAY
                },
                18.,
            ))
            .label(if playing {
                "Pause"
            } else if active {
                "Resume"
            } else {
                "Listen"
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if active {
                    this.play_or_toggle(true);
                } else {
                    this.play_from_visible(0);
                }
                cx.notify();
            }))
    }

    pub(super) fn render_track_row(
        &self,
        ix: usize,
        wide: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        self.render_track_row_cols(
            ix,
            TrackRowCols {
                separate_artist: false,
                show_album: wide,
                show_added: false,
                show_popularity: false,
            },
            cx,
        )
    }

    pub(super) fn render_track_row_cols(
        &self,
        ix: usize,
        cols: TrackRowCols,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let track = &self.library.tracks[ix];
        let is_current = if Arc::ptr_eq(self.playback.queue.tracks(), &self.library.tracks) {
            self.playback.queue.current_source_index() == Some(ix)
        } else {
            self.playback
                .snap
                .current_track
                .as_ref()
                .is_some_and(|t| t.id == track.id)
        };
        let playing = is_current && self.playback.snap.is_playing;
        let album_page = matches!(self.library.active_section, NavSection::Album(..));
        let dur = format_mm_ss(track.duration_secs);
        let is_liked = self.is_track_liked(&track.id);
        let like_pulse = self.track_like_pulse(&track.id);
        let track_for_like = track.clone();
        let theme = cx.theme();
        let list_active = theme.list_active;
        let list_hover = theme.list_hover;
        let primary = theme.primary;
        let fg = theme.foreground;
        let muted_fg = theme.muted_foreground;
        let heart_accent = like_color(cx);

        let album_link = div()
            .id(("track-album", ix))
            .truncate()
            .child(track.album.clone())
            .when_some(track.album_id, |link, id| {
                let title = track.album.to_string();
                let cov = track.cover_id.clone();
                link.hover(move |s| s.text_color(fg).underline())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.navigate_to(NavSection::Album(id, title.clone(), cov.clone()));
                        cx.notify();
                    }))
            });

        let make_artist_link = |inline_sub: bool| {
            div()
                .id(("track-artist", ix))
                .when(
                    inline_sub && !cols.show_album && !album_page && !track.album.is_empty(),
                    |link| link.flex_shrink_0().max_w(relative(0.55)),
                )
                .truncate()
                .child(track.artist.clone())
                .when_some(track.artist_id, |link, id| {
                    let name = track.artist.to_string();
                    link.text_color(if inline_sub {
                        fg.opacity(0.8)
                    } else {
                        fg.opacity(0.88)
                    })
                    .hover(move |s| s.text_color(fg).underline())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.navigate_to(NavSection::Artist(id, name.clone()));
                        cx.notify();
                    }))
                })
        };

        let mut album = Some(album_link);
        let subtitle = (!cols.separate_artist).then(|| {
            h_flex()
                .min_w_0()
                .gap_1p5()
                .text_sm()
                .text_color(muted_fg)
                .child(make_artist_link(true))
                .when(
                    !cols.show_album && !track.album.is_empty() && !album_page,
                    |row| row.child("·").children(album.take()),
                )
        });

        let like_btn = div()
            .id(("track-like", ix))
            .w(px(30.))
            .h(px(30.))
            .rounded_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .text_color(if is_liked {
                heart_accent
            } else {
                muted_fg.opacity(0.55)
            })
            .hover(move |s| {
                s.bg(list_hover)
                    .text_color(if is_liked { heart_accent } else { fg })
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_track_like(track_for_like.clone(), cx);
            }))
            .child(animated_heart(
                ("track-like-pop", like_pulse.unwrap_or(0)),
                is_liked,
                like_pulse,
                16.,
                30.,
                heart_accent,
            ));

        h_flex()
            .id(("track", ix))
            .w_full()
            .h(px(if cols.separate_artist { 56.0 } else { 60.0 }))
            .px_2p5()
            .rounded(px(9.0))
            .items_center()
            .gap_3()
            .cursor_pointer()
            .when(is_current, |el| el.bg(list_active))
            .hover(move |s| s.bg(list_hover))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.play_from_visible(ix);
                cx.notify();
            }))
            .child(
                div()
                    .w(px(26.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_sm()
                    .text_color(if is_current { primary } else { muted_fg })
                    .child(if album_page && playing {
                        playing_bars(primary, cx)
                    } else {
                        (ix + 1).to_string().into_any_element()
                    }),
            )
            .when(!album_page, |el| {
                el.child(render_track_cover(
                    self.thumbnail(&track.cover_id, cx),
                    if cols.separate_artist { 40. } else { 44. },
                    6.,
                    playing,
                    cx,
                ))
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .min_w_0()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .min_w_0()
                                    .text_size(px(15.))
                                    .font_weight(if is_current {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(if is_current { primary } else { fg })
                                    .truncate()
                                    .child(track.title.clone()),
                            )
                            .when(track.explicit, |r| r.child(explicit_mark(cx))),
                    )
                    .children(subtitle),
            )
            .child(like_btn)
            .when(cols.separate_artist, |row| {
                row.child(
                    div()
                        .w(relative(0.19))
                        .min_w_0()
                        .text_sm()
                        .text_color(muted_fg)
                        .child(make_artist_link(false)),
                )
            })
            .when(cols.show_album, |row| {
                row.child(
                    div()
                        .w(relative(if cols.separate_artist { 0.21 } else { 0.28 }))
                        .min_w_0()
                        .text_sm()
                        .text_color(muted_fg)
                        .children(album),
                )
            })
            .when(cols.show_added, |row| {
                row.child(
                    div()
                        .w(px(86.))
                        .flex_shrink_0()
                        .text_sm()
                        .text_color(muted_fg)
                        .child(track.added_at.clone()),
                )
            })
            .child(
                div()
                    .flex_shrink_0()
                    .w(px(48.))
                    .text_right()
                    .text_sm()
                    .text_color(muted_fg)
                    .child(dur),
            )
            .when(cols.show_popularity, |row| {
                row.child(popularity_bars(track.rank, cx))
            })
            .child(self.track_actions(track.clone(), None, Some(ix), cx))
    }
}

impl DeezerApp {
    fn media_card(
        &self,
        id: impl Into<ElementId>,
        card: HomeCard,
        width: f32,
        cx: &Context<Self>,
    ) -> AnyElement {
        let HomeCard {
            title,
            subtitle,
            detail,
            is_round,
            explicit,
            target,
            cover_key,
        } = card;
        let cover = self.cover(&cover_key, cx);
        let artwork = if is_round {
            render_round_avatar(cover, &title, width).into_any_element()
        } else {
            render_cover_art(cover, width, 12., cx).into_any_element()
        };
        let muted = cx.theme().muted_foreground;
        let primary = cx.theme().primary;
        v_flex()
            .id(id)
            .w(px(width))
            .flex_shrink_0()
            .gap_2p5()
            .cursor_pointer()
            .hover(move |el| el.text_color(primary))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_home_target(&target, cx);
                cx.notify();
            }))
            .child(artwork)
            .child(
                v_flex()
                    .w_full()
                    .gap_0p5()
                    .when(is_round, |el| el.text_center())
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap_1p5()
                            .when(is_round, |el| el.justify_center())
                            .child(
                                div()
                                    .min_w_0()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(title),
                            )
                            .when(explicit, |el| el.child(explicit_mark(cx))),
                    )
                    .when(!subtitle.is_empty(), |el| {
                        el.child(
                            div()
                                .w_full()
                                .text_sm()
                                .text_color(muted)
                                .truncate()
                                .child(subtitle),
                        )
                    })
                    .when(!detail.is_empty(), |el| {
                        el.child(
                            div()
                                .w_full()
                                .text_xs()
                                .text_color(muted)
                                .truncate()
                                .child(detail),
                        )
                    }),
            )
            .into_any_element()
    }
}

pub(super) fn render_round_avatar(cover: Cover, name: &str, size_px: f32) -> impl IntoElement {
    let avatar = Avatar::new().name(name.to_string()).with_size(px(size_px));
    div()
        .relative()
        .flex_shrink_0()
        .size(px(size_px))
        .children(cover.watch)
        .child(avatar.when_some(cover.path, |a, p| a.src(p)))
}

/// Renders square cover artwork with matching rounding on both container and `img`
/// (GPUI's `overflow_hidden` clips rectangularly, so `img` must carry its own `rounded`).
fn playing_bars(color: Hsla, cx: &App) -> AnyElement {
    let bars = h_flex().h(px(20.)).items_end().gap(px(2.));
    let draw = move |row: Div, phase: f32| {
        row.children([2., 3., 2., 4.].into_iter().enumerate().map(|(i, speed)| {
            let wave = (phase * std::f32::consts::TAU * speed + i as f32 * 1.8).sin();
            div()
                .w(px(3.))
                .h(px(12. + 7. * wave))
                .rounded_full()
                .bg(color)
        }))
    };
    if cx.reduce_motion() {
        return draw(bars, 0.).into_any_element();
    }
    bars.with_animation(
        "playing-bars",
        Animation::new(Duration::from_secs(2))
            .repeat()
            .with_max_fps(24.),
        draw,
    )
    .into_any_element()
}

pub(super) fn render_track_cover(
    cover: Cover,
    size: f32,
    radius: f32,
    playing: bool,
    cx: &App,
) -> Div {
    render_cover_art(cover, size, radius, cx).when(playing, |art| {
        art.child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(radius))
                .bg(black().opacity(0.52))
                .child(playing_bars(white(), cx)),
        )
    })
}

pub(super) fn render_cover_art(cover: Cover, size_px: f32, radius_px: f32, cx: &App) -> Div {
    let theme = cx.theme();
    let has_img = cover.path.is_some();
    let placeholder_color = theme.muted_foreground;
    div()
        .w(px(size_px))
        .h(px(size_px))
        .rounded(px(radius_px))
        .overflow_hidden()
        .bg(theme.muted)
        .when(!has_img, |el| el.border_1().border_color(theme.border))
        .flex_shrink_0()
        .relative()
        .children(cover.watch)
        .child(match cover.path {
            Some(p) => img(p)
                .size_full()
                .object_fit(ObjectFit::Cover)
                .rounded(px(radius_px))
                .into_any_element(),
            None => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::new(LucideIcon::Music)
                        .w(px((size_px * 0.34).clamp(16.0, 36.0)))
                        .h(px((size_px * 0.34).clamp(16.0, 36.0)))
                        .text_color(placeholder_color.opacity(0.6)),
                )
                .into_any_element(),
        })
}

pub(super) fn format_mm_ss(secs: u32) -> String {
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

#[cfg(test)]
mod tests {
    use super::{card_layout, like_heart_scale};

    #[test]
    fn grids_fit_the_available_width() {
        for width in [520., 602., 688., 1060., 1540.] {
            let (cols, size, gap) = card_layout(width);
            assert!(size >= 152.);
            assert!(size * cols as f32 + gap * (cols - 1) as f32 <= width);
        }
    }

    #[test]
    fn like_heart_scale_overshoots_and_settles() {
        assert!(like_heart_scale(0.0) < 0.7);
        assert!(like_heart_scale(0.28) > 1.25);
        assert!(like_heart_scale(0.58) < 1.0);
        assert!((like_heart_scale(1.0) - 1.0).abs() < 1e-5);
    }
}
