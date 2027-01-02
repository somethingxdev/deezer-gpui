use super::{QUEUE, empty_state, format_mm_ss, heading, render_cover_art};
use crate::queue::{PlaybackQueue, Repeat};
use crate::{DeezerApp, NavSection, PlaybackSnapshot, Track};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::ops::Range;
use std::sync::Arc;

impl DeezerApp {
    pub(super) fn toggle_queue(&mut self) {
        self.queue_open = self.playback.lyrics.open || !self.queue_open;
        self.playback.lyrics.open = false;
        self.scroll_to_current();
    }

    pub(super) fn render_queue(&self, cx: &Context<Self>) -> Div {
        let count = self.playback.queue.len();
        let current = self.playback.queue.position();
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let hover = theme.list_hover;
        let active = theme.list_active;
        let primary = theme.primary;
        let queue_list = (count > 0).then(|| {
            let list = uniform_list(
                "queue",
                count,
                cx.processor(move |this, range: Range<usize>, _, cx| {
                    let tracks = this.playback.queue.tracks();
                    range
                        .filter_map(|index| {
                            let source = this.playback.queue.source_index(index)?;
                            let track = tracks.get(source)?;
                            let selected = Some(index) == current;
                            let list = Arc::downgrade(tracks);
                            Some(
                                h_flex()
                                    .id(("queue-track", index))
                                    .h(px(60.))
                                    .w_full()
                                    .px_2()
                                    .items_center()
                                    .gap_2()
                                    .rounded(px(10.))
                                    .cursor_pointer()
                                    .when(selected, |row| row.bg(active).text_color(primary))
                                    .hover(move |row| row.bg(hover))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !this.playback.queue.matches_entry(&list, index, source)
                                        {
                                            return;
                                        }
                                        if this.playback.queue.position() == Some(index) {
                                            this.play_or_toggle(true);
                                        } else if let Some((id, track)) =
                                            this.playback.queue.select_position(index)
                                        {
                                            this.cancel_flow_start();
                                            this.dispatch_play(id, track);
                                        }
                                        cx.notify();
                                    }))
                                    .child(render_cover_art(
                                        this.thumbnail(&track.cover_id, cx),
                                        42.,
                                        7.,
                                        cx,
                                    ))
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .gap_0p5()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .truncate()
                                                    .child(track.title.clone()),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .truncate()
                                                    .child(track.artist.clone()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(format_mm_ss(track.duration_secs)),
                                    )
                                    .child(this.track_actions(
                                        track.clone(),
                                        Some((index, source)),
                                        cx,
                                    )),
                            )
                        })
                        .collect()
                }),
            );
            div()
                .flex_1()
                .min_h_0()
                .px_3()
                .pb_3()
                .child(list.track_scroll(&self.queue_scroll).size_full())
        });
        let theme = cx.theme();
        v_flex()
            .w(px(QUEUE))
            .h_full()
            .flex_shrink_0()
            .bg(theme.sidebar)
            .border_l_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .h(px(76.))
                    .px_5()
                    .items_center()
                    .gap_3()
                    .flex_shrink_0()
                    .child(heading("Queue", 22.))
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(
                                current
                                    .map(|i| format!("{} of {count}", i + 1))
                                    .unwrap_or_default(),
                            ),
                    )
                    .child(
                        Button::new("close-queue")
                            .ghost()
                            .small()
                            .icon(LucideIcon::X)
                            .accessibility_label("Close queue")
                            .tooltip("Close queue")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.queue_open = false;
                                cx.notify();
                            })),
                    ),
            )
            .when(count == 0, |el| {
                el.child(empty_state(
                    LucideIcon::ListMusic,
                    "Queue is empty",
                    "Pick a track or start Flow",
                    cx,
                ))
            })
            .children(queue_list)
    }

    fn scroll_to_current(&self) {
        if self.queue_open
            && let Some(i) = self.playback.queue.position()
        {
            self.queue_scroll.scroll_to_item(i, ScrollStrategy::Center);
        }
    }

    fn edit_queue<T>(&mut self, edit: impl FnOnce(&mut PlaybackQueue) -> T) -> T {
        let next = self
            .playback
            .preloaded_for
            .and_then(|_| self.playback.queue.peek_next().cloned());
        let result = edit(&mut self.playback.queue);
        if let Some((id, _)) = self.playback.preloaded_for
            && (!self.playback.queue.is_current_play(id)
                || self.playback.queue.peek_next() != next.as_ref())
        {
            self.playback.preloaded_for = None;
            if self.playback.queue.is_current_play(id) {
                self.audio.cancel_preload(id);
            }
        }
        if matches!(&self.library.active_section, NavSection::Flow(id, _) if Some(id) == self.playback.active_flow_mood_id.as_ref())
        {
            self.set_tracklist(self.playback.queue.tracks().clone());
        }
        result
    }

    pub(super) fn toggle_shuffle(&mut self) {
        self.edit_queue(PlaybackQueue::toggle_shuffle);
        self.scroll_to_current();
    }

    pub(super) fn cycle_repeat(&mut self) {
        self.edit_queue(|q| {
            q.repeat = match q.repeat {
                Repeat::Off => Repeat::All,
                Repeat::All => Repeat::One,
                Repeat::One => Repeat::Off,
            }
        });
        if self.playback.flow_refill.pending {
            self.playback.flow_request += 1;
            self.playback.flow_refill.pending = false;
        }
    }

    fn play_after_current(&mut self, track: Track) {
        self.cancel_flow_start();
        if let Some((id, track)) = self.edit_queue(|q| q.insert_next(track)) {
            self.dispatch_play(id, track);
        }
    }

    fn add_to_queue(&mut self, track: Track) {
        self.cancel_flow_start();
        if let Some((id, track)) = self.edit_queue(|q| q.append(track)) {
            self.ensure_cover_for_track(&track);
            self.playback.select_paused(id, track);
            self.sync_media_controls();
        }
    }

    fn remove_queued(&mut self, position: usize) {
        let was_current = self.playback.queue.position() == Some(position);
        let replacement = self.edit_queue(|q| q.remove(position));
        if !was_current {
            return;
        }
        self.cancel_flow_start();
        self.pending_play = None;
        let playing = self.playback.snap.is_playing || self.playback.flow_refill.waiting;
        self.playback.flow_refill.waiting = false;
        if let Some((id, track)) = replacement {
            if playing
                && (position < self.playback.queue.len()
                    || self.playback.queue.repeat == Repeat::All)
            {
                self.dispatch_play(id, track);
            } else {
                self.audio.stop();
                self.playback.select_paused(id, track);
            }
        } else {
            self.playback.active_flow_mood_id = None;
            self.playback.flow_refill = Default::default();
            self.audio.stop();
            self.playback.restored = false;
            self.playback.snap = PlaybackSnapshot::default();
        }
        self.sync_media_controls();
    }

    pub(super) fn track_actions(
        &self,
        track: Track,
        queued: Option<(usize, usize)>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let owner = cx.weak_entity();
        let is_liked = self.is_track_liked(&track.id);
        let track_id = track.id.parse::<u64>().ok().filter(|&id| id > 0);
        let list = queued.map(|(i, source)| {
            let tracks = self.playback.queue.tracks();
            (i, source, Arc::downgrade(tracks), tracks.len())
        });
        Button::new("track-actions")
            .ghost()
            .small()
            .icon(LucideIcon::Ellipsis)
            .accessibility_label("Track actions")
            .tooltip("Track actions")
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                if !track.id.is_empty() && track.id != "0" {
                    let owner = owner.clone();
                    let tr = track.clone();
                    menu = menu.item(
                        PopupMenuItem::new(if is_liked {
                            "Remove from favorites"
                        } else {
                            "Add to favorites"
                        })
                        .on_click(move |_, _, cx| {
                            let _ = owner.update(cx, |this, cx| {
                                this.toggle_track_like(tr.clone(), cx);
                            });
                        }),
                    );
                }
                if let Some((i, source, tracks, len)) = &list {
                    let (i, source) = (*i, *source);
                    for (label, to) in [
                        ("Move up", Some(i.saturating_sub(1))),
                        ("Move down", Some((i + 1).min(len - 1))),
                        ("Remove from queue", None),
                    ] {
                        let owner = owner.clone();
                        let tracks = tracks.clone();
                        menu =
                            menu.item(PopupMenuItem::new(label).disabled(to == Some(i)).on_click(
                                move |_, _, cx| {
                                    let _ = owner.update(cx, |this, cx| {
                                        if !this.playback.queue.matches_entry(&tracks, i, source) {
                                            return;
                                        }
                                        if let Some(to) = to {
                                            this.edit_queue(|q| q.swap(i, to));
                                        } else {
                                            this.remove_queued(i);
                                        }
                                        cx.notify();
                                    });
                                },
                            ));
                    }
                } else {
                    for (label, next) in [("Play next", true), ("Add to queue", false)] {
                        let owner = owner.clone();
                        let track = track.clone();
                        menu =
                            menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                                let _ = owner.update(cx, |this, cx| {
                                    if next {
                                        this.play_after_current(track.clone());
                                    } else {
                                        this.add_to_queue(track.clone());
                                        window.push_notification("Added to queue", cx);
                                    }
                                    cx.notify();
                                });
                            }));
                    }
                }
                let artist = track
                    .artist_id
                    .map(|id| NavSection::Artist(id, track.artist.to_string()));
                let album = track.album_id.map(|id| {
                    NavSection::Album(id, track.album.to_string(), track.cover_id.clone())
                });
                if artist.is_some() || album.is_some() {
                    menu = menu.separator();
                }
                for (label, section) in [("Go to artist", artist), ("Go to album", album)] {
                    if let Some(section) = section {
                        let owner = owner.clone();
                        menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                            let _ = owner.update(cx, |this, cx| {
                                this.navigate_to(section.clone());
                                cx.notify();
                            });
                        }));
                    }
                }
                menu.when_some(track_id, |menu, id| {
                    let owner = owner.clone();
                    let track = track.clone();
                    menu.separator()
                        .item(PopupMenuItem::new("Copy Deezer link").on_click(
                            move |_, window, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(format!(
                                    "https://www.deezer.com/track/{id}"
                                )));
                                window.push_notification("Deezer link copied", cx);
                            },
                        ))
                        .item(
                            PopupMenuItem::new("About track").on_click(move |_, window, cx| {
                                let _ = owner.update(cx, |this, cx| {
                                    this.show_track(id, &track, window, cx);
                                });
                            }),
                        )
                })
            })
            .into_any_element()
    }
}
