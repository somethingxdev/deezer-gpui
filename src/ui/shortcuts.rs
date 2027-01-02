use crate::{DeezerApp, NavSection, PlayerView};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    kbd::Kbd,
    popover::Popover,
    switch::Switch,
    v_flex,
};
use gpui_kit::*;

fn shortcut_key(event: &KeyDownEvent, workspace_focused: bool) -> Option<&str> {
    let stroke = &event.keystroke;
    if event.is_held || event.prefer_character_input {
        return None;
    }
    if stroke.key == "space" {
        return (workspace_focused && !stroke.modifiers.modified()).then_some("space");
    }
    if stroke.key == "escape" {
        return (!stroke.modifiers.modified()).then_some("escape");
    }
    let modifier = if cfg!(target_os = "macos") && stroke.key != "m" {
        Modifiers::command()
    } else {
        Modifiers::control()
    };
    (stroke.modifiers == modifier).then_some(&stroke.key)
}

pub(super) fn shortcut_label(label: &'static str) -> SharedString {
    if cfg!(target_os = "macos") && label != "Ctrl+M" {
        label.replace("Ctrl+", "⌘").into()
    } else {
        label.into()
    }
}

impl DeezerApp {
    pub(crate) fn with_shortcuts(
        root: Div,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        // Without a focus target GPUI dispatches keys above the application view.
        let focus = window.use_state(cx, |window, cx| {
            let focus = cx.focus_handle();
            focus.focus(window, cx);
            cx.on_focus_lost(window, |focus: &mut FocusHandle, window, cx| {
                if focus.is_rendered(window) {
                    focus.focus(window, cx);
                }
            })
            .detach();
            focus
        });
        let focus = focus.read(cx).clone();
        root.id("workspace")
            .track_focus(&focus)
            .on_key_down(cx.listener(move |this, event, window, cx| {
                if window.has_focused_input(cx) || base::GlobalState::is_in_deferred_context(cx) {
                    return;
                }
                match shortcut_key(event, focus.is_focused(window)) {
                    Some("space") => this.play_or_toggle(true),
                    Some("left") => this.play_prev(),
                    Some("right") => this.play_next(),
                    Some("l") => this.toggle_lyrics(window, cx),
                    Some("p") => this.show_player_view(
                        if this.playback.view == PlayerView::Library {
                            PlayerView::Cover
                        } else {
                            PlayerView::Library
                        },
                        window,
                        cx,
                    ),
                    Some("i") if this.playback.snap.current_track.is_some() => {
                        this.open_mini(window, cx)
                    }
                    Some("e") => this.show_equalizer(window, cx),
                    Some("escape") if window.is_fullscreen() => window.toggle_fullscreen(),
                    Some("escape") if this.playback.view != PlayerView::Library => {
                        this.playback.view = PlayerView::Library
                    }
                    Some("escape")
                        if matches!(this.library.active_section, NavSection::PickArtists(..)) =>
                    {
                        this.close_artist_picker();
                    }
                    Some("f") => {
                        this.playback.view = PlayerView::Library;
                        if matches!(this.library.active_section, NavSection::PickArtists(..)) {
                            cx.focus_view(&this.artist_input, window);
                        } else {
                            cx.focus_view(&this.search_input, window);
                        }
                    }
                    Some("m") => this.toggle_mute(window, cx),
                    Some("s") => this.toggle_shuffle(),
                    Some("r") => this.cycle_repeat(),
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify();
            }))
    }

    pub(super) fn settings_button(&self, cx: &Context<Self>) -> Popover {
        let lossless = self.auth.session.as_ref().is_some_and(|s| s.can_lossless);
        let light = self.light_theme;
        let hints = [
            ("Play / Pause", "Space"),
            ("Previous / Next track", "Ctrl+← / Ctrl+→"),
            ("Search", "Ctrl+F"),
            ("Now playing", "Ctrl+P"),
            ("Mini player", "Ctrl+I"),
            ("Lyrics", "Ctrl+L"),
            ("Equalizer", "Ctrl+E"),
            ("Mute / Unmute", "Ctrl+M"),
            ("Shuffle", "Ctrl+S"),
            ("Repeat", "Ctrl+R"),
        ];
        Popover::new("settings")
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new("btn-settings")
                    .ghost()
                    .small()
                    .icon(LucideIcon::Settings)
                    .accessibility_label("Settings")
                    .tooltip("Settings"),
            )
            .gap_3()
            .child(super::heading("Appearance", 18.))
            .child(
                Switch::new("light-theme")
                    .small()
                    .label("Light theme")
                    .checked(light)
                    .on_change(cx.listener(|this, checked, _, cx| {
                        this.set_light_theme(*checked, cx);
                    })),
            )
            .child(div().h(px(1.)).w_full().bg(cx.theme().border))
            .child(super::heading("Playback", 18.))
            .child(
                Switch::new("remember-queue")
                    .small()
                    .label("Remember queue and position")
                    .checked(self.playback.remember_queue)
                    .on_change(cx.listener(|this, checked, _, cx| {
                        this.playback.remember_queue = *checked;
                        cx.notify();
                    })),
            )
            .child(
                Switch::new("prefer-flac")
                    .small()
                    .label(if lossless {
                        "Prefer FLAC"
                    } else {
                        "FLAC unavailable for this account"
                    })
                    .disabled(!lossless)
                    .checked(lossless && self.playback.prefer_flac)
                    .on_change(cx.listener(move |this, checked, _, cx| {
                        this.playback.prefer_flac = lossless && *checked;
                        cx.notify();
                    })),
            )
            .child(
                v_flex()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .pt_3()
                    .gap_2()
                    .text_sm()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Keyboard shortcuts"),
                    )
                    .children(hints.into_iter().map(|(label, keys)| {
                        h_flex()
                            .justify_between()
                            .gap_3()
                            .child(label)
                            .child(Kbd::label(shortcut_label(keys)))
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::shortcut_key;
    use gpui_kit::{KeyDownEvent, Keystroke};

    #[test]
    fn shortcuts_preserve_control_keys_and_ignore_repeats() {
        let press = |key| KeyDownEvent {
            keystroke: Keystroke::parse(key).unwrap(),
            is_held: false,
            prefer_character_input: false,
        };
        assert_eq!(shortcut_key(&press("space"), true), Some("space"));
        assert_eq!(shortcut_key(&press("space"), false), None);
        assert_eq!(shortcut_key(&press("left"), false), None);
        let [left, lyrics, repeat] = if cfg!(target_os = "macos") {
            ["cmd-left", "cmd-l", "cmd-r"]
        } else {
            ["ctrl-left", "ctrl-l", "ctrl-r"]
        };
        assert_eq!(shortcut_key(&press(left), true), Some("left"));
        assert_eq!(shortcut_key(&press(lyrics), true), Some("l"));
        assert_eq!(shortcut_key(&press("ctrl-m"), true), Some("m"));
        assert_eq!(shortcut_key(&press("cmd-m"), true), None);
        assert_eq!(shortcut_key(&press("escape"), false), Some("escape"));
        assert_eq!(shortcut_key(&press("ctrl-shift-s"), true), None);
        let mut repeat = press(repeat);
        repeat.is_held = true;
        assert_eq!(shortcut_key(&repeat, true), None);
    }
}
