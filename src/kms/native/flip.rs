//! Owned KMS event and trace state. Each presentation waits for the controllers belonging to its output group.
use super::{Connector, FlipEvents};
use crate::output_damage::DamageSet;
use std::{
    fs::File,
    io::{self, Write},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

pub(super) struct Submitted {
    pub(super) damage: DamageSet,
    pub(super) repair_pixels: i64,
    pub(super) fenced: bool,
    pub(super) hint: super::damage::Report,
    // Only take timestamps when the KMS trace is open.
    pub(super) timing: Option<(Duration, Instant)>,
}

#[derive(Default)]
pub(super) struct FlipTiming {
    pub(super) transfer: Duration,
    pub(super) commit: Duration,
    pub(super) ahead: Duration,
    pub(super) wait: Duration,
    pub(super) ahead_start_us: u64,
    pub(super) precollected: usize,
}

#[derive(Default)]
pub(super) struct Trace {
    file: Option<File>,
    row: String,
    pub(super) monotonic: bool,
}
impl Trace {
    pub(super) fn open(output: &super::Connector) -> Self {
        let card = &output.card;
        let file = std::env::var_os("STRATA_PROFILE_KMS_FRAMES").and_then(|mut path| {
            if output.flip_router.is_some() {
                path.push(format!(".crtc-{}", u32::from(output.heads[0].crtc)));
            }
            let create = || -> std::io::Result<File> {
                let mut file=File::create_new(path)?;
                writeln!(file,"crtc,sequence,event_us,transfer_us,commit_to_flip_us,damage_pixels,repair_pixels,transfer,input_fence,plane_tests,plane_rejections,mirror_events,damage_blob,damage_rects,damage_clip_pixels,damage_planes,damage_blob_created,damage_hint_rejected,lookahead_us,flip_wait_us,lookahead_start_us,event_observed_us,precollected_crtcs")?;
                Ok(file)
            };
            create().inspect_err(|e|eprintln!("Could not start KMS frame trace: {e}")).ok()
        });
        use smithay::reexports::drm::{Device, DriverCapability};
        let monotonic = file.is_some()
            && card
                .get_driver_capability(DriverCapability::MonotonicTimestamp)
                .ok()
                == Some(1);
        Self {
            monotonic,
            file,
            row: String::new(),
        }
    }
    pub(super) fn enabled(&self) -> bool {
        self.file.is_some()
    }
    pub(super) fn record(
        &mut self,
        events: &FlipEvents,
        [tests, rejected]: [u32; 2],
        times: FlipTiming,
        pixels: [i64; 2],
        transfer: &str,
        fenced: bool,
        hint: super::damage::Report,
    ) {
        let Some(file) = &mut self.file else { return };
        use std::fmt::Write as _;
        let observed_us = if self.monotonic {
            Preparation::now()
        } else {
            0
        };
        let flip = events.primary.as_ref().expect("confirmed KMS flip");
        let row = &mut self.row;
        row.clear();
        write!(
            row,
            "{},{},{},{},{},{},{},{},{},{tests},{rejected},",
            u32::from(flip.crtc),
            flip.frame,
            flip.duration.as_micros(),
            times.transfer.as_micros(),
            times.commit.as_micros(),
            pixels[0],
            pixels[1],
            transfer,
            u8::from(fenced)
        )
        .unwrap();
        for (i, event) in events.mirrors.iter().enumerate() {
            if i != 0 {
                row.push('|');
            }
            write!(
                row,
                "{}:{}:{}",
                u32::from(event.crtc),
                event.frame,
                event.duration.as_micros()
            )
            .unwrap();
        }
        writeln!(
            row,
            ",{},{},{},{},{},{},{},{},{},{},{}",
            hint.blob,
            hint.rects,
            hint.pixels,
            hint.planes,
            u8::from(hint.created),
            u8::from(hint.rejected),
            times.ahead.as_micros(),
            times.wait.as_micros(),
            times.ahead_start_us,
            observed_us,
            times.precollected
        )
        .unwrap();
        if let Err(error) = file.write_all(row.as_bytes()) {
            eprintln!("Could not record KMS frame: {error}");
            self.file = None;
        }
    }
}

// Tracing alone samples these timestamps. The presentation thread can observe
// how far the render worker got without delaying the client's feedback.
#[derive(Default)]
pub(crate) struct Preparation {
    start: AtomicU64,
    end: AtomicU64,
}
impl Preparation {
    fn now() -> u64 {
        smithay::utils::Clock::<smithay::utils::Monotonic>::new()
            .now()
            .as_micros()
    }
    pub(crate) fn reset(&self) {
        self.start.store(0, Ordering::Relaxed);
        self.end.store(0, Ordering::Relaxed);
    }
    pub(crate) fn begin(&self) {
        self.start.store(Self::now(), Ordering::Release);
    }
    pub(crate) fn end(&self) {
        self.end.store(Self::now(), Ordering::Release);
    }
    fn interval(&self) -> (u64, Duration) {
        let now = Self::now();
        let start = self.start.load(Ordering::Acquire);
        let stop = self.end.load(Ordering::Acquire);
        let end = if stop == 0 { now } else { now.min(stop) };
        let duration = if start == 0 {
            0
        } else {
            end.saturating_sub(start)
        };
        (start, Duration::from_micros(duration))
    }
}

pub(crate) struct PageFlip {
    pub(super) output: Arc<Connector>,
    pub(super) events: FlipEvents,
    pub(super) trace: Trace,
    pub(super) frame: Submitted,
    pub(super) route: &'static str,
    pub(super) tests: [u32; 2],
}

impl PageFlip {
    pub(crate) fn wait(&mut self, preparation: Option<&Preparation>) -> io::Result<Duration> {
        let start = Instant::now();
        let precollected = self.events.count();
        self.output.wait_flip(&mut self.events)?;
        let wait = start.elapsed();
        if let Some((transfer, submitted)) = self.frame.timing {
            let (ahead_start_us, ahead) =
                preparation.map(Preparation::interval).unwrap_or_default();
            let timing = FlipTiming {
                transfer,
                commit: submitted.elapsed(),
                ahead,
                wait,
                ahead_start_us,
                precollected,
            };
            self.trace.record(
                &self.events,
                self.tests,
                timing,
                [self.frame.damage.pixels(), self.frame.repair_pixels],
                self.route,
                self.frame.fenced,
                self.frame.hint,
            );
        }
        Ok(wait)
    }
}
