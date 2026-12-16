//! Critical damping in page-width units. The clock is supplied by the stage,
//! so sampling does not depend on how many refreshes an output has delivered.
#[derive(Debug, Default, Clone, Copy)]
struct State {
    position: f64,
    velocity: f64,
}

impl State {
    const REST: Self = Self {
        position: 1.,
        velocity: 0.,
    };
    // Twelve time constants reach both rest thresholds within the former
    // 250ms page transition. No separate timer or idle tail is needed.
    const RATE: f64 = 12. / 0.25;

    fn advance(self, seconds: f64) -> Self {
        if seconds <= 0. {
            return self;
        }
        // All reachable tracks have |v| <= RATE. After a long suspension
        // there is no useful motion left; don't replay a backlog of frames.
        if !seconds.is_finite() || seconds >= 1. {
            return Self::REST;
        }
        // y = x - 1 solves y'' + 2 w y' + w^2 y = 0.
        let offset = self.position - 1.;
        let b = self.velocity + Self::RATE * offset;
        let decay = (-Self::RATE * seconds).exp();
        let displacement = (offset + b * seconds) * decay;
        let velocity = (self.velocity - Self::RATE * b * seconds) * decay;
        if displacement.abs() < 0.0001 && velocity.abs() < 0.004 {
            return Self::REST;
        }
        Self {
            position: (1. + displacement).clamp(0., 1.),
            velocity,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Slide {
    from: usize,
    to: usize,
    start: State,
    // A frozen mix is not the page it depicts. It cannot substitute for that
    // page on a later reverse; fall back to capturing the intermediate view.
    source_is_page: bool,
}

impl Slide {
    pub(super) fn new(from: usize, to: usize) -> Self {
        Self {
            from,
            to,
            start: State::default(),
            source_is_page: true,
        }
    }

    pub(super) fn forward(self) -> bool {
        self.to > self.from
    }

    pub(super) fn progress(self, seconds: f64) -> f32 {
        let state = self.start.advance(seconds);
        if state.position == 1. && state.velocity == 0. {
            1.
        } else {
            // A very early reversal can round to 1.0 before velocity settles.
            (state.position as f32).min(1. - f32::EPSILON)
        }
    }

    /// True means the old and current endpoint textures should swap. Reversing
    /// the axis changes the signs in page coordinates, not the visible velocity.
    pub(super) fn interrupt(&mut self, previous: Option<(Self, f64)>) -> bool {
        self.source_is_page = false;
        let Some((last, seconds)) = previous else {
            return false;
        };
        let sample = last.start.advance(seconds);
        if last.source_is_page && self.to == last.from && self.from == last.to {
            self.start = State {
                position: 1. - sample.position,
                velocity: -sample.velocity,
            };
            self.source_is_page = true;
            return true;
        }
        if self.from == last.to && self.forward() == last.forward() {
            self.start.velocity = sample.velocity.max(0.);
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reversal_preserves_position_and_velocity_in_display_coordinates() {
        for (a, b) in [(1, 2), (5, 2)] {
            for ms in [0, 1, 4, 16, 33, 50, 92, 135, 242, 320] {
                let first = Slide::new(a, b);
                let now = f64::from(ms) / 1000.;
                let before = first.start.advance(now);
                let mut reverse = Slide::new(b, a);
                assert!(reverse.interrupt(Some((first, now))));
                assert!((before.position + reverse.start.position - 1.).abs() < 1e-12);
                assert_eq!(before.velocity, -reverse.start.velocity);
                if (16..=92).contains(&ms) {
                    assert!(reverse.progress(0.0001) < reverse.progress(0.));
                }
                assert_eq!(reverse.progress(0.5), 1.);
            }
        }
    }

    #[test]
    fn repeated_switches_are_bounded_and_settle_after_input_stops() {
        let mut slide = Slide::new(0, 1);
        for i in 0..1000 {
            let delta = [0.0001, 1. / 240., 1. / 75., 1. / 60., 0.12][i % 5];
            let p = slide.progress(delta);
            assert!((0. ..=1.).contains(&p));
            let mut next = Slide::new(slide.to, slide.from);
            assert!(next.interrupt(Some((slide, delta))));
            assert!((1. - p - next.progress(0.)).abs() < 2e-6);
            assert!(next.start.velocity.abs() <= State::RATE);
            slide = next;
        }
        assert_eq!(slide.progress(0.5), 1.);
        assert_eq!(slide.progress(3600.), 1.);
    }

    #[test]
    fn changing_direction_over_a_frozen_mix_never_reuses_a_false_endpoint() {
        let first = Slide::new(2, 3);
        let mut second = Slide::new(3, 4);
        assert!(!second.interrupt(Some((first, 0.03))));
        assert_eq!(second.start.velocity, first.start.advance(0.03).velocity);
        let mut back = Slide::new(4, 3);
        assert!(!back.interrupt(Some((second, 0.04))));
        assert_eq!(back.progress(0.), 0.);
        let mut unrelated = Slide::new(2, 3);
        assert!(!unrelated.interrupt(None));
        assert!(!unrelated.source_is_page);
    }

    #[test]
    #[ignore = "requires an EGL device with a GLES renderer"]
    fn workspace_reversal_swaps_real_pages_without_a_frozen_copy() {
        use super::super::{Page, Stage, View};
        use smithay::{
            backend::{
                allocator::Fourcc,
                renderer::{Bind, ExportMem, ImportMem, Offscreen, gles::GlesRenderer},
            },
            utils::Rectangle,
        };
        use std::time::Instant;

        let mut gpu = crate::presentation::test_gpu(true);
        let rounded = crate::effects::rounded_program(&mut gpu).unwrap();
        let (w, h) = (640, 480);
        let size = (w, h).into();
        let page = |index| View {
            page: Page::Overview,
            picker_workspace: Some(index),
            workspace_radius: 20.,
            ..View::workspace(1.)
        };
        let speed = 0.0005;
        let mut stage = Stage::default();
        let mut textures = Vec::new();
        for (i, color) in [[255, 0, 0, 255], [0, 0, 255, 255]].into_iter().enumerate() {
            stage
                .prepare(&mut gpu, size, page(i), true, speed, &rounded)
                .unwrap();
            let texture = gpu
                .import_memory(
                    &color.repeat((w * h) as usize),
                    Fourcc::Abgr8888,
                    (w, h).into(),
                    false,
                )
                .unwrap();
            textures.push(texture.tex_id());
            stage.current = Some(texture);
        }
        let mut output = gpu.create_buffer(Fourcc::Abgr8888, (w, h).into()).unwrap();
        let mut seam = |stage: &mut Stage, gpu: &mut GlesRenderer| {
            {
                let mut framebuffer = gpu.bind(&mut output).unwrap();
                stage
                    .draw(gpu, &mut framebuffer, size, speed, &rounded)
                    .unwrap();
            }
            let mapping = gpu
                .copy_texture(
                    &output,
                    Rectangle::from_size((w, h).into()),
                    Fourcc::Abgr8888,
                )
                .unwrap();
            let pixels = gpu.map_texture(&mapping).unwrap();
            let (x, y, width, height) = crate::shell::Shell::preview(w, h);
            let row = y + height / 2;
            let red = (x..x + width)
                .filter(|px| pixels[((row * w + px) * 4) as usize] > 128)
                .count();
            assert!(red > 0 && red < width as usize);
            red
        };
        // 50ms into the animation, slowed so the two readbacks straddle
        // effectively the same instant, independent of the output refresh.
        stage.motion.as_mut().unwrap().1 = Instant::now() - std::time::Duration::from_secs(100);
        let before = seam(&mut stage, &mut gpu);
        stage
            .prepare(&mut gpu, size, page(0), true, speed, &rounded)
            .unwrap();
        assert_eq!(stage.target().tex_id(), textures[0]);
        assert_eq!(stage.old.as_ref().unwrap().tex_id(), textures[1]);
        let after = seam(&mut stage, &mut gpu);
        assert!(before.abs_diff(after) <= 2, "seam {before} became {after}");
        stage
            .prepare(&mut gpu, size, page(1), false, speed, &rounded)
            .unwrap();
        assert!(!stage.active() && stage.old.is_none());
        stage
            .prepare(&mut gpu, size, page(0), true, speed, &rounded)
            .unwrap();
        assert!(stage.active());
        let larger = View {
            scale: 1.5,
            ..page(0)
        };
        stage
            .prepare(&mut gpu, size, larger, true, speed, &rounded)
            .unwrap();
        assert!(!stage.active() && stage.old.is_none());
    }

    #[test]
    fn fixed_clock_samples_agree_across_refresh_rates_and_end_exactly() {
        for hz in [60, 75, 90, 120, 144, 240] {
            let dt = 1. / f64::from(hz);
            let slide = Slide::new(0, 1);
            let mut sample = State::default();
            let mut prior = 0.;
            for i in 1..=hz {
                sample = sample.advance(dt);
                let phase = slide.progress(f64::from(i) * dt);
                assert!((sample.position - f64::from(phase)).abs() < 1e-6);
                assert!(phase >= prior && phase <= 1.);
                if f64::from(i) * dt >= 0.25 {
                    assert_eq!(phase, 1.);
                }
                prior = phase;
            }
        }
    }
}
