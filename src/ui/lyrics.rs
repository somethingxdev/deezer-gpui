use super::{player::icon_button, render_cover_art};
use crate::{DeezerApp, PlayerView, deezer::Lyrics, state::LyricsStatus};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    spinner::Spinner,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::time::{Duration, Instant};

// Sample the decoded GPUI image (BGRA), favouring pixels with a distinct hue.
fn artwork_color(bytes: &[u8]) -> Hsla {
    let mut sum = [0f32; 3];
    let mut total = 0.;
    let pixels = bytes.as_chunks::<4>().0;
    for &[b, g, r, _] in pixels.iter().step_by((pixels.len() / 1024).max(1)) {
        let weight = f32::from(r.max(g).max(b) - r.min(g).min(b)) + 1.;
        for (sum, channel) in sum.iter_mut().zip([r, g, b]) {
            *sum += f32::from(channel) * weight;
        }
        total += weight;
    }
    let [r, g, b] = sum.map(|v| v / (total.max(1.) * 255.));
    let color = Hsla::from(Rgba { r, g, b, a: 1. });
    hsla(color.h, (color.s * 1.4).min(0.8), 0.48, 1.)
}

#[derive(Default)]
struct LyricsScroll {
    handle: ScrollHandle,
    target: Option<Pixels>,
    glide: Option<(Instant, Pixels)>,
    size: Size<Pixels>,
}

impl LyricsScroll {
    fn follow(&mut self, index: usize, window: &Window, reduce_motion: bool) {
        // GPUI measures wrapped rows during layout, one frame after a resize.
        if self.size != window.viewport_size() {
            self.size = window.viewport_size();
            self.target = None;
            window.request_animation_frame();
            return;
        }
        let Some(row) = self.handle.bounds_for_item(index + 1) else {
            return;
        };
        let view = self.handle.bounds();
        let target = (view.top() + view.size.height * 0.35 - row.center().y)
            .clamp(-self.handle.max_offset().y, px(0.));
        if self.target != Some(target) {
            let from = self.handle.offset().y;
            self.glide = (self.target.is_some()
                && !reduce_motion
                && (target - from).abs() < view.size.height)
                .then(|| (Instant::now(), from));
            self.target = Some(target);
        }
        let mut y = target;
        if let Some((start, from)) = self.glide {
            let t = start.elapsed().as_secs_f32() / 0.32;
            if t < 1. {
                y += (from - target) * (1. - t).powi(3);
                window.request_animation_frame();
            } else {
                self.glide = None;
            }
        }
        self.handle.set_offset(point(px(0.), y));
    }
}

impl DeezerApp {
    pub(super) fn show_player_view(
        &mut self,
        view: PlayerView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if view != PlayerView::Library && self.playback.snap.current_track.is_none() {
            return;
        }
        self.playback.view = view;
        self.playback.lyrics.reading = false;
        window.blur(cx);
        self.sync_lyrics(cx);
        cx.notify();
    }

    pub(super) fn toggle_lyrics(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = if self.playback.view == PlayerView::Lyrics {
            PlayerView::Cover
        } else {
            PlayerView::Lyrics
        };
        self.show_player_view(view, window, cx);
    }

    pub(crate) fn render_now_playing(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Some(track) = &self.playback.snap.current_track else {
            return div();
        };
        let width = f32::from(window.viewport_size().width);
        let height = f32::from(window.viewport_size().height) - super::PLAYER_HEIGHT;
        let lyrics_open = self.playback.view == PlayerView::Lyrics;
        let side = if lyrics_open {
            (width * 0.32).min(height * 0.55).min(510.)
        } else {
            (height - 210.).clamp(170., 660.).min(width * 0.64)
        };
        let margin = (width * 0.065).min(144.);
        let font = (width * 0.028).clamp(25., 48.);
        let cover = self.cover(&track.cover_id, cx);
        let tint = cover
            .path
            .as_ref()
            .and_then(|path| {
                self.image_cache.update(cx, |cache, cx| {
                    let image = cache
                        .load(&Resource::Path(path.as_path().into()), window, cx)?
                        .ok()?;
                    let bytes = image.as_bytes(0)?;
                    let tint = window.use_keyed_state(("lyrics-tint", image.id.0), cx, |_, _| {
                        artwork_color(bytes)
                    });
                    Some(*tint.read(cx))
                })
            })
            .unwrap_or(cx.theme().primary);
        let fg = cx.theme().foreground;
        let bg = cx.theme().background;
        let state = &self.playback.lyrics;
        let body = lyrics_open.then(|| match &state.status {
            LyricsStatus::Loading => h_flex()
                .gap_3()
                .child(Spinner::new())
                .child("Loading lyrics…"),
            LyricsStatus::Missing => div()
                .text_size(px(font * 0.78))
                .font_weight(FontWeight::SEMIBOLD)
                .child("No lyrics available for this track."),
            LyricsStatus::Failed => v_flex()
                .items_start()
                .gap_4()
                .child("Couldn’t load lyrics.")
                .child(
                    Button::new("retry-lyrics")
                        .secondary()
                        .label("Try again")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.playback.lyrics.retry();
                            this.sync_lyrics(cx);
                            cx.notify();
                        })),
                ),
            LyricsStatus::Ready(lyrics) => self.lyric_lines(lyrics, font, bg, window, cx),
        });
        let theme = cx.theme();
        let fullscreen = window.is_fullscreen();
        let toolbar = h_flex()
            .flex_shrink_0()
            .items_center()
            .px_5()
            .h(px(60.))
            .gap_2()
            .child(
                icon_button(
                    "close-now-playing",
                    IconName::ChevronDown,
                    "Back to library (Esc)",
                )
                .on_click(
                    cx.listener(|this, _, w, cx| this.show_player_view(PlayerView::Library, w, cx)),
                ),
            )
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Now playing"),
            )
            .child(div().flex_1())
            .when(lyrics_open && state.reading, |row| {
                row.child(
                    Button::new("follow-lyrics")
                        .secondary()
                        .rounded_full()
                        .label("Back to current line")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.playback.lyrics.reading = false;
                            cx.notify();
                        })),
                )
            })
            .child(
                Button::new("lyrics")
                    .ghost()
                    .rounded_full()
                    .icon(IconName::MicVocal)
                    .label("Lyrics")
                    .tooltip(super::shortcuts::shortcut_label("Lyrics (Ctrl+L)"))
                    .when(lyrics_open, |b| {
                        b.bg(theme.secondary).text_color(theme.primary)
                    })
                    .on_click(cx.listener(|this, _, w, cx| this.toggle_lyrics(w, cx))),
            )
            .child(
                icon_button("open-mini", IconName::PictureInPicture2, "Mini player")
                    .on_click(cx.listener(|this, _, w, cx| this.open_mini(w, cx))),
            )
            .child(
                icon_button(
                    "toggle-fullscreen",
                    if fullscreen {
                        IconName::Minimize2
                    } else {
                        IconName::Maximize2
                    },
                    if fullscreen {
                        "Exit full screen"
                    } else {
                        "Full screen"
                    },
                )
                .on_click(|_, w, _| w.toggle_fullscreen()),
            );
        v_flex()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(bg)
            .text_color(fg)
            .child(div().absolute().inset_0().bg(linear_gradient(
                if lyrics_open { 90. } else { 165. },
                linear_color_stop(
                    tint.opacity(if theme.mode.is_dark() { 0.32 } else { 0.22 }),
                    0.,
                ),
                linear_color_stop(tint.opacity(0.), if lyrics_open { 0.50 } else { 1. }),
            )))
            .child(toolbar)
            .when_some(self.playback.snap.error.clone(), |el, err| {
                el.child(div().px_5().text_sm().child(err))
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_center()
                    .justify_center()
                    .px(px(margin))
                    .gap(px(margin))
                    .child(
                        v_flex()
                            .w(px(if lyrics_open {
                                side
                            } else {
                                (width - margin * 2.).min(760.)
                            }))
                            .when(!lyrics_open, |col| col.items_center().text_center())
                            .pb_4()
                            .flex_shrink_0()
                            .gap_1()
                            .child(
                                div()
                                    .rounded(px(16.))
                                    .shadow_xl()
                                    .mb_4()
                                    .child(render_cover_art(cover, side, 16., cx)),
                            )
                            .child(
                                div()
                                    .max_w_full()
                                    .text_size(px((side * 0.072).clamp(20., 32.)))
                                    .font_weight(FontWeight::BOLD)
                                    .truncate()
                                    .child(track.title.clone()),
                            )
                            .child(
                                div()
                                    .max_w_full()
                                    .text_size(px((side * 0.055).clamp(16., 24.)))
                                    .text_color(fg.opacity(0.8))
                                    .truncate()
                                    .child(track.artist.clone()),
                            ),
                    )
                    .children(body),
            )
    }

    fn lyric_lines(
        &self,
        lyrics: &Lyrics,
        font: f32,
        bg: Hsla,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &self.playback.lyrics;
        let synced = lyrics
            .lines
            .first()
            .is_some_and(|line| line.start_ms.is_some());
        let play_id = self.playback.snap.play_id;
        let scroll = window.use_keyed_state(("lyric-scroll", play_id), cx, |_, _| {
            LyricsScroll::default()
        });
        let handle = scroll.update(cx, |scroll, cx| {
            if synced && !state.reading {
                scroll.follow(state.active.unwrap_or(0), window, cx.reduce_motion());
            }
            scroll.handle.clone()
        });
        let fg = cx.theme().foreground;
        let lines = lyrics.lines.iter().enumerate().map(|(index, line)| {
            let active = state.active == Some(index);
            let opacity = if active || !synced {
                1.
            } else if state.reading {
                0.74
            } else if Some(index) < state.active {
                0.55
            } else {
                0.64
            };
            div()
                .id(("lyric", index))
                .w_full()
                .flex_shrink_0()
                .py(px(font * 0.29))
                .text_size(px(font))
                .line_height(px(font * 1.23))
                .font_weight(FontWeight::BOLD)
                .text_color(fg.opacity(opacity))
                .when_some(line.start_ms, |row, ms| {
                    row.cursor_pointer()
                        .hover(move |s| s.text_color(fg.opacity(if active { 1. } else { 0.85 })))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.playback.snap.play_id == play_id {
                                this.playback.lyrics.reading = false;
                                this.playback.lyrics.active = Some(index);
                                this.seek(Duration::from_millis(ms));
                                cx.notify();
                            }
                        }))
                })
                .child(if synced && line.text.is_empty() {
                    "•••".into()
                } else {
                    line.text.clone()
                })
        });
        let list = v_flex()
            .id("lyrics-list")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&handle)
            .when(synced, |list| {
                list.on_scroll(cx.listener(|this, _, _, cx| {
                    if !this.playback.lyrics.reading {
                        this.playback.lyrics.reading = true;
                        cx.notify();
                    }
                }))
            })
            .child(
                div()
                    .flex_shrink_0()
                    .h(relative(if synced { 0.35 } else { 0.14 })),
            )
            .children(lines)
            .when(!lyrics.credits.is_empty(), |list| {
                list.child(
                    div()
                        .mt_6()
                        .text_sm()
                        .text_color(fg.opacity(0.76))
                        .child(lyrics.credits.clone()),
                )
            })
            .child(
                div()
                    .flex_shrink_0()
                    .h(relative(if synced { 0.65 } else { 0.14 })),
            );
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(list)
            .children([true, false].map(|top| {
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .when(top, |el| el.top_0())
                    .when(!top, |el| el.bottom_0())
                    .h(relative(0.13))
                    .bg(linear_gradient(
                        if top { 180. } else { 0. },
                        linear_color_stop(bg, 0.),
                        linear_color_stop(bg.opacity(0.), 1.),
                    ))
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::artwork_color;

    #[test]
    fn tint_reads_bgra_and_favors_color_over_neutral_pixels() {
        let tint = artwork_color(&[0, 0, 255, 255, 50, 50, 50, 255, 220, 220, 220, 255]);
        assert!(tint.h.abs() < 0.01 && tint.s > 0.7);
        assert!(artwork_color(&[128, 128, 128, 255]).s < 0.01);
    }
}
