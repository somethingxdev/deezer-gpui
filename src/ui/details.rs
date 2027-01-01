use super::{format_mm_ss, heading, render_cover_art};
use crate::{DeezerApp, NavSection, Track, deezer::TrackInfo, format};
use gpui_kit::component::{
    ActiveTheme as _, WindowExt as _, h_flex, scroll::ScrollableElement as _, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

fn field(label: impl Into<SharedString>, value: String, cx: &App) -> Option<Div> {
    if value.is_empty() {
        return None;
    }
    Some(
        h_flex()
            .w_full()
            .items_start()
            .gap_3()
            .child(
                div()
                    .w(px(120.))
                    .flex_shrink_0()
                    .text_color(cx.theme().muted_foreground)
                    .child(label.into()),
            )
            .child(div().flex_1().min_w_0().child(value)),
    )
}

impl DeezerApp {
    pub(super) fn show_collection(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(info) = self.library.collection.clone() else {
            return;
        };
        window.open_dialog(cx, move |dialog, window, cx| {
            let t = cx.theme();
            let height = f32::from(window.viewport_size().height) * 0.55;
            dialog.width(px(520.)).title("Details").child(
                v_flex()
                    .id("about-collection")
                    .max_h(px(height))
                    .overflow_y_scrollbar()
                    .gap_3()
                    .text_sm()
                    .child(
                        div()
                            .text_xl()
                            .font_weight(FontWeight::BOLD)
                            .child(info.title.clone()),
                    )
                    .when(!info.description.is_empty(), |el| {
                        el.child(
                            div()
                                .text_color(t.muted_foreground)
                                .child(info.description.clone()),
                        )
                    })
                    .children(field(
                        if info.artist_id.is_some() {
                            "Artist"
                        } else {
                            "Creator"
                        },
                        info.creator.clone(),
                        cx,
                    ))
                    .children(field("Contributors", info.contributors.join(", "), cx))
                    .children(field("Genres", info.genres.join(", "), cx))
                    .children(field("Label", info.label.clone(), cx))
                    .children(field("Release date", format::date(&info.release_date), cx))
                    .children(field("Created", format::date(&info.creation_date), cx))
                    .children(field("Updated", format::date(&info.mod_date), cx))
                    .when(info.fans > 0, |el| {
                        el.children(field("Fans", format::fans(info.fans), cx))
                    })
                    .when(info.explicit, |el| el.child("Contains explicit content")),
            )
        });
    }

    pub(super) fn show_track(
        &self,
        id: u64,
        track: &Track,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let owner = cx.weak_entity();
        let details = cx.new(|_| Credits { owner, info: None });
        let client = self.client.clone();
        let weak = details.downgrade();
        cx.spawn(async move |_, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.track_info(id).ok() })
                .await;
            let _ = weak.update(cx, |view, cx| {
                view.info = Some(result);
                cx.notify();
            });
        })
        .detach();
        let track = track.clone();
        let cover = self
            .covers
            .get(&track.cover_id)
            .or_else(|| self.covers.get(&format!("thumb/{}", track.cover_id)))
            .or_else(|| match self.library.active_section {
                NavSection::Album(id, ..) if track.album_id == Some(id) => self
                    .covers
                    .get(&self.library.collection.as_ref()?.cover_key),
                _ => None,
            })
            .cloned();
        window.open_dialog(cx, move |dialog, window, cx| {
            let height = f32::from(window.viewport_size().height) * 0.56;
            dialog.width(px(500.)).title("About Track").child(
                v_flex()
                    .id("about-track")
                    .max_h(px(height))
                    .overflow_y_scrollbar()
                    .gap_4()
                    .text_sm()
                    .child(
                        h_flex()
                            .gap_4()
                            .items_center()
                            .child(render_cover_art(
                                super::Cover {
                                    path: cover.clone(),
                                    watch: None,
                                },
                                84.,
                                10.,
                                cx,
                            ))
                            .child(
                                v_flex()
                                    .min_w_0()
                                    .flex_1()
                                    .gap_1()
                                    .child(heading(track.title.clone(), 21.))
                                    .child(
                                        div()
                                            .text_color(cx.theme().primary)
                                            .child(track.artist.clone()),
                                    )
                                    .child(div().text_color(cx.theme().muted_foreground).child(
                                        format::details([
                                            track.album.to_string(),
                                            format_mm_ss(track.duration_secs),
                                        ]),
                                    )),
                            ),
                    )
                    .when(track.explicit, |el| el.child("Contains explicit content"))
                    .child(details.clone()),
            )
        });
    }
}

struct Credits {
    owner: WeakEntity<DeezerApp>,
    info: Option<Option<TrackInfo>>,
}

impl Render for Credits {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(result) = &self.info else {
            return super::loading("Loading details…", cx);
        };
        let Some(info) = result else {
            return div()
                .text_color(cx.theme().muted_foreground)
                .child("Additional details are unavailable.");
        };
        let t = cx.theme();
        v_flex()
            .gap_3()
            .border_t_1()
            .border_color(t.border)
            .pt_3()
            .children(
                info.contributors
                    .iter()
                    .enumerate()
                    .map(|(i, (id, name, role))| {
                        let owner = self.owner.clone();
                        let section = NavSection::Artist(*id, name.clone());
                        let primary = t.primary;
                        h_flex()
                            .gap_3()
                            .child(
                                div()
                                    .w(px(120.))
                                    .text_color(t.muted_foreground)
                                    .child(role.clone()),
                            )
                            .child(
                                div()
                                    .id(("contributor", i))
                                    .cursor_pointer()
                                    .hover(move |s| s.underline().text_color(primary))
                                    .child(name.clone())
                                    .on_click(move |_, window, cx| {
                                        window.close_dialog(cx);
                                        let _ = owner.update(cx, |app, cx| {
                                            app.navigate_to(section.clone());
                                            cx.notify();
                                        });
                                    }),
                            )
                    }),
            )
            .children(field("Release date", format::date(&info.release_date), cx))
            .when_some(info.disc, |el, n| {
                el.children(field("Disc", n.to_string(), cx))
            })
            .when_some(info.position, |el, n| {
                el.children(field("Track number", n.to_string(), cx))
            })
            .when_some(info.bpm, |el, n| {
                el.children(field("Tempo", format!("{n:.0} BPM"), cx))
            })
            .children(field("ISRC", info.isrc.clone(), cx))
    }
}
