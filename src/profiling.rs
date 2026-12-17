//! Opt-in gperftools control for tools/profile-shell.py. Normal runs load no profiler.
use libloading::os::unix::Library;
use std::{
    ffi::{CStr, CString, c_char, c_int},
    io::{self, BufRead, BufReader, BufWriter, Write},
    os::unix::{ffi::OsStrExt, net::UnixStream},
    path::Path,
};

pub fn start(shutdown: smithay::reexports::calloop::LoopSignal) -> io::Result<()> {
    let Some(dir) = std::env::args_os()
        .skip_while(|arg| arg != "--profile-directory")
        .nth(1)
    else {
        return Ok(());
    };
    let dir = Path::new(&dir);
    let mut socket = UnixStream::connect(dir.join("control.sock"))?;
    let mode = std::env::args_os()
        .skip_while(|arg| arg != "--profile-mode")
        .nth(1)
        .ok_or_else(|| io::Error::other("missing profile mode"))?;
    let recording = match mode.to_str() {
        Some("native") => None,
        Some("cpu") => Some(Recording::start(dir, true)?),
        Some("heap") => Some(Recording::start(dir, false)?),
        _ => return Err(io::Error::other("unknown profile mode")),
    };
    let reader = BufReader::new(socket.try_clone()?);
    std::thread::Builder::new()
        .name("strata-profiler".into())
        .spawn(move || {
            if writeln!(socket, "ready").is_ok() {
                for line in reader.lines().map_while(Result::ok) {
                    if line == "stop" {
                        break;
                    }
                    if let Some(dump) = recording.as_ref().and_then(|r| r.heap_dump) {
                        let Ok(label) = CString::new(line) else { break };
                        unsafe {
                            dump(label.as_ptr());
                        }
                    }
                    if writeln!(socket, "ok").is_err() {
                        break;
                    }
                }
            }
            drop(recording);
            let _ = writeln!(socket, "stopped");
            shutdown.stop();
            shutdown.wakeup();
        })?;
    Ok(())
}

struct Recording {
    stop: unsafe extern "C" fn(),
    heap_dump: Option<unsafe extern "C" fn(*const c_char)>,
}

impl Recording {
    fn start(dir: &Path, cpu: bool) -> io::Result<Self> {
        let output = CString::new(
            dir.join(if cpu { "cpu.prof" } else { "heap" })
                .as_os_str()
                .as_bytes(),
        )?;
        // The launcher preloads gperftools before libc allocation begins. Resolve its
        // public C ABI in this process only. Helper/portal modes bypass this entry.
        let library = Library::this();
        let begin = if cpu {
            c"ProfilerStart"
        } else {
            c"HeapProfilerStart"
        };
        let symbol = |name: &CStr| -> io::Result<*mut std::ffi::c_void> {
            unsafe { library.get::<*mut std::ffi::c_void>(name.to_bytes_with_nul()) }
                .map(|s| *s)
                .map_err(io::Error::other)
        };
        let start = symbol(begin)?;
        let stop: unsafe extern "C" fn() = unsafe {
            std::mem::transmute(symbol(if cpu {
                c"ProfilerStop"
            } else {
                c"HeapProfilerStop"
            })?)
        };
        let heap_dump = if cpu {
            None
        } else {
            Some(unsafe {
                std::mem::transmute::<*mut std::ffi::c_void, unsafe extern "C" fn(*const c_char)>(
                    symbol(c"HeapProfilerDump")?,
                )
            })
        };
        if cpu {
            let start: unsafe extern "C" fn(*const c_char) -> c_int =
                unsafe { std::mem::transmute(start) };
            if unsafe { start(output.as_ptr()) } == 0 {
                return Err(io::Error::other("could not start CPU recording"));
            }
        } else {
            let start: unsafe extern "C" fn(*const c_char) = unsafe { std::mem::transmute(start) };
            unsafe {
                start(output.as_ptr());
            }
        }
        Ok(Self { stop, heap_dump })
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        unsafe { (self.stop)() }
    }
}

#[derive(Clone, Copy)]
pub enum FrameOrigin {
    Dispatch { queued_at: Option<std::time::Instant>, started: std::time::Instant },
    Animation,
    Asset,
}

impl FrameOrigin {
    fn fields(self) -> (&'static str, Option<u128>) {
        match self {
            Self::Dispatch { queued_at, started } =>
                ("dispatch", queued_at.map(|queued| (started - queued).as_micros())),
            Self::Animation => ("animation", None),
            Self::Asset => ("asset", None),
        }
    }
}

/// Give each worker exclusive ownership of its trace, retaining the single-output filenames.
pub(crate) fn output_path(variable: &str, index: usize) -> Option<std::path::PathBuf> {
    let mut path = std::env::var_os(variable)?;
    if index > 0 { path.push(format!(".{index}")); }
    Some(path.into())
}

/// Transfers issued for distinct layer kinds during one evaluation.
#[derive(Clone, Copy, Default)]
pub struct FrameUploads {
    pub overlay: crate::shell_ui::raster_texture::Upload,
    pub banner_underlay: crate::shell_ui::raster_texture::Upload,
    pub client_shm: crate::shell_ui::raster_texture::Upload,
}

/// Render-thread wall time for desktop frames, including host submission.
pub struct FrameTrace {
    file: BufWriter<std::fs::File>,
    origin: std::time::Instant,
    next_id: u64,
    worker_tid: libc::pid_t,
}
impl FrameTrace {
    pub fn open(index: usize) -> Option<Self> {
        let path = output_path("STRATA_PROFILE_FRAMES", index)?;
        let open = || -> io::Result<Self> {
            let mut file = BufWriter::new(std::fs::File::create_new(path)?);
            writeln!(file, "submitted_us,render_us,refresh_mhz,origin,view,submitted,scene_us,compose_us,output_us,submit_us,damage_pixels,repair_pixels,frame_id,transition_draws,transition_regions,transition_source_preparations,transition_textured_layers,output_scale,overlay_uploads,overlay_upload_bytes,render_queue_us,stage_clips,stage_pixels,worker_tid,banner_underlay_uploads,banner_underlay_upload_bytes,client_shm_uploads,client_shm_upload_bytes")?;
            file.flush()?;
            // Driver workers can inherit this thread's name. The Linux TID lets a
            // profiler sample the actual output owner through /proc/<pid>/task.
            let worker_tid = unsafe { libc::gettid() };
            Ok(Self { file, origin: std::time::Instant::now(), next_id: 1, worker_tid })
        };
        open().inspect_err(|e| eprintln!("Could not start frame trace: {e}")).ok()
    }

    pub fn next_id(&self) -> u64 { self.next_id }

    pub fn record(&mut self, origin: FrameOrigin, view: &str, refresh: i32, scale: f64, submitted: bool,
        marks: [std::time::Instant; 4], pixels: [i64; 2], stage_clips: &[crate::output_damage::Region], transitions: crate::transitions::DrawCounts, uploads: FrameUploads) -> io::Result<()> {
        let [start, scene, composed, output] = marks;
        let now = std::time::Instant::now();
        let id = self.next_id;
        self.next_id += 1;
        let (label, wait_us) = origin.fields();
        write!(self.file, "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},", (now - self.origin).as_micros(),
            (now - start).as_micros(), refresh, label, view, u8::from(submitted),
            (scene - start).as_micros(), (composed - scene).as_micros(), (output - composed).as_micros(),
            (now - output).as_micros(), pixels[0], pixels[1], id, transitions.calls, transitions.regions, transitions.sources, transitions.textured_layers, scale, uploads.overlay.calls, uploads.overlay.bytes)?;
        if let Some(wait_us) = wait_us {
            write!(self.file, "{wait_us}")?;
        }
        let stage_pixels: i64 = stage_clips.iter()
            .map(|rect| i64::from(rect.size.w) * i64::from(rect.size.h)).sum();
        writeln!(self.file, ",{},{},{},{},{},{},{}", stage_clips.len(), stage_pixels, self.worker_tid,
            uploads.banner_underlay.calls, uploads.banner_underlay.bytes,
            uploads.client_shm.calls, uploads.client_shm.bytes)?;
        // Live readers use a complete line as the measurement barrier.
        self.file.flush()
    }
}
