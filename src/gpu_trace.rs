//! Asynchronous presentation-context timestamps for the optional frame recorder.
use smithay::backend::renderer::gles::{GlesRenderer, ffi};
use std::{
    ffi::CStr,
    fs::File,
    io::{self, Write},
    path::Path,
    time::{Duration, Instant},
};

#[derive(Default)]
struct Slot {
    queries: [u32; 4],
    pending: Option<u64>,
}

pub struct GpuTrace {
    file: Option<File>,
    gl: ffi::Gles2,
    slots: [Slot; 8],
    active: Option<usize>,
    context_unavailable: bool,
}

impl GpuTrace {
    pub fn open(path: &Path, renderer: &mut GlesRenderer) -> io::Result<Option<Self>> {
        let mut file = File::create_new(path)?;
        writeln!(file, "frame_id,status,scene_ns,compose_ns,output_ns")?;
        let gl = renderer.with_context(|gl| unsafe {
            let extensions = gl.GetString(ffi::EXTENSIONS);
            if extensions.is_null()
                || !CStr::from_ptr(extensions.cast())
                    .to_bytes()
                    .split(|&c| c == b' ')
                    .any(|e| e == b"GL_EXT_disjoint_timer_query")
                || !gl.GenQueriesEXT.is_loaded()
                || !gl.DeleteQueriesEXT.is_loaded()
                || !gl.QueryCounterEXT.is_loaded()
                || !gl.GetQueryivEXT.is_loaded()
                || !gl.GetQueryObjectuivEXT.is_loaded()
                || !gl.GetQueryObjectui64vEXT.is_loaded()
            {
                return None;
            }
            let mut bits = 0;
            gl.GetQueryivEXT(ffi::TIMESTAMP_EXT, ffi::QUERY_COUNTER_BITS_EXT, &mut bits);
            (bits > 0).then(|| gl.clone())
        });
        let gl = match gl {
            Ok(gl) => gl,
            Err(error) => {
                writeln!(file, ",unavailable,,,")?;
                return Err(io::Error::other(error));
            }
        };
        let Some(gl) = gl else {
            writeln!(file, ",unsupported,,,")?;
            return Ok(None);
        };
        let mut slots: [Slot; 8] = Default::default();
        for slot in &mut slots {
            unsafe { gl.GenQueriesEXT(4, slot.queries.as_mut_ptr()) };
        }
        if slots.iter().any(|s| s.queries.contains(&0)) {
            for slot in &slots {
                unsafe { gl.DeleteQueriesEXT(4, slot.queries.as_ptr()) };
            }
            writeln!(file, ",unavailable,,,")?;
            return Err(io::Error::other(
                "driver did not allocate the timer query pool",
            ));
        }
        Ok(Some(Self {
            file: Some(file),
            gl,
            slots,
            active: None,
            context_unavailable: false,
        }))
    }

    fn row(&mut self, id: u64, status: &str, times: Option<[u64; 3]>) {
        let Some(file) = &mut self.file else { return };
        let write = match times {
            Some([a, b, c]) => writeln!(file, "{id},{status},{a},{b},{c}"),
            None => writeln!(file, "{id},{status},,,"),
        };
        if let Err(error) = write {
            eprintln!("GPU timer recording stopped: {error}");
            self.file = None;
        }
    }

    fn collect(&mut self) {
        // Check whether the last timestamp has completed before reading results.
        // Earlier TIMESTAMP queries from this slot precede it on the same context.
        let ready: [bool; 8] = std::array::from_fn(|i| {
            let slot = &self.slots[i];
            let mut available = 0;
            if slot.pending.is_some() {
                unsafe {
                    self.gl.GetQueryObjectuivEXT(
                        slot.queries[3],
                        ffi::QUERY_RESULT_AVAILABLE,
                        &mut available,
                    )
                };
            }
            available != 0
        });
        let mut disjoint = 0;
        unsafe { self.gl.GetIntegerv(ffi::GPU_DISJOINT_EXT, &mut disjoint) };
        for (i, available) in ready.into_iter().enumerate() {
            if !available && disjoint == 0 {
                continue;
            }
            let slot = &mut self.slots[i];
            let Some(id) = slot.pending.take() else {
                continue;
            };
            if disjoint != 0 {
                self.row(id, "disjoint", None);
                continue;
            }
            let stamps = slot.queries.map(|query| {
                let mut timestamp = 0;
                unsafe {
                    self.gl
                        .GetQueryObjectui64vEXT(query, ffi::QUERY_RESULT, &mut timestamp)
                };
                timestamp
            });
            let times = intervals(stamps);
            self.row(id, if times.is_some() { "ok" } else { "invalid" }, times);
        }
    }

    pub fn begin(&mut self, renderer: &mut GlesRenderer) {
        self.active = None;
        if self.file.is_none() {
            return;
        }
        // Only the initial marker may bind the context. Later markers must preserve
        // the EGL draw surface selected by Smithay, particularly before swap.
        self.context_unavailable = renderer.with_context(|_| ()).is_err();
        if self.context_unavailable {
            return;
        }
        self.collect();
        self.active = self.slots.iter().position(|slot| slot.pending.is_none());
        self.mark(renderer, 0);
    }

    pub fn mark(&mut self, renderer: &GlesRenderer, index: usize) {
        if self.active.is_some() {
            self.context_unavailable |= !renderer.egl_context().is_current();
            self.mark_bound(&self.gl, index);
        }
    }

    /// Use the GL table provided by the active frame without rebinding its draw surface.
    pub fn mark_bound(&self, gl: &ffi::Gles2, index: usize) {
        if let Some(i) = self.active
            && !self.context_unavailable
        {
            unsafe { gl.QueryCounterEXT(self.slots[i].queries[index], ffi::TIMESTAMP_EXT) };
        }
    }

    pub fn submitted(&mut self, id: u64) {
        let slot = self.active.take();
        if self.context_unavailable {
            self.row(id, "context", None);
        } else if let Some(i) = slot {
            self.slots[i].pending = Some(id);
        } else {
            self.row(id, "busy", None);
        }
    }

    pub fn close(&mut self, renderer: &mut GlesRenderer) {
        let result = renderer.with_context(|gl| {
            if self.slots.iter().any(|slot| slot.pending.is_some()) {
                unsafe { gl.Flush() };
                // The last submission may be followed by a long idle period.
                // Give its queries a brief opportunity to complete only during trace shutdown.
                let deadline = Instant::now() + Duration::from_millis(25);
                loop {
                    self.collect();
                    if self.slots.iter().all(|slot| slot.pending.is_none()) || Instant::now() >= deadline {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            for slot in &self.slots {
                unsafe { gl.DeleteQueriesEXT(4, slot.queries.as_ptr()) };
            }
        });
        let status = if result.is_ok() { "pending_at_shutdown" } else { "context" };
        for i in 0..self.slots.len() {
            if let Some(id) = self.slots[i].pending.take() {
                self.row(id, status, None);
            }
        }
    }
}

fn intervals([start, scene, composed, end]: [u64; 4]) -> Option<[u64; 3]> {
    Some([
        scene.checked_sub(start)?,
        composed.checked_sub(scene)?,
        end.checked_sub(composed)?,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_full_pool_skips_samples_and_disjoint_discards_pending_results() {
        use std::cell::Cell;
        thread_local! { static DISJOINT: Cell<i32> = const { Cell::new(0) }; }
        extern "system" fn unavailable(_id: u32, _parameter: u32, result: *mut u32) {
            unsafe {
                *result = 0;
            }
        }
        extern "system" fn clock_status(_parameter: u32, result: *mut i32) {
            unsafe {
                *result = DISJOINT.get();
            }
        }
        // A premature timestamp read calls an unloaded entry point and fails the test.
        let gl = ffi::Gles2::load_with(|name| match name {
            "glGetQueryObjectuivEXT" => unavailable as *const _,
            "glGetIntegerv" => clock_status as *const _,
            _ => std::ptr::null(),
        });
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut trace = GpuTrace {
            file: Some(file.reopen().unwrap()),
            gl,
            slots: std::array::from_fn(|i| Slot {
                queries: [1; 4],
                pending: Some(i as u64 + 1),
            }),
            active: None,
            context_unavailable: false,
        };
        trace.collect();
        assert!(trace.slots.iter().all(|s| s.pending.is_some()));
        trace.submitted(9);
        DISJOINT.set(1);
        trace.collect();
        assert!(trace.slots.iter().all(|s| s.pending.is_none()));
        let rows = std::fs::read_to_string(file.path()).unwrap();
        assert!(rows.starts_with("9,busy,,,\n"));
        for i in 1..=8 {
            assert!(rows.contains(&format!("{i},disjoint,,,\n")));
        }
    }

    #[test]
    fn rejects_discontinuous_timestamps_and_preserves_zero_length_stages() {
        assert_eq!(intervals([2, 8, 8, 28]), Some([6, 0, 20]));
        assert_eq!(intervals([3, 2, 8, 9]), None);
        assert_eq!(intervals([0, u64::MAX, 0, 1]), None);
        assert_eq!(intervals([0, 3, 6, 4]), None);
    }
}
