//! Reuse the storage of compositor-owned RGBA snapshots after their final reader releases it.
use super::Raster;
use crate::shell_ui::ComponentTrace;
use arrayvec::ArrayVec;
use smithay::backend::renderer::element::memory::{MemoryBuffer, MemoryRenderBuffer};
use std::{rc::Rc, time::Instant};

/// A component may keep its raster allocation as its visible content shrinks.
/// Release it on a new presentation or when more than half would be unused.
#[derive(Default)]
pub struct RetainedHeight<K>(Option<(K, i32)>);

impl<K: PartialEq> RetainedHeight<K> {
    pub fn resolve(&mut self, key: Option<K>, required: i32) -> i32 {
        let height = self
            .0
            .as_ref()
            .filter(|(previous, height)| {
                Some(previous) == key.as_ref() && *height <= required.saturating_mul(2)
            })
            .map_or(required, |(_, height)| required.max(*height));
        self.0 = key.map(|key| (key, height));
        height
    }
}

#[derive(Default)]
pub struct RasterPool {
    recent: ArrayVec<MemoryBuffer, 2>,
    size: (i32, i32),
    trace: Option<Rc<ComponentTrace>>,
}

impl RasterPool {
    pub fn new(trace: Option<Rc<ComponentTrace>>) -> Self {
        Self {
            trace,
            ..Self::default()
        }
    }

    pub fn acquire(&mut self, logical: (i32, i32), scale: f64) -> Raster {
        let start = self.trace.as_ref().map(|_| Instant::now());
        let size = Raster::physical_size(logical, scale);
        if self.size != size {
            self.recent.clear();
            self.size = size;
        }
        let (raster, event) = match self.take_released() {
            Some(mut bytes) => {
                bytes.fill(0);
                (Raster { bytes, size, scale }, "reuse")
            }
            None => (Raster::new(logical, scale), "allocate"),
        };
        if let (Some(trace), Some(start)) = (&self.trace, start) {
            trace.record("shell-raster", event, start, Some(raster.len()));
        }
        raster
    }

    fn take_released(&mut self) -> Option<Vec<u8>> {
        for _ in 0..self.recent.len() {
            // An in-flight frame may still sample this snapshot on another thread.
            match self.recent.remove(0).try_into_vec() {
                Ok(bytes) => return Some(bytes),
                Err(shared) => self.recent.push(shared),
            }
        }
        None
    }

    pub fn publish(&mut self, raster: Raster) -> MemoryRenderBuffer {
        let matches = raster.size == self.size;
        let buffer = raster.into_buffer();
        if matches {
            if self.recent.is_full() {
                self.recent.remove(0);
            }
            self.recent.push(buffer.memory());
        }
        buffer
    }

    pub fn clear(&mut self) {
        self.recent.clear();
        self.size = (0, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn retained_height_follows_component_lifetime_and_bounds_slack() {
        let mut extent = RetainedHeight::default();
        assert_eq!(extent.resolve(Some(1), 100), 100);
        assert_eq!(extent.resolve(Some(1), 160), 160);
        assert_eq!(extent.resolve(Some(1), 90), 160);
        assert_eq!(extent.resolve(Some(1), 70), 70);
        assert_eq!(extent.resolve(Some(2), 64), 64);
        assert_eq!(extent.resolve(None, 32), 32);
        assert_eq!(extent.resolve(Some(2), 52), 52);
    }

    #[test]
    fn held_render_and_pixel_snapshots_survive_recycling() {
        let mut pool = RasterPool::default();
        let mut a = pool.acquire((25, 19), 1.25);
        assert_eq!(a.size, (31, 24));
        a.fill(93);
        let original = a.as_ptr() as usize;
        let first = pool.publish(a);
        let pixels = first.memory();
        let (release, wait) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            wait.recv().unwrap();
            assert!(first.memory().iter().all(|&v| v == 93));
        });
        let mut b = pool.acquire((25, 19), 1.25);
        assert_ne!(b.as_ptr() as usize, original);
        assert!(b.iter().all(|&v| v == 0));
        b.fill(17);
        let second = pool.publish(b);
        release.send(()).unwrap();
        worker.join().unwrap();
        // Even after the rendering object is gone, the independent CPU reader
        // prevents a writer from reclaiming its bytes.
        let busy = pool.acquire((25, 19), 1.25);
        assert_ne!(busy.as_ptr() as usize, original);
        drop(busy);
        assert!(pixels.iter().all(|&v| v == 93));
        drop(pixels);
        let reused = pool.acquire((25, 19), 1.25);
        assert_eq!(reused.as_ptr() as usize, original);
        assert!(reused.iter().all(|&v| v == 0));
        assert!(second.memory().iter().all(|&v| v == 17));
    }

    #[test]
    fn geometry_changes_and_reset_release_the_history_and_preserve_live_frames() {
        let mut pool = RasterPool::default();
        let mut held = Vec::new();
        for value in 1..=6 {
            let mut raster = pool.acquire((41, 18), 1.75);
            raster.fill(value);
            held.push(pool.publish(raster));
            assert!(pool.recent.len() <= 2);
        }
        let old_work = pool.acquire((41, 18), 1.75);
        let small = pool.acquire((9, 4), 1.25);
        assert_eq!(small.size, (11, 5));
        assert!(pool.recent.is_empty());
        drop(pool.publish(old_work));
        assert!(pool.recent.is_empty());
        let small = pool.publish(small);
        assert_eq!(pool.recent.len(), 1);
        pool.clear();
        assert!(pool.recent.is_empty());
        for (i, buffer) in held.iter().enumerate() {
            assert!(buffer.memory().iter().all(|&v| v == i as u8 + 1));
        }
        assert!(small.memory().iter().all(|&v| v == 0));
    }
}
