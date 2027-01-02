use super::{player::icon_button, render_cover_art};
use crate::{DeezerApp, Pane, PaneKind};
use gpui_kit::assets::IconName as Glyph;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;
use std::time::Duration;

impl DeezerApp {
    pub(crate) fn close_mini(&mut self, cx: &mut App) {
        if let Some(handle) = self.mini_window.take() {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    }

    pub(super) fn open_mini(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(handle) = self.mini_window
            && handle.update(cx, |_, w, _| w.activate_window()).is_ok()
        {
            return;
        }
        self.mini_window = None;
        let main = window.window_handle();
        let epoch = self.playback.queue.auth_epoch();
        let owner = cx.weak_entity();
        let player = self.player.clone();
        let size = size(px(448.), px(86.));
        // A transient child would disappear when its parent is minimized on Linux.
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size, cx))),
            window_min_size: Some(size),
            app_id: Some("reezer".into()),
            titlebar: None,
            is_resizable: false,
            window_decorations: Some(WindowDecorations::Client),
            ..Default::default()
        };
        let opening = open_window(options, cx, move |w, cx| {
            w.set_window_title("Reezer · Mini player");
            #[cfg(windows)]
            crate::platform::apply_window_icon(w);
            cx.new(|cx| {
                cx.observe(&player, |_, _, cx| cx.notify()).detach();
                Pane {
                    owner,
                    kind: PaneKind::Mini(main),
                }
            })
        });
        cx.spawn(async move |this, cx| {
            let Ok((handle, _)) = opening.await else {
                let _ = main.update(cx, |_, w, cx| {
                    w.push_notification("Couldn’t open mini player.", cx)
                });
                return;
            };
            let keep = this
                .update(cx, |app, _| {
                    if app.playback.queue.auth_epoch() != epoch
                        || app.credentials.is_none()
                        || app.mini_window.is_some()
                    {
                        return false;
                    }
                    app.mini_window = Some(handle);
                    true
                })
                .unwrap_or(false);
            if !keep {
                let _ = handle.update(cx, |_, w, _| w.remove_window());
            }
        })
        .detach();
    }

    pub(crate) fn render_mini(
        &self,
        main: AnyWindowHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let focus = window.use_state(cx, |w, cx| {
            let focus = cx.focus_handle();
            focus.focus(w, cx);
            focus
        });
        let snap = &self.playback.snap;
        let track = snap.current_track.as_deref();
        let cover = track
            .map(|t| self.thumbnail(&t.cover_id, cx))
            .unwrap_or_default();
        let progress = self.seek_slider.read(cx).percentage().end.clamp(0., 1.);
        let theme = cx.theme();
        let expand = move |w: &mut Window, cx: &mut App| {
            let _ = main.update(cx, |_, main, _| main.activate_window());
            w.remove_window();
        };
        v_flex()
            .image_cache(self.image_cache.clone())
            .id("mini")
            .size_full()
            .overflow_hidden()
            .bg(theme.sidebar)
            .text_color(theme.foreground)
            .track_focus(focus.read(cx))
            .on_key_down(cx.listener(move |app, event: &KeyDownEvent, w, cx| {
                if event.is_held || event.keystroke.modifiers.modified() {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "escape" => expand(w, cx),
                    "space" => app.play_or_toggle(true),
                    "left" => app.play_prev(),
                    "right" => app.play_next(),
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .pt_1()
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_3()
                            .on_mouse_down(MouseButton::Left, |_, w, _| w.start_window_move())
                            .child(render_cover_art(cover, 54., 8., cx))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_1()
                                    .child(
                                        div().truncate().font_weight(FontWeight::SEMIBOLD).child(
                                            track
                                                .map(|t| t.title.clone())
                                                .unwrap_or_else(|| "Nothing playing".into()),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_sm()
                                            .text_color(theme.muted_foreground)
                                            .child(
                                                track.map(|t| t.artist.clone()).unwrap_or_default(),
                                            ),
                                    ),
                            ),
                    )
                    .child(self.transport(true, cx))
                    .child(
                        v_flex()
                            .child(
                                icon_button("mini-close", Glyph::X, "Close mini player")
                                    .on_click(|_, w, _| w.remove_window()),
                            )
                            .child(
                                icon_button("mini-expand", Glyph::Maximize2, "Return to Reezer")
                                    .on_click(move |_, w, cx| expand(w, cx)),
                            ),
                    ),
            )
            .child(
                div()
                    .id("mini-seek")
                    .aria_label("Seek")
                    .w_full()
                    .h(px(10.))
                    .flex()
                    .items_end()
                    .cursor_pointer()
                    .on_click(cx.listener(|app, event: &ClickEvent, w, cx| {
                        let ratio = (event.position().x / w.viewport_size().width).clamp(0., 1.);
                        let secs = app.playback.snap.duration_secs;
                        if secs > 0.
                            && app
                                .playback
                                .queue
                                .is_current_play(app.playback.snap.play_id)
                        {
                            app.seek(Duration::from_secs_f32(ratio * secs));
                            App::notify(cx, app.player.entity_id());
                        }
                    }))
                    .child(
                        div()
                            .w_full()
                            .h(px(4.))
                            .bg(theme.border)
                            .child(div().h_full().w(relative(progress)).bg(theme.slider_bar)),
                    ),
            )
    }
}
