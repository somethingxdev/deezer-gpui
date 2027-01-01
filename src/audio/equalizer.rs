//! Parametric EQ. Design filters on the control thread, process only audible PCM.
use serde::{Deserialize, Serialize};
use std::f64::consts::TAU;

pub const CENTERS: [f32; 10] = [
    31., 63., 125., 250., 500., 1000., 2000., 4000., 8000., 16000.,
];
pub const BANDS: usize = CENTERS.len();

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Band {
    pub hz: f32,
    pub db: f32,
    pub q: f32,
}

pub fn frequency_range(index: usize) -> (f32, f32) {
    let edges = [
        20., 44., 88., 177., 354., 707., 1414., 2828., 5657., 11314., 20000.,
    ];
    (edges[index], edges[index + 1])
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub bands: [Band; BANDS],
    pub auto_preamp: bool,
    pub preamp_db: f32,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            bands: CENTERS.map(|hz| Band { hz, db: 0., q: 1.4 }),
            auto_preamp: true,
            preamp_db: 0.,
        }
    }
}

impl Profile {
    pub fn sanitize(&mut self) {
        for (i, band) in self.bands.iter_mut().enumerate() {
            let (lo, hi) = frequency_range(i);
            band.hz = band.hz.clamp(lo, hi);
            band.db = band.db.clamp(-12., 12.);
            band.q = band.q.clamp(0.5, 6.);
        }
        self.preamp_db = self.preamp_db.clamp(-24., 6.);
    }

    pub fn design(mut self, rate: u32) -> Design {
        self.sanitize();
        let filters = self.bands.map(|b| Filter::new(b, rate));
        let mut design = Design {
            filters,
            rate,
            preamp: 1.,
        };
        let db = if self.auto_preamp {
            // Include the exact centres so narrow peaks don't fall between grid points.
            let peak = (0..=512)
                .map(|i| 20. * 1000_f64.powf(i as f64 / 512.))
                .chain(self.bands.map(|b| f64::from(b.hz)))
                .map(|hz| design.response_db(hz))
                .fold(0., f64::max);
            -peak
        } else {
            f64::from(self.preamp_db)
        };
        design.preamp = 10_f64.powf(db / 20.);
        design
    }
}

// RBJ peaking EQ factored as dry + scaled unity-peak bandpass. This lets
// the gain fade all the way to zero without residual feedback in the dry path.
#[derive(Clone, Copy, Default)]
struct Filter {
    a1: f64,
    a2: f64,
    mix: f64,
}

impl Filter {
    fn new(band: Band, rate: u32) -> Self {
        if band.hz >= rate as f32 * 0.5 || band.db == 0. {
            return Self::default();
        }
        let (sin, cos) = (TAU * f64::from(band.hz) / f64::from(rate)).sin_cos();
        let a = 10_f64.powf(f64::from(band.db) / 40.);
        let alpha = sin / (2. * f64::from(band.q) * a);
        Self {
            a1: -2. * cos / (1. + alpha),
            a2: (1. - alpha) / (1. + alpha),
            mix: a * a - 1.,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Design {
    filters: [Filter; BANDS],
    rate: u32,
    preamp: f64,
}

impl Design {
    pub(super) fn bypass() -> Self {
        Self {
            filters: [Filter::default(); BANDS],
            rate: 0,
            preamp: 1.,
        }
    }

    pub fn preamp_db(&self) -> f64 {
        20. * self.preamp.log10()
    }

    /// Combined response before the master preamp.
    pub fn response_db(&self, hz: f64) -> f64 {
        if hz >= f64::from(self.rate) / 2. {
            return 0.;
        }
        let (sin, cos) = (TAU * hz / f64::from(self.rate)).sin_cos();
        let mut power = 1.;
        for f in &self.filters {
            if f.mix != 0. {
                let re = ((1. + f.a2) * cos + f.a1).powi(2);
                let im = ((1. - f.a2) * sin).powi(2);
                power *= (re + im * (1. + f.mix).powi(2)) / (re + im);
            }
        }
        10. * power.log10()
    }

    fn flat(&self) -> bool {
        self.preamp == 1. && self.filters.iter().all(|f| f.mix == 0.)
    }
}

#[derive(Clone, Copy, Default)]
struct History {
    x1: f64,
    x2: f64,
    y1: f64,
    y2: f64,
}

impl History {
    fn run(&mut self, f: &Filter, x: f64) -> f64 {
        let y = (1. - f.a2) * 0.5 * (x - self.x2) - f.a1 * self.y1 - f.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = if y.abs() < 1e-30 { 0. } else { y };
        x + y * f.mix
    }
}

pub(super) struct Equalizer {
    updates: triple_buffer::Output<Design>,
    current: Design,
    history: Vec<[History; BANDS]>,
    ramp_frames: u32,
    remaining: u32,
    limiter: f64,
    release: f64,
    fresh: bool,
}

impl Equalizer {
    pub fn new(rate: u32, channels: usize) -> (triple_buffer::Input<Design>, Self) {
        let current = Design::bypass();
        let (input, updates) = triple_buffer::triple_buffer(&current);
        (
            input,
            Self {
                updates,
                current,
                history: vec![[History::default(); BANDS]; channels],
                ramp_frames: (rate / 50).max(1),
                remaining: 0,
                limiter: 1.,
                release: 1. - (-1. / (0.08 * f64::from(rate))).exp(),
                fresh: true,
            },
        )
    }

    pub fn reset(&mut self) {
        self.history.fill([History::default(); BANDS]);
        self.limiter = 1.;
        self.fresh = true;
    }

    pub fn process(&mut self, samples: &mut [f32], volume: f32) {
        if samples.is_empty() {
            return;
        }
        if self.fresh {
            self.current = *self.updates.read();
            self.remaining = 0;
            self.fresh = false;
        } else if self.updates.update() {
            self.remaining = self.ramp_frames;
            for (i, f) in self.current.filters.iter_mut().enumerate() {
                if f.mix == 0. {
                    *f = self.updates.output_buffer().filters[i];
                    f.mix = 0.;
                    for channel in &mut self.history {
                        channel[i] = History::default();
                    }
                }
            }
        }
        let target = self.updates.output_buffer();
        if self.remaining == 0 && target.flat() && self.limiter == 1. {
            if volume != 1. {
                for s in samples {
                    *s *= volume;
                }
            }
            return;
        }
        for frame in samples.chunks_exact_mut(self.history.len()) {
            if self.remaining > 0 {
                let step = 1. / f64::from(self.remaining);
                self.current.preamp += (target.preamp - self.current.preamp) * step;
                for (f, t) in self.current.filters.iter_mut().zip(&target.filters) {
                    if t.mix != 0. {
                        f.a1 += (t.a1 - f.a1) * step;
                        f.a2 += (t.a2 - f.a2) * step;
                    }
                    f.mix += (t.mix - f.mix) * step;
                }
                self.remaining -= 1;
                if self.remaining == 0 {
                    self.current = *target;
                }
            }
            let mut peak = 0_f64;
            for (sample, history) in frame.iter_mut().zip(&mut self.history) {
                let mut x = f64::from(*sample);
                if !x.is_finite() {
                    x = 0.;
                }
                for (filter, state) in self.current.filters.iter().zip(history) {
                    if filter.mix != 0. {
                        x = state.run(filter, x);
                    }
                }
                *sample = (x * self.current.preamp * f64::from(volume)) as f32;
                peak = peak.max(f64::from(sample.abs()));
            }
            // Instant attack, 80 ms release, one gain for all channels.
            self.limiter += (1. - self.limiter) * self.release;
            if peak * self.limiter > 1. {
                self.limiter = 1. / peak;
            } else if self.limiter > 0.999999 {
                self.limiter = 1.;
            }
            if self.limiter < 1. {
                for s in frame {
                    *s = (f64::from(*s) * self.limiter) as f32;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measured_response_matches_graph_across_devices() {
        let mut profile = Profile {
            auto_preamp: false,
            ..Default::default()
        };
        profile.bands[5].db = 6.;
        profile.bands[0].db = -5.;
        profile.bands[9].db = 4.;
        for rate in [32000, 44100, 48000, 96000] {
            let design = profile.design(rate);
            assert!((design.response_db(1000.) - 6.).abs() < 0.05);
            if rate == 32000 {
                assert_eq!(design.response_db(16000.), 0.);
            }
            for hz in [31., 1000., 16000.] {
                if hz >= rate as f64 / 2. {
                    continue;
                }
                let (mut tx, mut eq) = Equalizer::new(rate, 2);
                tx.write(design);
                let mut samples = vec![0.; rate as usize * 4];
                for (i, frame) in samples.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                    frame[0] = (TAU * hz * i as f64 / rate as f64).sin() as f32 * 0.125;
                }
                eq.process(&mut samples, 1.);
                let mut energy = 0.;
                for frame in samples[rate as usize * 2..].as_chunks::<2>().0 {
                    assert_eq!(frame[1], 0.);
                    energy += f64::from(frame[0]).powi(2);
                }
                let measured = 10. * (energy * 128. / rate as f64).log10();
                assert!(
                    (measured - design.response_db(hz)).abs() < 0.01,
                    "{rate} Hz, {hz}: {measured}"
                );
            }
        }
    }

    #[test]
    fn headroom_accounts_for_overlap_and_limiter_preserves_stereo_balance() {
        let mut profile = Profile::default();
        profile.bands[4].db = 6.;
        profile.bands[5].db = 6.;
        let design = profile.design(48000);
        assert!(design.preamp_db() < -6.);
        assert!(design.preamp_db() + design.response_db(1000.) <= 0.001);
        profile.auto_preamp = false;
        profile.preamp_db = 6.;
        let (mut tx, mut eq) = Equalizer::new(48000, 2);
        tx.write(profile.design(48000));
        let mut frames = [1., -0.5, 0.75, -0.375];
        eq.process(&mut frames, 1.);
        assert_eq!(frames[0], 1.);
        for pair in frames.as_chunks::<2>().0 {
            assert!(pair[0].abs() <= 1.);
            assert_eq!(pair[0], -2. * pair[1]);
        }
    }

    #[test]
    fn latest_change_ramps_across_callbacks_then_bypasses_exactly() {
        let (mut tx, mut eq) = Equalizer::new(48000, 1);
        let mut samples = [0.25; 480];
        eq.process(&mut samples, 1.);
        assert_eq!(samples, [0.25; 480]);
        let profile = Profile {
            auto_preamp: false,
            preamp_db: -12.,
            ..Default::default()
        };
        tx.write(profile.design(48000));
        eq.process(&mut samples, 1.);
        assert!((samples[0] - 0.25).abs() < 0.001);
        assert!(samples.windows(2).all(|p| p[0] > p[1]));
        samples.fill(0.25);
        eq.process(&mut samples, 1.);
        assert!((samples[479] - 0.0628).abs() < 0.001);
        tx.write(profile.design(48000));
        tx.write(Design::bypass());
        eq.process(&mut [0.; 960], 1.);
        samples.fill(0.25);
        eq.process(&mut samples, 0.5);
        assert_eq!(samples, [0.125; 480]);
    }
}
