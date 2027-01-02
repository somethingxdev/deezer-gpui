use super::{
    SVG_MEDIA_NEXT, SVG_MEDIA_PAUSE, SVG_MEDIA_PLAY, SVG_MEDIA_PREV, animated_heart, format_mm_ss,
    like_color, media_icon, render_cover_art,
};
use crate::queue::Repeat;
use crate::{DeezerApp, NavSection};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::base::{
    Slider as BaseSlider, SliderIndicator, SliderThumb, SliderTrack, slider::SliderState,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    slider::Slider,
    spinner::Spinner,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

impl DeezerApp {
    /// Studio Console bottom player bar built on gpui-kit components & theme tokens:
    /// full-bleed edge-to-edge seek rail with progressive download buffer indicator along the top seam.
    pub(crate) fn render_player_bar(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lyrics_open = self.playback.lyrics.open;
        let player_w = f32::from(window.viewport_size().width)
            - if lyrics_open {
                0.
            } else {
                self.sidebar_width(window)
            };
        let compact = player_w < 1100.;
        let narrow = player_w < 830.;
        let icon_width = px(if narrow { 32. } else { 38. });
        let cur_track = self.playback.snap.current_track.as_deref().cloned();
        let cover_path = cur_track
            .as_ref()
            .map(|t| self.thumbnail(&t.cover_id, cx))
            .unwrap_or_default();
        let title = cur_track
            .as_ref()
            .map(|t| t.title.clone())
            .unwrap_or_else(|| SharedString::from("Nothing playing"));
        let artist = cur_track
            .as_ref()
            .map(|t| t.artist.clone())
            .unwrap_or_else(|| SharedString::from("Pick a track or start Flow"));
        let cur_artist_id = cur_track.as_ref().and_then(|t| t.artist_id);
        let is_liked = cur_track
            .as_ref()
            .is_some_and(|t| self.is_track_liked(&t.id));
        let like_pulse = cur_track
            .as_ref()
            .and_then(|t| self.track_like_pulse(&t.id));

        let preferred = if self.playback.prefer_flac {
            "FLAC"
        } else {
            "320k"
        };
        let current = match self.playback.snap.format_badge.as_ref() {
            "MP3_320" => "320k",
            "MP3_128" => "128k",
            other => other,
        };
        let format_pill = if current.is_empty() {
            preferred.to_owned()
        } else if !compact && self.playback.snap.sample_rate_hz > 0 {
            format!(
                "{current} · {:.1} kHz",
                self.playback.snap.sample_rate_hz as f32 / 1000.0
            )
        } else {
            current.to_owned()
        };
        let mut quality_hint = format!("Next downloads: {preferred}. Click to switch.");
        if !current.is_empty() {
            quality_hint = format!("Now playing: {current}. {quality_hint}");
        }

        let elapsed = format_mm_ss(
            if self.playback.seeking_play == Some(self.playback.snap.play_id) {
                (self.seek_slider.read(cx).percentage().end * self.playback.snap.duration_secs)
                    as u32
            } else {
                self.playback.snap.position_secs as u32
            },
        );
        let total = format_mm_ss(self.playback.snap.duration_secs as u32);
        let buffered_ratio = self.playback.snap.buffered_ratio.clamp(0.0, 1.0);
        let is_playing = self.playback.snap.is_playing || self.playback.flow_refill.waiting;
        let is_busy = self.playback.snap.is_loading
            || self.playback.snap.is_buffering
            || self.playback.flow_refill.waiting;
        let is_muted = self.playback.volume == 0.0;
        let volume_icon = if is_muted {
            LucideIcon::VolumeX
        } else if self.playback.volume < 0.5 {
            LucideIcon::Volume1
        } else {
            LucideIcon::Volume2
        };
        let lossless = self.auth.session.as_ref().is_some_and(|s| s.can_lossless);
        let shuffled = self.playback.queue.order().is_some();
        let repeat = self.playback.queue.repeat;
        let repeat_hint = match repeat {
            Repeat::Off => "Repeat off. Click to repeat queue",
            Repeat::All => "Repeating queue. Click to repeat track",
            Repeat::One => "Repeating track. Click to turn off",
        };

        let heart_accent = like_color(cx);
        let theme = cx.theme();
        let is_dark = theme.mode.is_dark();
        let fg = theme.foreground;
        let muted_fg = theme.muted_foreground;

        v_flex()
            .size_full()
            .bg(theme.sidebar)
            .flex_shrink_0()
            .child(render_studio_seek_rail(
                &self.seek_slider,
                &self.seek_focus,
                buffered_ratio,
                cx,
            ))
            .child(
                h_flex()
                    .flex_1()
                    .w_full()
                    .px(px(if compact { 12. } else { 24. }))
                    .pb(px(4.0))
                    .items_center()
                    .justify_between()
                    .gap(px(if compact { 8. } else { 20. }))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(px(if narrow { 8. } else { 16. }))
                            .child(
                                div()
                                    .id("now-playing")
                                    .when_some(
                                        cur_track.as_ref().and_then(|t| {
                                            t.album_id.map(|id| {
                                                NavSection::Album(
                                                    id,
                                                    t.album.to_string(),
                                                    t.cover_id.clone(),
                                                )
                                            })
                                        }),
                                        |el, section| {
                                            el.cursor_pointer().on_click(cx.listener(
                                                move |this, _, _, cx| {
                                                    this.navigate_to(section.clone());
                                                    cx.notify();
                                                },
                                            ))
                                        },
                                    )
                                    .child(render_cover_art(
                                        cover_path,
                                        if compact { 48. } else { 56. },
                                        9.,
                                        cx,
                                    )),
                            )
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap(px(if narrow { 4. } else { 12. }))
                                    .child(
                                        v_flex()
                                            .min_w_0()
                                            .gap_0p5()
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .text_base()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(fg)
                                                    .truncate()
                                                    .child(title),
                                            )
                                            .child(
                                                h_flex()
                                                    .items_center()
                                                    .gap_2()
                                                    .min_w_0()
                                                    .child({
                                                        div()
                                                            .id("player-artist-link")
                                                            .text_sm()
                                                            .text_color(muted_fg)
                                                            .truncate()
                                                            .when_some(cur_artist_id, |el, id| {
                                                                let name = artist.to_string();
                                                                el.cursor_pointer()
                                                                    .hover(move |s| {
                                                                        s.text_color(fg).underline()
                                                                    })
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            this.navigate_to(
                                                                                NavSection::Artist(
                                                                                    id,
                                                                                    name.clone(),
                                                                                ),
                                                                            );
                                                                            cx.notify();
                                                                        },
                                                                    ))
                                                            })
                                                            .child(artist)
                                                    })
                                                    .when(is_busy, |el| {
                                                        el.child(Spinner::new().xsmall())
                                                    }),
                                            ),
                                    )
                                    .when_some(cur_track, |row, track| {
                                        let add =
                                            track.id.parse::<u64>().ok().filter(|&id| id > 0).map(
                                                |id| self.playlist_button(id, track.clone(), cx),
                                            );
                                        row.child(
                                            h_flex()
                                                .flex_shrink_0()
                                                .items_center()
                                                .when(narrow, |actions| actions.flex_col())
                                                .child(
                                                    Button::new("btn-player-like")
                                                        .ghost()
                                                        .rounded_full()
                                                        .p_0()
                                                        .w(px(36.0))
                                                        .h(px(36.0))
                                                        .flex_shrink_0()
                                                        .when(is_liked, |b| {
                                                            b.text_color(heart_accent)
                                                        })
                                                        .child(animated_heart(
                                                            (
                                                                "player-like-pop",
                                                                like_pulse.unwrap_or(0),
                                                            ),
                                                            is_liked,
                                                            like_pulse,
                                                            19.0,
                                                            36.0,
                                                            heart_accent,
                                                        ))
                                                        .accessibility_label(if is_liked {
                                                            "Remove from favorite tracks"
                                                        } else {
                                                            "Add to favorite tracks"
                                                        })
                                                        .tooltip(if is_liked {
                                                            "Remove from favorite tracks"
                                                        } else {
                                                            "Add to favorite tracks"
                                                        })
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.toggle_track_like(
                                                                    track.clone(),
                                                                    cx,
                                                                );
                                                            },
                                                        )),
                                                )
                                                .children(add),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(if compact { 8. } else { 14. }))
                            .flex_shrink_0()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(if compact { 4. } else { 8. }))
                                    .child(
                                        Button::new("shuffle")
                                            .ghost()
                                            .rounded_full()
                                            .p_0()
                                            .w(icon_width)
                                            .h(px(38.0))
                                            .selected(shuffled)
                                            .when(shuffled, |b| b.text_color(theme.primary))
                                            .child(
                                                Icon::new(LucideIcon::Shuffle).with_size(px(19.0)),
                                            )
                                            .accessibility_label("Shuffle queue")
                                            .tooltip(if shuffled {
                                                "Original order"
                                            } else {
                                                "Shuffle queue"
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_shuffle();
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("btn-prev")
                                            .ghost()
                                            .rounded_full()
                                            .p_0()
                                            .w(px(if narrow { 36. } else { 42. }))
                                            .h(px(42.0))
                                            .child(media_icon(SVG_MEDIA_PREV, 22.0))
                                            .accessibility_label("Previous track")
                                            .tooltip("Previous track")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.play_prev();
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("btn-play-pause")
                                            .primary()
                                            .when(is_dark, |b| b.bg(white()))
                                            .rounded_full()
                                            .p_0()
                                            .w(px(48.0))
                                            .h(px(48.0))
                                            .child(media_icon(
                                                if is_playing {
                                                    SVG_MEDIA_PAUSE
                                                } else {
                                                    SVG_MEDIA_PLAY
                                                },
                                                24.0,
                                            ))
                                            .accessibility_label(if is_playing {
                                                "Pause"
                                            } else {
                                                "Play"
                                            })
                                            .tooltip(if is_playing {
                                                "Pause"
                                            } else if self.playback.snap.needs_reload {
                                                "Retry loading"
                                            } else {
                                                "Play"
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.play_or_toggle(true);
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("btn-next")
                                            .ghost()
                                            .rounded_full()
                                            .p_0()
                                            .w(px(if narrow { 36. } else { 42. }))
                                            .h(px(42.0))
                                            .child(media_icon(SVG_MEDIA_NEXT, 22.0))
                                            .accessibility_label("Next track")
                                            .tooltip("Next track")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.play_next();
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("repeat")
                                            .ghost()
                                            .rounded_full()
                                            .p_0()
                                            .w(icon_width)
                                            .h(px(38.0))
                                            .selected(repeat != Repeat::Off)
                                            .when(repeat != Repeat::Off, |b| {
                                                b.text_color(theme.primary)
                                            })
                                            .child(
                                                Icon::new(if repeat == Repeat::One {
                                                    LucideIcon::Repeat1
                                                } else {
                                                    LucideIcon::Repeat
                                                })
                                                .with_size(px(19.0)),
                                            )
                                            .accessibility_label(repeat_hint)
                                            .tooltip(repeat_hint)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.cycle_repeat();
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_1()
                                    .text_sm()
                                    .flex_shrink_0()
                                    .when(narrow, |time| time.flex_col().gap_0())
                                    .child(div().text_color(fg.opacity(0.85)).child(elapsed))
                                    .when(!narrow, |time| {
                                        time.child(
                                            div().text_color(muted_fg.opacity(0.6)).child("/"),
                                        )
                                    })
                                    .child(div().text_color(muted_fg).child(total)),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .justify_end()
                            .when(compact, |zone| zone.flex_none())
                            .gap(px(if compact { 2. } else { 8. }))
                            .child(
                                Button::new("player-lyrics")
                                    .ghost()
                                    .rounded_full()
                                    .p_0()
                                    .w(icon_width)
                                    .h(px(38.0))
                                    .selected(lyrics_open)
                                    .disabled(self.playback.snap.current_track.is_none())
                                    .when(lyrics_open, |b| b.text_color(theme.primary))
                                    .child(Icon::new(LucideIcon::MicVocal).with_size(px(19.0)))
                                    .accessibility_label("Lyrics")
                                    .tooltip(super::shortcuts::shortcut_label("Lyrics (Ctrl+L)"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_lyrics(window, cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("player-queue")
                                    .ghost()
                                    .rounded_full()
                                    .p_0()
                                    .w(icon_width)
                                    .h(px(38.0))
                                    .selected(self.queue_open)
                                    .when(self.queue_open, |b| b.text_color(theme.primary))
                                    .child(Icon::new(LucideIcon::ListMusic).with_size(px(19.0)))
                                    .accessibility_label("Playback queue")
                                    .tooltip("Playback queue")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_queue(window, cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("player-equalizer")
                                    .ghost()
                                    .rounded_full()
                                    .p_0()
                                    .w(icon_width)
                                    .h(px(38.))
                                    .selected(self.playback.equalizer.enabled)
                                    .when(self.playback.equalizer.enabled, |b| {
                                        b.text_color(theme.primary)
                                    })
                                    .child(
                                        Icon::new(LucideIcon::SlidersVertical).with_size(px(19.)),
                                    )
                                    .accessibility_label("Equalizer")
                                    .tooltip(super::shortcuts::shortcut_label("Equalizer (Ctrl+E)"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.show_equalizer(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("btn-player-quality")
                                    .secondary()
                                    .small()
                                    .rounded(px(7.))
                                    .text_color(theme.primary)
                                    .label(format_pill)
                                    .disabled(!lossless)
                                    .tooltip(if lossless {
                                        quality_hint
                                    } else {
                                        "FLAC unavailable for this account".into()
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.playback.prefer_flac = !this.playback.prefer_flac;
                                        App::notify(cx, this.player.entity_id());
                                    })),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        Button::new("btn-mute")
                                            .ghost()
                                            .rounded_full()
                                            .p_0()
                                            .w(icon_width)
                                            .h(px(38.0))
                                            .child(Icon::new(volume_icon).with_size(px(19.0)))
                                            .accessibility_label(if is_muted {
                                                "Unmute"
                                            } else {
                                                "Mute"
                                            })
                                            .tooltip(if is_muted { "Unmute" } else { "Mute" })
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.toggle_mute(window, cx);
                                            })),
                                    )
                                    .child(
                                        div().w(px(if compact { 72. } else { 124. })).child(
                                            Slider::new(&self.volume_slider)
                                                .accessibility_label("Volume"),
                                        ),
                                    ),
                            ),
                    ),
            )
    }
}

/// Theme-synced full-bleed Studio Console seek rail built on `gpui_kit::base::Slider`
/// displaying the sequential download buffer segment right beneath the played progress.
fn render_studio_seek_rail(
    state: &Entity<SliderState>,
    focus: &FocusHandle,
    buffered_ratio: f32,
    cx: &App,
) -> impl IntoElement {
    let pct = state.read(cx).percentage();
    let end = pct.end.clamp(0.0, 1.0);
    let buf = buffered_ratio.max(end).clamp(0.0, 1.0);
    let theme = cx.theme();

    BaseSlider::new(state)
        .track_focus(focus)
        .accessibility_label("Seek")
        .w_full()
        .flex()
        .items_start()
        .child(
            SliderTrack::new(state)
                .w_full()
                .h(px(12.0))
                .cursor_pointer()
                .flex()
                .items_start()
                .child(
                    SliderIndicator::new(state)
                        .relative()
                        .w_full()
                        .h(px(4.0))
                        .bg(theme.border)
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .left_0()
                                .right(relative(1.0 - buf))
                                .bg(theme.muted_foreground.opacity(0.35)),
                        )
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .left_0()
                                .right(relative(1.0 - end))
                                .bg(theme.slider_bar),
                        )
                        .child(
                            SliderThumb::new(state)
                                .absolute()
                                .top(px(-3.0))
                                .left(relative(end))
                                .ml(px(-5.0))
                                .w(px(10.0))
                                .h(px(10.0))
                                .rounded_full()
                                .bg(theme.slider_thumb),
                        ),
                ),
        )
}
