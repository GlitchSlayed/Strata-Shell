//! Timing and mode negotiation for a compositor output.
use smithay::{
    output::{Mode, Output},
    utils::{Physical, Size},
};
use std::time::Duration;

pub const DEFAULT_REFRESH: i32 = 60_000;

pub fn frame_period(refresh_mhz: i32) -> Duration {
    // Wayland rates are in millihertz. Round once, to the nearest nanosecond.
    let rate = u64::try_from(refresh_mhz).unwrap_or(0).max(1000);
    Duration::from_nanos((1_000_000_000_000 + rate / 2) / rate)
}

/// A nested window has one active mode. wl_output has no mode-removal event,
/// but newly bound clients should only discover the live host configuration.
pub fn update_nested_mode(output: &Output, size: Size<i32, Physical>, rate: Option<i32>) -> bool {
    if size.w <= 0 || size.h <= 0 {
        return false;
    }
    let previous = output.current_mode();
    let refresh = rate
        .filter(|r| *r > 0)
        .or_else(|| previous.map(|mode| mode.refresh))
        .unwrap_or(DEFAULT_REFRESH);
    let next = Mode { size, refresh };
    if Some(next) == previous {
        return false;
    }
    // Smithay computes wl_output.mode flags when the current state is sent.
    output.set_preferred(next);
    output.change_current_state(Some(next), None, None, None);
    if let Some(old) = previous {
        output.delete_mode(old);
    }
    true
}

/// The pacing signal that dispatch can use for this snapshot's visible clients.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum CallbackClock {
    #[default]
    Timer,
    /// Dispatch receives this completion only after every selected CRTC flips.
    PageFlip,
}

#[derive(Clone, Copy, Default)]
pub struct FrameCost {
    /// Time on the render worker, excluding waits for this and the preceding KMS flip.
    pub work: Duration,
    /// Time spent waiting for this atomic commit's complete CRTC group.
    pub flip_wait: Duration,
}

/// Dispatch admission is independent of the number of allocated scanout images.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Admission {
    pub mode: Mode,
    pub lock_epoch: u64,
    pub exclusive: bool,
}

impl Admission {
    pub fn allows(self, limit: usize, pending: impl ExactSizeIterator<Item = Self>) -> bool {
        pending.len() < limit
            && (pending.len() == 0 || !self.exclusive)
            && pending.into_iter().all(|previous| previous == self)
    }
}

#[derive(Clone, Copy, Default)]
pub struct FrameQueue {
    recovery: Option<(Mode, u8)>,
}
impl FrameQueue {
    pub fn capacity(self, mode: Mode, dynamic: bool) -> usize {
        if dynamic && self.recovery.is_some_and(|(loaded, _)| loaded == mode) {
            2
        } else {
            1
        }
    }

    pub fn presented(&mut self, mode: Mode, cost: FrameCost) {
        let period = frame_period(mode.refresh);
        // An on-time commit may wait an entire period for scanout. Charge only
        // excess wait so a stalled producer fence can still open the second slot.
        if cost.work + cost.flip_wait.saturating_sub(period) >= period {
            self.recovery = Some((mode, 8));
        } else {
            self.recovery = self.recovery.and_then(|(loaded, remaining)| {
                (loaded == mode && remaining > 1).then(|| (mode, remaining - 1))
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::output::{PhysicalProperties, Subpixel};

    #[test]
    fn admission_drains_exclusive_frames_and_old_modes_or_lock_epochs() {
        let mode = Mode { size: (800, 600).into(), refresh: 60_000 };
        let frame = Admission { mode, lock_epoch: 1, exclusive: false };
        let exclusive = Admission { exclusive: true, ..frame };
        let changed = Admission { mode: Mode { refresh: 144_000, ..mode }, ..frame };
        let unlocked = Admission { lock_epoch: 2, ..frame };

        assert!(exclusive.allows(1, std::iter::empty()));
        assert!(frame.allows(2, [frame].into_iter()));
        assert!(!frame.allows(1, [frame].into_iter()));
        assert!(!frame.allows(2, [frame, frame].into_iter()));
        for boundary in [exclusive, changed, unlocked] {
            assert!(!frame.allows(2, [boundary].into_iter()));
            assert!(!boundary.allows(2, [frame].into_iter()));
        }
        assert!(!exclusive.allows(2, [exclusive].into_iter()));
    }

    #[test]
    fn missing_host_rate_keeps_the_last_valid_mode() {
        let output = Output::new(
            "nested".into(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: String::new(),
                model: String::new(),
                serial_number: String::new(),
            },
        );
        let size = (920, 580).into();
        update_nested_mode(&output, size, None);
        assert_eq!(output.current_mode().unwrap().refresh, DEFAULT_REFRESH);
        for rate in [60_000, 144_000, 59_940, 120_000] {
            update_nested_mode(&output, size, Some(rate));
            update_nested_mode(&output, size, None);
            update_nested_mode(&output, (0, 580).into(), Some(60_000));
            update_nested_mode(&output, (1001, 637).into(), Some(0));
            let expected = Mode {
                size: (1001, 637).into(),
                refresh: rate,
            };
            assert_eq!(output.modes(), vec![expected]);
            assert_eq!(output.current_mode(), Some(expected));
            assert_eq!(output.preferred_mode(), Some(expected));
        }
    }

    #[test]
    fn scanout_waits_are_budgeted_at_the_rate_of_the_submitted_output() {
        let mut queue = FrameQueue::default();
        let mode = Mode {
            size: (640, 480).into(),
            refresh: 59_940,
        };
        let period = frame_period(mode.refresh);
        let mut cost = FrameCost {
            work: period / 2,
            flip_wait: period,
        };
        queue.presented(mode, cost);
        assert_eq!(queue.capacity(mode, true), 1);
        cost.flip_wait += period - cost.work;
        queue.presented(mode, cost);
        assert_eq!(queue.capacity(mode, true), 2);
        for _ in 0..8 {
            queue.presented(
                mode,
                FrameCost {
                    work: Duration::ZERO,
                    flip_wait: period,
                },
            );
        }
        assert_eq!(queue.capacity(mode, true), 1);
        queue.presented(
            mode,
            FrameCost {
                work: Duration::ZERO,
                flip_wait: period * 2,
            },
        );
        assert_eq!(queue.capacity(mode, true), 2);
    }

    #[test]
    fn slow_frames_only_expand_the_queue_for_the_measured_mode() {
        let slow = Mode {
            size: (920, 580).into(),
            refresh: 59_940,
        };
        let fast = Mode {
            refresh: 144_000,
            ..slow
        };
        let cost = FrameCost {
            work: Duration::from_millis(9),
            ..Default::default()
        };
        let mut queue = FrameQueue::default();
        assert_eq!(frame_period(slow.refresh).as_nanos(), 16_683_350);
        queue.presented(slow, cost);
        assert_eq!(queue.capacity(slow, true), 1);
        queue.presented(fast, cost);
        assert_eq!(queue.capacity(slow, true), 1);
        assert_eq!(queue.capacity(fast, false), 1);
        for _ in 0..8 {
            assert_eq!(queue.capacity(fast, true), 2);
            queue.presented(fast, FrameCost::default());
        }
        assert_eq!(queue.capacity(fast, true), 1);
    }
}
