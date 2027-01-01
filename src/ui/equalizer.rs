use crate::DeezerApp;
use crate::audio::equalizer::{BANDS, Design, Profile, frequency_range};
use crate::state::EqSettings;
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    scroll::ScrollableElement as _,
    slider::{Slider, SliderEvent, SliderState},
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

const PRESETS: [(&str, [i8; BANDS]); 7] = [
    ("Flat", [0; BANDS]),
    ("Deep bass", [5, 4, 2, 0, -1, 0, 0, 0, 0, 0]),
    ("Vocals", [-2, -2, -1, -1, 0, 2, 3, 1, 0, 0]),
    ("Warm", [1, 2, 2, 1, 0, 0, -1, -1, -2, -2]),
    ("Clarity", [0, 0, -1, -2, -1, 0, 1, 2, 2, 1]),
    ("Rock", [3, 2, 1, -1, -2, 0, 2, 3, 2, 1]),
    ("Electronic", [4, 3, 0, -2, -1, 0, 1, 1, 3, 3]),
];

impl DeezerApp {
    pub(crate) fn show_equalizer(&self, window: &mut Window, cx: &mut Context<Self>) {
        let owner = cx.weak_entity();
        let panel = cx.new(|cx| EqPanel::new(owner, self.playback.equalizer, window, cx));
        window.open_dialog(cx, move |dialog, window, _| {
            dialog.centered().width(px(740.)).title("Equalizer").child(
                v_flex()
                    .id("eq-scroll")
                    .max_h(window.viewport_size().height - px(142.))
                    .overflow_y_scrollbar()
                    .child(panel.clone()),
            )
        });
    }
}

struct EqPanel {
    owner: WeakEntity<DeezerApp>,
    settings: EqSettings,
    selected: usize,
    gains: [Entity<SliderState>; BANDS],
    frequency: Entity<SliderState>,
    width: Entity<SliderState>,
    preamp: Entity<SliderState>,
}

#[derive(Clone, Copy)]
enum Control {
    Gain(usize),
    Frequency,
    Width,
    Preamp,
}

impl EqPanel {
    fn new(
        owner: WeakEntity<DeezerApp>,
        settings: EqSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut slider = |control, min, max, step| {
            let slider = cx.new(|_| SliderState::new().min(min).max(max).step(step));
            cx.subscribe_in(
                &slider,
                window,
                move |this, _, event: &SliderEvent, window, cx| {
                    let SliderEvent::Change(value) = event else {
                        return;
                    };
                    let v = value.end();
                    let profile = &mut this.settings.profiles[this.settings.use_b as usize];
                    match control {
                        Control::Gain(i) => {
                            profile.bands[i].db = v;
                            if this.selected != i {
                                this.selected = i;
                                this.sync_band(window, cx);
                            }
                        }
                        Control::Frequency => profile.bands[this.selected].hz = v,
                        Control::Width => profile.bands[this.selected].q = v,
                        Control::Preamp => profile.preamp_db = v,
                    }
                    this.settings.enabled = true;
                    this.apply(cx);
                },
            )
            .detach();
            slider
        };
        let panel = Self {
            owner,
            settings,
            selected: 5,
            gains: std::array::from_fn(|i| slider(Control::Gain(i), -12., 12., 0.5)),
            frequency: slider(Control::Frequency, 20., 20000., 1.),
            width: slider(Control::Width, 0.5, 6., 0.1),
            preamp: slider(Control::Preamp, -24., 6., 0.5),
        };
        panel.sync(window, cx);
        panel
    }

    fn profile(&self) -> Profile {
        self.settings.profiles[self.settings.use_b as usize]
    }

    fn sync_band(&self, window: &mut Window, cx: &mut Context<Self>) {
        let band = self.profile().bands[self.selected];
        let (min, max) = frequency_range(self.selected);
        self.frequency.update(cx, |s, cx| {
            s.set_min(min, window, cx);
            s.set_max(max, window, cx);
            s.set_value(band.hz, window, cx);
        });
        self.width
            .update(cx, |s, cx| s.set_value(band.q, window, cx));
    }

    fn sync(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_band(window, cx);
        let profile = self.profile();
        for (slider, band) in self.gains.iter().zip(profile.bands) {
            slider.update(cx, |s, cx| s.set_value(band.db, window, cx));
        }
        self.preamp
            .update(cx, |s, cx| s.set_value(profile.preamp_db, window, cx));
    }

    fn apply(&self, cx: &mut Context<Self>) {
        let _ = self.owner.update(cx, |app, cx| {
            app.playback.equalizer = self.settings;
            app.audio.set_equalizer(self.settings.active());
            App::notify(cx, app.player.entity_id());
        });
        cx.notify();
    }
}

impl Render for EqPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let profile = self.profile();
        let enabled = self.settings.enabled;
        let use_b = self.settings.use_b;
        let selected = self.selected;
        let band = profile.bands[selected];
        let rate = self
            .owner
            .upgrade()
            .map(|app| app.read(cx).playback.snap.sample_rate_hz)
            .filter(|&hz| hz > 0)
            .unwrap_or(48_000);
        let design = profile.design(rate);
        let compact = window.viewport_size().height < px(680.);
        let primary = cx.theme().primary;
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        v_flex()
            .w_full()
            .text_sm()
            .gap(px(if compact { 8. } else { 14. }))
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        Switch::new("eq-power")
                            .label(if enabled { "On" } else { "Off" })
                            .checked(enabled)
                            .on_change(cx.listener(|this, checked, _, cx| {
                                this.settings.enabled = *checked;
                                this.apply(cx);
                            })),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .children([("A", false), ("B", true)].map(|(name, b)| {
                                Button::new(name)
                                    .small()
                                    .outline()
                                    .label(name)
                                    .selected(use_b == b)
                                    .tooltip(format!("Listen to profile {name}"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.settings.use_b = b;
                                        this.settings.enabled = true;
                                        this.sync(window, cx);
                                        this.apply(cx);
                                    }))
                            }))
                            .child(
                                Button::new("copy-eq")
                                    .small()
                                    .ghost()
                                    .label(if use_b { "Copy B to A" } else { "Copy A to B" })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.profiles[(!use_b) as usize] = profile;
                                        this.apply(cx);
                                    })),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .children(PRESETS.map(|(name, values)| {
                        let mut preset = Profile::default();
                        for (band, db) in preset.bands.iter_mut().zip(values) {
                            band.db = f32::from(db);
                        }
                        Button::new(name)
                            .small()
                            .ghost()
                            .label(name)
                            .selected(profile.bands == preset.bands)
                            .when(name == "Flat", |b| b.tooltip("Reset bands and preamp"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.settings.profiles[use_b as usize] = preset;
                                this.settings.enabled = true;
                                this.sync(window, cx);
                                this.apply(cx);
                            }))
                    })),
            )
            .child(response_plot(design, band.hz, enabled, compact, cx))
            .child(
                h_flex()
                    .w_full()
                    .relative()
                    .pl(px(42.))
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .text_xs()
                            .text_color(muted)
                            .child("dB"),
                    )
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .bottom(px(4.))
                            .text_xs()
                            .text_color(muted)
                            .child("Hz"),
                    )
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .top_1_2()
                            .h(px(1.))
                            .bg(border),
                    )
                    .children(self.gains.iter().enumerate().map(|(i, slider)| {
                        let b = profile.bands[i];
                        let hz = if b.hz >= 1000. && b.hz % 1000. == 0. {
                            format!("{}k", b.hz / 1000.)
                        } else {
                            format!("{}", b.hz)
                        };
                        let available = b.hz < rate as f32 * 0.5;
                        v_flex()
                            .flex_1()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_color(if b.db == 0. { muted } else { primary })
                                    .child(if !available {
                                        "—".into()
                                    } else if b.db == 0. {
                                        "0.0".into()
                                    } else {
                                        format!("{:+.1}", b.db)
                                    }),
                            )
                            .child(
                                Slider::new(slider)
                                    .vertical()
                                    .flex_none()
                                    .h(px(if compact { 80. } else { 130. }))
                                    .disabled(!available)
                                    .accessibility_label(format!("{} Hz gain in dB", b.hz)),
                            )
                            .child(
                                Button::new(("eq-select", i))
                                    .small()
                                    .ghost()
                                    .label(hz)
                                    .selected(i == selected)
                                    .tooltip(if available {
                                        "Adjust frequency and Q"
                                    } else {
                                        "Outside output frequency range"
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.selected = i;
                                        this.sync_band(window, cx);
                                        cx.notify();
                                    })),
                            )
                    })),
            )
            .child(
                h_flex()
                    .gap_3()
                    .border_t_1()
                    .border_color(border)
                    .pt_2()
                    .child(div().w(px(82.)).child(format!("{} Hz", band.hz)))
                    .child(
                        Slider::new(&self.frequency).accessibility_label("Centre frequency in Hz"),
                    )
                    .child(div().w(px(48.)).child(format!("Q {:.1}", band.q)))
                    .child(Slider::new(&self.width).accessibility_label("Q (higher is narrower)"))
                    .child(
                        Button::new("eq-reset-band")
                            .small()
                            .ghost()
                            .label("Reset band")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.settings.profiles[use_b as usize].bands[selected] =
                                    Profile::default().bands[selected];
                                this.sync(window, cx);
                                this.apply(cx);
                            })),
                    ),
            )
            .child(
                h_flex()
                    .gap_3()
                    .child("Preamp")
                    .child(
                        div()
                            .w(px(80.))
                            .text_color(primary)
                            .child(format!("{:+.1} dB", design.preamp_db())),
                    )
                    .child(div().flex_1().min_w_0().when(!profile.auto_preamp, |el| {
                        el.child(
                            Slider::new(&self.preamp).accessibility_label("Manual preamp in dB"),
                        )
                    }))
                    .child(
                        Switch::new("eq-auto")
                            .small()
                            .label("Auto headroom")
                            .checked(profile.auto_preamp)
                            .on_change(cx.listener(move |this, checked, _, cx| {
                                this.settings.profiles[use_b as usize].auto_preamp = *checked;
                                this.settings.enabled = true;
                                this.apply(cx);
                            })),
                    ),
            )
    }
}

fn response_plot(
    design: Design,
    selected: f32,
    enabled: bool,
    compact: bool,
    cx: &App,
) -> impl IntoElement {
    // End the plot half an octave above the last fader.
    const SPAN: f64 = 16_000. * std::f64::consts::SQRT_2 / 20.;
    let accent = if enabled {
        cx.theme().primary
    } else {
        cx.theme().muted_foreground
    };
    let grid = cx.theme().border;
    let curve: [f32; 321] =
        std::array::from_fn(|i| design.response_db(20. * SPAN.powf(i as f64 / 320.)) as f32);
    let range = curve.iter().map(|v| v.abs()).fold(12., f32::max).ceil();
    h_flex()
        .gap_2()
        .h(px(if compact { 65. } else { 105. }))
        .child(
            v_flex()
                .w(px(24.))
                .h_full()
                .justify_between()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(format!("+{range}"))
                .child("0 dB")
                .child(format!("-{range}")),
        )
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let pos = |x: f32, y: f32| {
                        point(
                            bounds.left() + bounds.size.width * x,
                            bounds.center().y - (bounds.size.height - px(14.)) * (0.5 * y / range),
                        )
                    };
                    for db in [-range, 0., range] {
                        window.paint_quad(fill(
                            Bounds::new(pos(0., db), size(bounds.size.width, px(1.))),
                            grid,
                        ));
                    }
                    let mut path = PathBuilder::stroke(px(2.));
                    for (i, db) in curve.iter().enumerate() {
                        let p = pos(i as f32 / 320., *db);
                        if i == 0 {
                            path.move_to(p);
                        } else {
                            path.line_to(p);
                        }
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(path, accent);
                    }
                    let x = (selected / 20.).log2() / (SPAN as f32).log2();
                    let p = pos(x, design.response_db(f64::from(selected)) as f32);
                    window.paint_quad(fill(
                        Bounds::new(pos(x, range), size(px(1.), bounds.size.height - px(14.))),
                        accent.opacity(0.45),
                    ));
                    window.paint_quad(
                        fill(
                            Bounds::new(p - point(px(4.), px(4.)), size(px(8.), px(8.))),
                            accent,
                        )
                        .corner_radii(px(4.)),
                    );
                },
            )
            .flex_1()
            .h_full(),
        )
}
