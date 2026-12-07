//! Optional program binary storage for custom GLES shaders.
use super::{ffi, link_source, GlesError};
use std::time::Instant;

/// Persistent storage for fully expanded shader variants. Implementations must
/// scope entries to the driver and validate the identity and integrity of reads.
pub trait GlesProgramBinaryCache {
    /// Largest binary the store accepts, in bytes.
    fn max_bytes(&self) -> usize;
    /// Look up a vertex/fragment source pair in the current driver namespace.
    fn load(&self, vertex: &str, fragment: &str) -> Option<(u32, Vec<u8>)>;
    /// Save a successfully linked source program, including its driver format.
    fn store(&self, vertex: &str, fragment: &str, format: u32, bytes: Vec<u8>);
}

pub(in super::super) struct ProgramBinaries {
    formats: Vec<u32>,
    store: Box<dyn GlesProgramBinaryCache>,
}

impl ProgramBinaries {
    pub(in super::super) unsafe fn new(
        gl: &ffi::Gles2,
        store: Box<dyn GlesProgramBinaryCache>,
    ) -> Option<Self> {
        if !gl.ProgramBinary.is_loaded()
            || !gl.GetProgramBinary.is_loaded()
            || !gl.ProgramParameteri.is_loaded()
        {
            return None;
        }
        let mut count = 0;
        gl.GetIntegerv(ffi::NUM_PROGRAM_BINARY_FORMATS, &mut count);
        if !(1..=256).contains(&count) {
            return None;
        }
        let mut formats = vec![0; count as usize];
        gl.GetIntegerv(ffi::PROGRAM_BINARY_FORMATS, formats.as_mut_ptr());
        Some(Self {
            formats: formats.into_iter().map(|v| v as u32).collect(),
            store,
        })
    }

    unsafe fn restore(&self, gl: &ffi::Gles2, vertex: &str, fragment: &str) -> Option<u32> {
        let (format, bytes) = self.store.load(vertex, fragment)?;
        if !self.formats.contains(&format) || bytes.is_empty() || bytes.len() > self.store.max_bytes() {
            return None;
        }
        let length = i32::try_from(bytes.len()).ok()?;
        let program = gl.CreateProgram();
        if program == 0 {
            return None;
        }
        gl.ProgramBinary(program, format, bytes.as_ptr().cast(), length);
        let mut linked = 0;
        gl.GetProgramiv(program, ffi::LINK_STATUS, &mut linked);
        if linked != 0 {
            return Some(program);
        }
        gl.DeleteProgram(program);
        tracing::debug!(target: "gles_programs", "driver rejected program binary");
        None
    }

    unsafe fn save(&self, gl: &ffi::Gles2, program: u32, vertex: &str, fragment: &str) {
        let mut size = 0;
        gl.GetProgramiv(program, ffi::PROGRAM_BINARY_LENGTH, &mut size);
        if size <= 0 || size as usize > self.store.max_bytes() {
            return;
        }
        let mut bytes = vec![0; size as usize];
        let mut written = 0;
        let mut format = 0;
        gl.GetProgramBinary(
            program,
            size,
            &mut written,
            &mut format,
            bytes.as_mut_ptr().cast(),
        );
        if (1..=size).contains(&written) && self.formats.contains(&format) {
            bytes.truncate(written as usize);
            self.store.store(vertex, fragment, format, bytes);
        }
    }
}

pub(in super::super) unsafe fn link_custom(
    gl: &ffi::Gles2,
    vertex: &str,
    fragment: &str,
    cache: Option<&ProgramBinaries>,
) -> Result<u32, GlesError> {
    let start = tracing::enabled!(target: "gles_programs", tracing::Level::DEBUG).then(Instant::now);
    if let Some(program) = cache.and_then(|c| c.restore(gl, vertex, fragment)) {
        if let Some(start) = start {
            tracing::debug!(target: "gles_programs", route="binary", link_us=start.elapsed().as_micros() as u64);
        }
        return Ok(program);
    }
    let program = link_source(gl, vertex, fragment, cache.is_some())?;
    if let Some(cache) = cache {
        cache.save(gl, program, vertex, fragment);
    }
    if let Some(start) = start {
        tracing::debug!(target: "gles_programs", route="source", link_us=start.elapsed().as_micros() as u64);
    }
    Ok(program)
}
