//! Measure allocator requests for renderer damage histories in isolation.
use smithay::{
    backend::renderer::utils::{DamageBag, RendererSurfaceState},
    utils::{Buffer, Rectangle},
};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    hint::black_box,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};

struct CountingAllocator;
static ALLOCATED: AtomicUsize = AtomicUsize::new(0);
static FREED: AtomicUsize = AtomicUsize::new(0);
static ALLOCS: AtomicUsize = AtomicUsize::new(0);

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

// All memory comes from System. Counter updates perform no allocations.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            ALLOCATED.fetch_add(layout.size(), Relaxed);
            ALLOCS.fetch_add(1, Relaxed);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        FREED.fetch_add(layout.size(), Relaxed);
        unsafe { System.dealloc(ptr, layout) };
    }
}

fn retained() -> usize {
    ALLOCATED.load(Relaxed) - FREED.load(Relaxed)
}

fn main() {
    println!(
        "depth,rectangles,shared,empty_surface_bytes,history_bytes,update_allocations,update_bytes"
    );
    let initial = retained();
    let surface = RendererSurfaceState::default();
    let empty_surface = retained() - initial;
    drop(black_box(surface));
    for depth in [4, 8, 16] {
        for rectangles in [1, 4, 16, 32] {
            for shared in [false, true] {
                let initial = retained();
                let mut history = DamageBag::<i32, Buffer>::new(depth);
                let damage = |offset: i32| {
                    (0..rectangles)
                        .map(move |i| Rectangle::new((i * 3, offset).into(), (1, 1).into()))
                };
                for i in 0..=depth {
                    history.add(damage(i as i32));
                }
                let history_bytes = retained() - initial;
                let bytes = ALLOCATED.load(Relaxed);
                let allocations = ALLOCS.load(Relaxed);
                let snapshot = shared.then(|| history.snapshot());
                history.add(damage(32));
                black_box(&history);
                black_box(&snapshot);
                let update_bytes = ALLOCATED.load(Relaxed) - bytes;
                let update_allocations = ALLOCS.load(Relaxed) - allocations;
                drop((snapshot, history));
                assert_eq!(retained(), initial);
                println!(
                    "{depth},{rectangles},{shared},{empty_surface},{history_bytes},{update_allocations},{update_bytes}"
                );
            }
        }
    }
}
