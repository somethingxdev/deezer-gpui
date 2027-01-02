use super::{GUTTER, RAIL, SIDEBAR, heading, reezer_heart, render_cover_art};
use crate::{DeezerApp, NavSection};
use gpui_kit::assets::IconName as Glyph;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _,
    alert::Alert,
    avatar::Avatar,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Escape, Input, MoveDown, MoveUp},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::ops::Range;

fn brand(compact: bool, size: f32, cx: &App) -> Div {
    h_flex()
        .items_center()
        .gap_2()
        .child(reezer_heart(size + 6., cx.theme().primary))
        .when(!compact, |bar| {
            bar.child(heading("REEZER", size).font_weight(FontWeight::BLACK))
        })
}

impl DeezerApp {
    pub(crate) fn render_login(&self, _window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let busy = self.auth.webview_busy || self.auth.is_logging_in;
        let divider = || div().flex_1().h(px(1.)).bg(theme.border);
        let form = v_flex().w_full().flex_shrink_0().gap_5()
            .child(brand(false, 23., cx))
            .child(v_flex().gap_2().pt_2()
                .child(heading("Sign in", 36.))
                .child(div().text_size(px(15.)).line_height(px(22.)).text_color(muted)
                    .child("Sign in to listen to your Flow and access your favorite tracks and playlists.")))
            .child(Button::new("webview-login").primary().w_full().h(px(46.)).rounded_full()
                .icon(Glyph::LogIn).disabled(busy).loading(self.auth.webview_busy)
                .label(if self.auth.webview_busy {"Waiting for sign-in…"} else {"Sign in with Deezer"})
                .on_click(cx.listener(|this,_,_,cx|this.start_webview_login(cx))))
            .child(h_flex().items_center().gap_3().text_sm().text_color(muted)
                .child(divider()).child("or with an ARL token").child(divider()))
            .child(v_flex().gap_3()
                .child(Input::new(&self.arl_input).aria_label("ARL token").large()
                    .prefix(Icon::new(Glyph::KeyRound).text_color(muted).small())
                    .mask_toggle().disabled(busy))
                .child(Button::new("arl-login").secondary().w_full().rounded_full().h(px(44.))
                    .disabled(busy).loading(self.auth.is_logging_in)
                    .label(if self.auth.is_logging_in {"Signing in…"}else{"Sign in with token"})
                    .on_click(cx.listener(|this,_,window,cx|this.submit_arl(window,cx))))
                .child(Button::new("browser-login").ghost().w_full().text_color(theme.primary)
                    .icon(Glyph::ExternalLink).label("Open Deezer in browser")
                    .on_click(|_,_,cx|cx.open_url(crate::webview_login::LOGIN_URL))))
            .when_some(self.auth.login_error.clone(),|el,err|el.child(Alert::error("login-error",err).small()))
            .child(h_flex().items_center().gap_2().justify_center().text_color(muted).text_xs()
                .child(Icon::new(Glyph::LockKeyhole).xsmall())
                .child(if self.auth.webview_busy {"Close the Deezer window to enter a token."}
                    else {"Token is stored in your system keyring."}));

        let light = self.light_theme;
        h_flex()
            .relative()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .justify_center()
            .items_center()
            .child(
                div()
                    .absolute()
                    .top_4()
                    .right_5()
                    .child(self.theme_toggle_button("login-theme", light, cx)),
            )
            .child(
                v_flex()
                    .id("login-scroll")
                    .w(px(388.))
                    .max_w_full()
                    .max_h_full()
                    .px_4()
                    .py_5()
                    .overflow_y_scroll()
                    .child(form),
            )
    }

    pub(crate) fn sidebar_width(&self, window: &Window) -> f32 {
        if self.sidebar_collapsed || window.viewport_size().width < px(1000.) {
            RAIL
        } else {
            SIDEBAR
        }
    }

    pub(crate) fn render_sidebar(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let collapsed = self.sidebar_width(window) == RAIL;
        let (sidebar_bg, sidebar_fg, border, muted_fg, sidebar_accent, primary, fg) = {
            let t = cx.theme();
            (
                t.sidebar,
                t.sidebar_foreground,
                t.border,
                t.muted_foreground,
                t.sidebar_accent,
                t.primary,
                t.foreground,
            )
        };
        let items = [
            ("Home", Glyph::House, NavSection::Home),
            ("Explore", Glyph::Compass, NavSection::explore()),
            ("New releases", Glyph::Sparkles, NavSection::new_releases()),
            ("Favorite Tracks", Glyph::Heart, NavSection::Loved),
            ("Playlists", Glyph::ListMusic, NavSection::Playlists),
            ("Albums", Glyph::Disc3, NavSection::Albums),
            ("Artists", Glyph::MicVocal, NavSection::Artists),
            ("History", Glyph::ClockArrowLeft, NavSection::History),
        ];
        let caption = move |label| {
            div()
                .px_3()
                .mt_4()
                .mb_1()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(muted_fg)
                .child(label)
        };
        let mut menu = v_flex().gap_1();
        for (i, (title, icon, section)) in items.into_iter().enumerate() {
            if section == NavSection::Loved {
                menu = if collapsed {
                    menu.child(div().mx_2().my_2().h(px(1.)).bg(border))
                } else {
                    menu.child(caption("Library"))
                };
            }
            let active = self.library.active_section == section
                || (section == NavSection::Artists
                    && matches!(self.library.active_section, NavSection::PickArtists(..)));
            menu = menu.child(
                Button::new(("nav", i))
                    .ghost()
                    .w_full()
                    .h(px(42.))
                    .px_2()
                    .accessibility_label(title)
                    .when(collapsed, |b| b.tooltip(title))
                    .when(active, |b| b.bg(sidebar_accent).text_color(primary))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap_3()
                            .when(collapsed, |row| row.justify_center())
                            .child(Icon::new(icon).with_size(px(19.)))
                            .when(!collapsed, |row| {
                                row.child(
                                    div()
                                        .text_size(px(15.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(title),
                                )
                            }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.navigate_to(section.clone());
                        cx.notify();
                    })),
            );
        }
        v_flex()
            .size_full()
            .bg(sidebar_bg)
            .text_color(sidebar_fg)
            .border_r_1()
            .border_color(border)
            .px_3()
            .gap_2()
            .child(
                h_flex()
                    .h(px(75.))
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .when(collapsed, |row| row.justify_center())
                    .child(
                        div()
                            .id("brand")
                            .cursor_pointer()
                            .when(!collapsed, |el| el.pl_2())
                            .text_color(fg)
                            .child(brand(collapsed, 21., cx))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.navigate_to(NavSection::Home);
                                cx.notify();
                            })),
                    )
                    .when(!collapsed, |row| row.child(self.toggle_sidebar_button(cx))),
            )
            .child(menu)
            .when(!collapsed && !self.library.playlists.is_empty(), |el| {
                let list = uniform_list(
                    "shortcuts",
                    self.library.playlists.len(),
                    cx.processor(|this, range: Range<usize>, _, cx| {
                        range
                            .filter_map(|ix| {
                                let p = this.library.playlists.get(ix)?;
                                let selected = matches!(
                                    &this.library.active_section,
                                    NavSection::Playlist(id, _) if id == &p.id
                                );
                                let section = NavSection::Playlist(p.id.clone(), p.title.clone());
                                let t = cx.theme();
                                Some(
                                    Button::new(("playlist", ix))
                                        .ghost()
                                        .w_full()
                                        .px_2()
                                        .h(px(46.))
                                        .accessibility_label(p.title.clone())
                                        .tooltip(p.title.clone())
                                        .when(selected, |b| {
                                            b.bg(t.sidebar_accent).text_color(t.primary)
                                        })
                                        .child(
                                            h_flex()
                                                .w_full()
                                                .gap_2p5()
                                                .items_center()
                                                .child(render_cover_art(
                                                    this.thumbnail(&p.cover_key, cx),
                                                    32.,
                                                    6.,
                                                    cx,
                                                ))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .truncate()
                                                        .child(p.title.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(t.muted_foreground)
                                                        .child(p.track_count.to_string()),
                                                ),
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.navigate_to(section.clone());
                                            cx.notify();
                                        })),
                                )
                            })
                            .collect()
                    }),
                );
                el.child(caption("My Playlists"))
                    .child(div().flex_1().min_h_0().child(list.size_full()))
            })
            .when(
                collapsed && window.viewport_size().width >= px(1000.),
                |el| {
                    el.child(div().flex_1()).child(
                        div()
                            .mb_4()
                            .flex()
                            .justify_center()
                            .child(self.toggle_sidebar_button(cx)),
                    )
                },
            )
    }

    fn toggle_sidebar_button(&self, cx: &Context<Self>) -> Button {
        let (icon, label) = if self.sidebar_collapsed {
            (Glyph::PanelLeftOpen, "Expand sidebar")
        } else {
            (Glyph::PanelLeftClose, "Collapse sidebar")
        };
        Button::new("toggle-sidebar")
            .ghost()
            .small()
            .icon(icon)
            .tooltip(label)
            .accessibility_label(label)
            .on_click(cx.listener(|this, _, _, cx| {
                this.sidebar_collapsed = !this.sidebar_collapsed;
                cx.notify();
            }))
    }

    pub(crate) fn render_workspace(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let width = f32::from(window.viewport_size().width) - self.sidebar_width(window);
        let content_w = width - GUTTER * 2.;
        let short = window.viewport_size().height < px(690.);
        let body = match &self.library.active_section {
            NavSection::Home | NavSection::Channel(..) => self.render_feed(content_w, cx),
            NavSection::PickArtists(genre, query) => self
                .render_artist_picker(*genre, query, content_w, short, cx)
                .into_any_element(),
            NavSection::Playlists | NavSection::Albums | NavSection::Artists => self
                .render_library_grid_view(content_w, cx)
                .into_any_element(),
            NavSection::Search(q, kind) => self
                .render_search(q.clone(), *kind, content_w, cx)
                .into_any_element(),
            NavSection::Artist(..) => self.render_artist_view(content_w, cx),
            _ => self
                .render_tracklist_view(content_w, short, cx)
                .into_any_element(),
        };
        let t = cx.theme();
        h_flex().size_full().items_stretch().relative().child(
            v_flex()
                .flex_1()
                .h_full()
                .min_w_0()
                .min_h_0()
                .bg(t.background)
                .overflow_hidden()
                .when(
                    !matches!(self.library.active_section, NavSection::PickArtists(..)),
                    |el| el.child(self.top_bar(width, cx)),
                )
                .when_some(
                    self.library
                        .status_error
                        .clone()
                        .or_else(|| self.playback.snap.error.clone()),
                    |el, err| {
                        el.child(
                            div()
                                .mx(px(GUTTER))
                                .mb_2()
                                .child(Alert::error("status-error", err).small()),
                        )
                    },
                )
                .child(body),
        )
    }

    fn theme_toggle_button(
        &self,
        id: impl Into<ElementId>,
        light: bool,
        cx: &Context<Self>,
    ) -> Button {
        let label = if light {
            "Switch to dark theme"
        } else {
            "Switch to light theme"
        };
        Button::new(id)
            .ghost()
            .small()
            .icon(if light { Glyph::Moon } else { Glyph::Sun })
            .tooltip(label)
            .accessibility_label(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_light_theme(!light, cx);
            }))
    }

    fn top_bar(&self, width: f32, cx: &Context<Self>) -> Div {
        let t = cx.theme();
        let name = self
            .auth
            .session
            .as_ref()
            .map(|s| s.user_name.as_str())
            .unwrap_or_default();
        let can_refresh = matches!(
            self.library.active_section,
            NavSection::Playlists
                | NavSection::History
                | NavSection::TrackRadio(..)
                | NavSection::Channel(..)
                | NavSection::Loved
                | NavSection::Albums
                | NavSection::Artists
                | NavSection::Playlist(..)
        );
        h_flex()
            .h(px(76.))
            .flex_shrink_0()
            .px(px(GUTTER))
            .items_center()
            .gap_4()
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        Button::new("back")
                            .ghost()
                            .small()
                            .icon(Glyph::ChevronLeft)
                            .tooltip("Back")
                            .accessibility_label("Back")
                            .disabled(self.library.nav_back.is_empty())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.go_back();
                                this.sync_search_text(window, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("forward")
                            .ghost()
                            .small()
                            .icon(Glyph::ChevronRight)
                            .tooltip("Forward")
                            .accessibility_label("Forward")
                            .disabled(self.library.nav_forward.is_empty())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.go_forward();
                                this.sync_search_text(window, cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .max_w(px(480.))
                    .relative()
                    .when(!self.library.suggestions.query.is_empty(), |bar| {
                        bar.capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                            this.library.suggestions.step(true);
                            cx.stop_propagation();
                            App::notify(cx, this.content.entity_id());
                        }))
                        .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                            this.library.suggestions.step(false);
                            cx.stop_propagation();
                            App::notify(cx, this.content.entity_id());
                        }))
                        .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                            this.suggest_tracks("", cx);
                            cx.stop_propagation();
                        }))
                        .child(deferred(self.render_suggestions(cx)))
                    })
                    .items_center()
                    .gap_1()
                    .h(px(40.))
                    .bg(t.muted)
                    .rounded_full()
                    .pl_2()
                    .pr_3()
                    .border_1()
                    .border_color(t.border)
                    .child(
                        Button::new("search")
                            .ghost()
                            .small()
                            .rounded_full()
                            .icon(Glyph::Search)
                            .tooltip("Search · Enter")
                            .accessibility_label("Search")
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.search_input.read(cx).value().trim().is_empty() {
                                    cx.focus_view(&this.search_input, window);
                                } else {
                                    this.submit_search(None, window, cx);
                                }
                            })),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.search_input)
                                .appearance(false)
                                .aria_label("Search Deezer")
                                .cleanable(true),
                        ),
                    ),
            )
            .child(
                h_flex()
                    .ml_auto()
                    .flex_shrink_0()
                    .gap_2()
                    .items_center()
                    .when(can_refresh, |bar| {
                        bar.child(
                            Button::new("refresh")
                                .ghost()
                                .small()
                                .icon(Glyph::RefreshCw)
                                .accessibility_label("Refresh")
                                .tooltip("Refresh")
                                .disabled(
                                    self.library.loading_playlists
                                        || self.library.saving_playlist
                                        || self.library.is_loading_tracks,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if matches!(
                                        this.library.active_section,
                                        NavSection::Playlists
                                            | NavSection::Loved
                                            | NavSection::Playlist(..)
                                    ) {
                                        this.load_playlists();
                                    }
                                    this.load_section(this.library.active_section.clone());
                                    cx.notify();
                                })),
                        )
                    })
                    .child(self.theme_toggle_button("top-theme", self.light_theme, cx))
                    .child(self.settings_button(cx))
                    .child(div().mx_1().h(px(20.)).w(px(1.)).bg(t.border))
                    .child(Avatar::new().name(name.to_owned()).with_size(px(32.)))
                    .when(width >= 880., |bar| {
                        bar.child(
                            div()
                                .text_sm()
                                .max_w(px(128.))
                                .truncate()
                                .child(name.to_owned()),
                        )
                    })
                    .child(
                        Button::new("logout")
                            .ghost()
                            .small()
                            .icon(Glyph::LogOut)
                            .tooltip("Sign out")
                            .accessibility_label("Sign out")
                            .on_click(cx.listener(|this, _, window, cx| this.logout(window, cx))),
                    ),
            )
    }

    fn sync_search_text(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let NavSection::Search(q, _) = &self.library.active_section {
            self.search_input
                .update(cx, |input, cx| input.set_value(q.clone(), window, cx));
        }
    }
}
