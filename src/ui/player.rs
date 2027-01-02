use super::{
    SVG_MEDIA_NEXT, SVG_MEDIA_PAUSE, SVG_MEDIA_PLAY, SVG_MEDIA_PREV, animated_heart, format_mm_ss,
    like_color, media_icon, render_cover_art,
};
use crate::{DeezerApp, NavSection, PlayerView, Track, queue::Repeat};
use gpui_kit::assets::IconName as Glyph;
use gpui_kit::base::{
    Slider as BaseSlider, SliderIndicator, SliderThumb, SliderTrack, slider::SliderState,
};
use gpui_kit::component::{
    ActiveTheme as _, Icon, Side, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
    slider::Slider,
    spinner::Spinner,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

pub(super) fn icon_button(id: &'static str, icon: Glyph, label: &'static str) -> Button {
    Button::new(id)
        .ghost()
        .rounded_full()
        .p_0()
        .size(px(34.))
        .child(Icon::new(icon).with_size(px(18.)))
        .accessibility_label(label)
        .tooltip(label)
}

impl DeezerApp {
    pub(super) fn transport(&self, mini: bool, cx: &Context<Self>) -> Div {
        let snap = &self.playback.snap;
        let playing = snap.is_playing || self.playback.flow_refill.waiting;
        let label = if playing {
            "Pause"
        } else if snap.needs_reload {
            "Retry loading"
        } else {
            "Play"
        };
        let side = if mini { 32. } else { 38. };
        let skip = |id, label: &'static str, svg, action: fn(&mut Self)| {
            Button::new(id)
                .ghost()
                .rounded_full()
                .p_0()
                .size(px(side))
                .child(media_icon(svg, if mini { 18. } else { 21. }))
                .tooltip(label)
                .accessibility_label(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    action(this);
                    cx.notify();
                }))
        };
        h_flex()
            .items_center()
            .gap(px(if mini { 2. } else { 8. }))
            .flex_shrink_0()
            .child(skip(
                "btn-prev",
                "Previous track",
                SVG_MEDIA_PREV,
                Self::play_prev,
            ))
            .child(
                Button::new("btn-play-pause")
                    .primary()
                    .rounded_full()
                    .p_0()
                    .when(cx.theme().mode.is_dark(), |b| b.bg(white()))
                    .size(px(if mini { 38. } else { 46. }))
                    .child(media_icon(
                        if playing {
                            SVG_MEDIA_PAUSE
                        } else {
                            SVG_MEDIA_PLAY
                        },
                        if mini { 19. } else { 23. },
                    ))
                    .accessibility_label(label)
                    .tooltip(label)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.play_or_toggle(true);
                        cx.notify();
                    })),
            )
            .child(skip(
                "btn-next",
                "Next track",
                SVG_MEDIA_NEXT,
                Self::play_next,
            ))
    }

    fn player_track(&self, track: &Track, cx: &Context<Self>) -> Div {
        let fg = cx.theme().foreground;
        let album = track
            .album_id
            .map(|id| NavSection::Album(id, track.album.to_string(), track.cover_id.clone()));
        let artist = track
            .artist_id
            .map(|id| NavSection::Artist(id, track.artist.to_string()));
        let link = |id: &'static str, text: SharedString, section| {
            div()
                .id(id)
                .truncate()
                .child(text)
                .when_some(section, |el, section: NavSection| {
                    el.cursor_pointer()
                        .hover(move |el| el.underline().text_color(fg))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.navigate_to(section.clone());
                            cx.notify();
                        }))
                })
        };
        h_flex()
            .min_w_0()
            .gap_3()
            .items_center()
            .child(
                Button::new("now-playing")
                    .ghost()
                    .p_0()
                    .size(px(50.))
                    .rounded(px(8.))
                    .tooltip("Now playing")
                    .accessibility_label("Open Now Playing")
                    .child(render_cover_art(
                        self.thumbnail(&track.cover_id, cx),
                        50.,
                        8.,
                        cx,
                    ))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.show_player_view(PlayerView::Cover, window, cx)
                    })),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        link("player-title", track.title.clone(), album)
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(
                        link("player-artist", track.artist.clone(), artist)
                            .text_sm()
                            .text_color(cx.theme().muted_foreground),
                    ),
            )
    }

    fn quality(&self) -> String {
        let snap = &self.playback.snap;
        let format = match snap.format_badge.as_ref() {
            "MP3_320" => "320k",
            "MP3_128" => "128k",
            "" => return String::new(),
            other => other,
        };
        if snap.sample_rate_hz > 0 {
            format!("{format} · {:.1} kHz", snap.sample_rate_hz as f32 / 1000.)
        } else {
            format.to_owned()
        }
    }

    fn player_menu(&self, compact: bool, cx: &Context<Self>) -> impl IntoElement {
        let owner = cx.weak_entity();
        let track = self.playback.snap.current_track.clone();
        let view = self.playback.view;
        let shuffle = self.playback.queue.order().is_some();
        let repeat = self.playback.queue.repeat;
        let quality = self.quality();
        let lossless = self.auth.session.as_ref().is_some_and(|s| s.can_lossless);
        let flac = self.playback.prefer_flac && lossless;
        let eq = self.playback.equalizer.enabled;
        let busy = self.library.loading_playlists || self.library.saving_playlist;
        icon_button("player-more", Glyph::Ellipsis, "More playback options")
            .when(shuffle || repeat != Repeat::Off, |b| {
                b.text_color(cx.theme().primary)
            })
            .dropdown_menu_with_anchor(Anchor::BottomRight, move |mut menu, _, _| {
                let action =
                    |label: &'static str,
                     icon,
                     run: fn(&mut Self, &mut Window, &mut Context<Self>)| {
                        let owner = owner.clone();
                        PopupMenuItem::new(label)
                            .icon(icon)
                            .on_click(move |_, window, cx| {
                                let _ = owner.update(cx, |this, cx| {
                                    run(this, window, cx);
                                    cx.notify();
                                });
                            })
                    };
                if let Some(track) = &track {
                    if view == PlayerView::Library {
                        menu = menu
                            .item(action("Now playing", Glyph::Maximize2, |app, w, cx| {
                                app.show_player_view(PlayerView::Cover, w, cx)
                            }))
                            .item(action("Lyrics", Glyph::MicVocal, Self::toggle_lyrics))
                            .item(action(
                                "Mini player",
                                Glyph::PictureInPicture2,
                                Self::open_mini,
                            ));
                    }
                    let track_id = track.id.parse::<u64>().ok().filter(|id| *id != 0);
                    if let Some(id) = track_id {
                        menu = menu.item(Self::track_radio_item(owner.clone(), id, track));
                    }
                    if compact && let Some(id) = track_id {
                        let track = track.clone();
                        let owner = owner.clone();
                        menu = menu.item(
                            PopupMenuItem::new("Add to playlist…")
                                .icon(Glyph::Plus)
                                .disabled(busy)
                                .on_click(move |_, w, cx| {
                                    let _ = owner.update(cx, |this, cx| {
                                        this.pick_playlist(id, (*track).clone(), w, cx)
                                    });
                                }),
                        );
                    }
                    menu = menu.separator();
                }
                let repeat_label = match repeat {
                    Repeat::Off => "Repeat: off",
                    Repeat::All => "Repeat: all",
                    Repeat::One => "Repeat: one",
                };
                menu.check_side(Side::Right)
                    .item(
                        action("Shuffle", Glyph::Shuffle, |app, _, _| app.toggle_shuffle())
                            .checked(shuffle),
                    )
                    .item(action(
                        repeat_label,
                        if repeat == Repeat::One {
                            Glyph::Repeat1
                        } else {
                            Glyph::Repeat
                        },
                        |app, _, _| app.cycle_repeat(),
                    ))
                    .separator()
                    .item(
                        action("Equalizer", Glyph::SlidersVertical, |app, w, cx| {
                            app.show_equalizer(w, cx)
                        })
                        .checked(eq),
                    )
                    .item(
                        action("Prefer FLAC", Glyph::AudioLines, |app, _, _| {
                            app.playback.prefer_flac = !app.playback.prefer_flac
                        })
                        .checked(flac)
                        .disabled(!lossless),
                    )
                    .when(!quality.is_empty(), |menu| {
                        menu.item(PopupMenuItem::label(quality.clone()))
                    })
            })
    }

    pub(crate) fn render_player_bar(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let expanded = self.playback.view != PlayerView::Library;
        let width = f32::from(window.viewport_size().width)
            - if expanded {
                0.
            } else {
                self.sidebar_width(window)
            };
        let compact = width < 870.;
        let snap = &self.playback.snap;
        let elapsed = if self.playback.seeking_play == Some(snap.play_id) {
            self.seek_slider.read(cx).percentage().end * snap.duration_secs
        } else {
            snap.position_secs
        };
        let t = cx.theme();
        let mut left = h_flex().flex_1().min_w_0().items_center().gap_1();
        if let Some(track) = &snap.current_track {
            if expanded {
                left = left.child(
                    div()
                        .text_sm()
                        .text_color(t.muted_foreground)
                        .mr_2()
                        .child(self.quality()),
                );
            } else {
                left = left.child(self.player_track(track, cx));
            }
            let liked = self.is_track_liked(&track.id);
            let pulse = self.track_like_pulse(&track.id);
            let accent = like_color(cx);
            let label = if liked {
                "Remove from favorite tracks"
            } else {
                "Add to favorite tracks"
            };
            let track = track.clone();
            if !compact && let Ok(id @ 1..) = track.id.parse::<u64>() {
                left = left.child(self.playlist_button(id, (*track).clone(), cx));
            }
            left = left.child(
                Button::new("btn-player-like")
                    .ghost()
                    .rounded_full()
                    .p_0()
                    .size(px(34.))
                    .when(liked, |b| b.text_color(accent))
                    .child(animated_heart(
                        ("player-like-pop", pulse.unwrap_or(0)),
                        liked,
                        pulse,
                        18.,
                        34.,
                        accent,
                    ))
                    .accessibility_label(label)
                    .tooltip(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_track_like((*track).clone(), cx)
                    })),
            );
        } else {
            left = left.child(
                div()
                    .text_sm()
                    .text_color(t.muted_foreground)
                    .child("Nothing playing"),
            );
        }
        let volume = self.playback.volume;
        let volume_icon = if volume == 0. {
            Glyph::VolumeX
        } else if volume < 0.5 {
            Glyph::Volume1
        } else {
            Glyph::Volume2
        };
        let time = |secs: f32| {
            div()
                .text_sm()
                .text_color(t.muted_foreground)
                .child(format_mm_ss(secs as u32))
        };
        v_flex()
            .size_full()
            .bg(t.sidebar)
            .child(render_studio_seek_rail(
                &self.seek_slider,
                &self.seek_focus,
                snap.buffered_ratio,
                cx,
            ))
            .child(
                h_flex()
                    .w_full()
                    .flex_1()
                    .pb_2()
                    .items_center()
                    .px(px(if compact { 12. } else { 22. }))
                    .gap_2()
                    .child(left.when(
                        snap.is_loading || snap.is_buffering || self.playback.flow_refill.waiting,
                        |row| row.child(Spinner::new().xsmall()),
                    ))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(if compact { 6. } else { 16. }))
                            .child(time(elapsed))
                            .child(self.transport(false, cx))
                            .child(time(snap.duration_secs)),
                    )
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .justify_end()
                            .gap_1()
                            .child(
                                icon_button("player-queue", Glyph::ListMusic, "Playback queue")
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.toggle_queue(w, cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                icon_button(
                                    "btn-mute",
                                    volume_icon,
                                    if volume == 0. { "Unmute" } else { "Mute" },
                                )
                                .on_click(cx.listener(|this, _, w, cx| this.toggle_mute(w, cx))),
                            )
                            .child(div().w(px(if compact { 68. } else { 96. })).mr_2().child(
                                Slider::new(&self.volume_slider).accessibility_label("Volume"),
                            ))
                            .child(self.player_menu(compact, cx)),
                    ),
            )
    }
}

fn render_studio_seek_rail(
    state: &Entity<SliderState>,
    focus: &FocusHandle,
    buffered_ratio: f32,
    cx: &App,
) -> impl IntoElement {
    let end = state.read(cx).percentage().end.clamp(0., 1.);
    let buf = buffered_ratio.clamp(end, 1.);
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
                .h(px(12.))
                .cursor_pointer()
                .flex()
                .items_start()
                .child(
                    SliderIndicator::new(state)
                        .relative()
                        .w_full()
                        .h(px(4.))
                        .bg(theme.border)
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .right(relative(1. - buf))
                                .bg(theme.muted_foreground.opacity(0.35)),
                        )
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .right(relative(1. - end))
                                .bg(theme.slider_bar),
                        )
                        .child(
                            SliderThumb::new(state)
                                .absolute()
                                .top(px(-3.))
                                .left(relative(end))
                                .ml(px(-5.))
                                .size(px(10.))
                                .rounded_full()
                                .bg(theme.slider_thumb),
                        ),
                ),
        )
}
