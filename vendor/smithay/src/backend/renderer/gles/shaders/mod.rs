mod binary;
pub use binary::GlesProgramBinaryCache;
pub(super) use binary::{ProgramBinaries, link_custom};
mod implicit;

use std::fmt::Write;

pub use implicit::*;

// define constants
/// No alpha shader define
pub const NO_ALPHA: &str = "NO_ALPHA";
/// External texture shader define
pub const EXTERNAL: &str = "EXTERNAL";
/// Debug flags shader define
pub const DEBUG_FLAGS: &str = "DEBUG_FLAGS";

use super::*;

/// Compiles a shader variant.
///
/// # Safety
///
/// You must call this only when it is safe to compile shaders with GL.
pub unsafe fn compile_shader(
    gl: &ffi::Gles2,
    variant: ffi::types::GLuint,
    src: &str,
) -> Result<ffi::types::GLuint, GlesError> {
    let shader = gl.CreateShader(variant);
    if shader == 0 {
        return Err(GlesError::CreateShaderObject);
    }

    gl.ShaderSource(
        shader,
        1,
        &src.as_ptr() as *const *const u8 as *const *const ffi::types::GLchar,
        &(src.len() as i32) as *const _,
    );
    gl.CompileShader(shader);

    let mut status = ffi::FALSE as i32;
    gl.GetShaderiv(shader, ffi::COMPILE_STATUS, &mut status as *mut _);
    if status == ffi::FALSE as i32 {
        let mut max_len = 0;
        gl.GetShaderiv(shader, ffi::INFO_LOG_LENGTH, &mut max_len as *mut _);

        let mut error = Vec::with_capacity(max_len as usize);
        let mut len = 0;
        gl.GetShaderInfoLog(
            shader,
            max_len as _,
            &mut len as *mut _,
            error.as_mut_ptr() as *mut _,
        );
        error.set_len(len as usize);

        error!(
            "[GL] {}",
            std::str::from_utf8(&error).unwrap_or("<Error Message no utf8>")
        );

        gl.DeleteShader(shader);
        return Err(GlesError::ShaderCompileError);
    }

    Ok(shader)
}

/// Compiles and links a shader program.
///
/// # Safety
///
/// You must call this only when it is safe to compile and link shaders with GL.
pub unsafe fn link_program(
    gl: &ffi::Gles2,
    vert_src: &str,
    frag_src: &str,
) -> Result<ffi::types::GLuint, GlesError> {
    link_source(gl, vert_src, frag_src, false)
}

unsafe fn link_source(
    gl: &ffi::Gles2,
    vert_src: &str,
    frag_src: &str,
    retrievable: bool,
) -> Result<ffi::types::GLuint, GlesError> {
    let vert = compile_shader(gl, ffi::VERTEX_SHADER, vert_src)?;
    let frag = compile_shader(gl, ffi::FRAGMENT_SHADER, frag_src).inspect_err(|_| {
        gl.DeleteShader(vert);
    })?;
    let program = gl.CreateProgram();
    if retrievable {
        gl.ProgramParameteri(program, ffi::PROGRAM_BINARY_RETRIEVABLE_HINT, ffi::TRUE.into());
    }
    gl.AttachShader(program, vert);
    gl.AttachShader(program, frag);
    gl.LinkProgram(program);
    gl.DetachShader(program, vert);
    gl.DetachShader(program, frag);
    gl.DeleteShader(vert);
    gl.DeleteShader(frag);

    let mut status = ffi::FALSE as i32;
    gl.GetProgramiv(program, ffi::LINK_STATUS, &mut status as *mut _);
    if status == ffi::FALSE as i32 {
        let mut max_len = 0;
        gl.GetProgramiv(program, ffi::INFO_LOG_LENGTH, &mut max_len as *mut _);

        let mut error = Vec::with_capacity(max_len as usize);
        let mut len = 0;
        gl.GetProgramInfoLog(
            program,
            max_len as _,
            &mut len as *mut _,
            error.as_mut_ptr() as *mut _,
        );
        error.set_len(len as usize);

        error!(
            "[GL] {}",
            std::str::from_utf8(&error).unwrap_or("<Error Message no utf8>")
        );

        gl.DeleteProgram(program);
        return Err(GlesError::ProgramLinkError);
    }

    Ok(program)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TextureProgramKind {
    Builtin,
    BuiltinDebug,
    Custom,
    Offscreen,
}

pub(super) unsafe fn texture_program(
    gl: &ffi::Gles2,
    src: &str,
    kind: TextureProgramKind,
    additional_uniforms: &[UniformName<'_>],
    destruction_callback_sender: Sender<CleanupResource>,
    cache: Option<&ProgramBinaries>,
) -> Result<GlesTexProgram, GlesError> {
    let names: Vec<_> = additional_uniforms.iter().map(|uniform| {
        CString::new(uniform.name.as_bytes()).expect("Interior null in name")
    }).collect();
    let create_variant = |defines: &[&str], atlas: bool| -> Result<GlesTexProgramVariant, GlesError> {
        let vertex = if atlas { include_str!("implicit/atlas.vert") } else { shaders::VERTEX_SHADER };
        let mut directives = String::new();
        for define in defines {
            let _ = writeln!(directives, "#define {define}");
        }
        let link = |directives: &str| -> Result<GlesTexProgramInternal, GlesError> {
            let shader = src.replace("//_DEFINES_", directives);
            let program = link_custom(gl, vertex, &shader, cache)?;
            Ok(GlesTexProgramInternal {
                program,
                uniform_tex: gl.GetUniformLocation(program, c"tex".as_ptr()),
                uniform_matrix: gl.GetUniformLocation(program, c"matrix".as_ptr()),
                uniform_tex_matrix: gl.GetUniformLocation(program, c"tex_matrix".as_ptr()),
                uniform_alpha: gl.GetUniformLocation(program, c"alpha".as_ptr()),
                attrib_atlas_offset: if atlas { gl.GetAttribLocation(program, c"atlas_offset".as_ptr()) } else { -1 },
                attrib_vert: gl.GetAttribLocation(program, c"vert".as_ptr()),
                attrib_vert_position: gl.GetAttribLocation(program, c"vert_position".as_ptr()),
                additional_uniforms: additional_uniforms.iter().zip(&names).map(|(uniform, name)| {
                    (uniform.name.clone().into_owned(), UniformDesc {
                        location: gl.GetUniformLocation(program, name.as_ptr()),
                        type_: uniform.type_,
                    })
                }).collect(),
            })
        };

        if kind == TextureProgramKind::BuiltinDebug {
            let _ = writeln!(directives, "#define {DEBUG_FLAGS}");
        }
        let normal = link(&directives)?;
        let (debug, uniform_tint) = if kind == TextureProgramKind::Custom {
            let _ = writeln!(directives, "#define {DEBUG_FLAGS}");
            let debug = link(&directives).inspect_err(|_| gl.DeleteProgram(normal.program))?;
            let tint = gl.GetUniformLocation(debug.program, c"tint".as_ptr());
            (Some(debug), tint)
        } else if kind == TextureProgramKind::BuiltinDebug {
            (None, gl.GetUniformLocation(normal.program, c"tint".as_ptr()))
        } else {
            (None, -1)
        };
        Ok(GlesTexProgramVariant { normal, debug, uniform_tint })
    };

    // Own each completed variant before linking the next one. A later failure
    // queues previously linked programs for cleanup on the owning context.
    let mut inner = GlesTexProgramInner { variants: Vec::with_capacity(3), destruction_callback_sender };
    let rgba = if matches!(kind, TextureProgramKind::Builtin | TextureProgramKind::BuiltinDebug) {
        create_variant(&[], true).or_else(|error| {
            tracing::warn!(?error, "Drawing atlas regions individually");
            create_variant(&[], false)
        })?
    } else {
        create_variant(&[], false)?
    };
    inner.variants.push(rgba);
    inner.variants.push(create_variant(&[NO_ALPHA], false)?);
    if kind != TextureProgramKind::Offscreen {
        inner.variants.push(create_variant(&[EXTERNAL], false)?);
    }
    Ok(GlesTexProgram(Arc::new(inner)))
}

pub(super) unsafe fn solid_program(gl: &ffi::Gles2, cache: Option<&ProgramBinaries>) -> Result<GlesSolidProgram, GlesError> {
    let program = link_custom(gl, shaders::VERTEX_SHADER_SOLID, shaders::FRAGMENT_SHADER_SOLID, cache)?;

    let matrix = c"matrix";
    let color = c"color";
    let vert = c"vert";
    let position = c"position";

    Ok(GlesSolidProgram {
        program,
        uniform_matrix: gl.GetUniformLocation(program, matrix.as_ptr() as *const ffi::types::GLchar),
        uniform_color: gl.GetUniformLocation(program, color.as_ptr() as *const ffi::types::GLchar),
        attrib_vert: gl.GetAttribLocation(program, vert.as_ptr() as *const ffi::types::GLchar),
        attrib_position: gl.GetAttribLocation(program, position.as_ptr() as *const ffi::types::GLchar),
    })
}
