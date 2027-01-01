use super::render_cover_art;
use crate::{DeezerApp, deezer::Lyrics, state::LyricsStatus};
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
    pub(super) fn toggle_lyrics(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.playback.snap.current_track.is_some() {
            self.playback.lyrics.open = !self.playback.lyrics.open;
            self.playback.lyrics.reading = false;
            window.blur(cx);
            self.sync_lyrics(cx);
        }
    }

    pub(crate) fn render_lyrics(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Some(track) = &self.playback.snap.current_track else {
            return div();
        };
        let width = f32::from(window.viewport_size().width);
        let height = f32::from(window.viewport_size().height) - super::PLAYER_HEIGHT;
        let side = (width * 0.31).min(height * 0.59).min(510.);
        let margin = (width * 0.065).min(144.);
        let font = (width * 0.028).clamp(25., 48.);
        let cover = self.cover(&track.cover_id, cx);
        let tint = if cx.theme().mode.is_dark() {
            cx.theme().secondary
        } else {
            let color = cover.path.as_ref().and_then(|path| {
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
            });
            color.unwrap_or(cx.theme().secondary)
        };
        let theme = cx.theme();
        let fg = theme.foreground;
        let bg = theme.background;
        let state = &self.playback.lyrics;
        let body = match &state.status {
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
        };
        h_flex()
            .relative()
            .size_full()
            .overflow_hidden()
            .items_center()
            .bg(bg)
            .text_color(fg)
            .px(px(margin))
            .gap(px(margin))
            .child(div().absolute().inset_0().bg(linear_gradient(
                90.,
                linear_color_stop(tint.opacity(0.20), 0.),
                linear_color_stop(tint.opacity(0.), 0.45),
            )))
            .child(
                v_flex()
                    .w(px(side))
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
                            .text_size(px((side * 0.072).clamp(20., 32.)))
                            .font_weight(FontWeight::BOLD)
                            .truncate()
                            .child(track.title.clone()),
                    )
                    .child(
                        div()
                            .text_size(px((side * 0.055).clamp(16., 24.)))
                            .text_color(fg.opacity(0.8))
                            .truncate()
                            .child(track.artist.clone()),
                    ),
            )
            .child(body)
            .child(
                h_flex()
                    .absolute()
                    .top_4()
                    .right_4()
                    .gap_2()
                    .when(state.reading, |row| {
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
                        Button::new("close-lyrics")
                            .ghost()
                            .rounded_full()
                            .icon(IconName::X)
                            .tooltip("Close lyrics (Esc)")
                            .accessibility_label("Close lyrics")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_lyrics(window, cx);
                                cx.notify();
                            })),
                    ),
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
