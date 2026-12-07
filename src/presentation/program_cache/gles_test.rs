use super::GlesProgramBinaryCache;
use smithay::backend::{
    egl::{EGLContext, EGLDevice, EGLDisplay},
    renderer::gles::GlesRenderer,
};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Bind, ExportMem, Frame, Offscreen, Renderer,
            gles::{GlesTexture, Uniform, UniformName, UniformType},
        },
    },
    utils::{Rectangle, Transform},
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

#[derive(Default, Clone)]
struct Memory {
    entries: Rc<RefCell<HashMap<String, (u32, Vec<u8>)>>>,
    saves: Rc<Cell<usize>>,
}
impl GlesProgramBinaryCache for Memory {
    fn max_bytes(&self) -> usize {
        128 * 1024
    }
    fn load(&self, _: &str, fragment: &str) -> Option<(u32, Vec<u8>)> {
        self.entries.borrow().get(fragment).cloned()
    }
    fn store(&self, _: &str, fragment: &str, format: u32, bytes: Vec<u8>) {
        self.entries
            .borrow_mut()
            .insert(fragment.into(), (format, bytes));
        self.saves.set(self.saves.get() + 1);
    }
}

fn renderer(store: &Memory) -> GlesRenderer {
    EGLDevice::enumerate()
        .unwrap()
        .find_map(|device| {
            let display = unsafe { EGLDisplay::new(device) }.ok()?;
            let context = EGLContext::new(&display).ok()?;
            unsafe {
                GlesRenderer::with_program_binary_cache(context, |_| Some(Box::new(store.clone())))
            }
            .ok()
        })
        .expect("GLES device")
}

fn draw(store: &Memory, red: f32, expected: u8) {
    let mut gpu = renderer(&store);
    let program = gpu.compile_custom_pixel_shader(
        "precision highp float; uniform float red; void main(){gl_FragColor=vec4(red,0.,1.,1.);}",
        &[UniformName::new("red", UniformType::_1f)],
    ).unwrap();
    let mut output: GlesTexture = gpu.create_buffer(Fourcc::Abgr8888, (13, 9).into()).unwrap();
    {
        let mut target = gpu.bind(&mut output).unwrap();
        let mut frame = gpu
            .render(&mut target, (13, 9).into(), Transform::Normal)
            .unwrap();
        frame
            .render_pixel_shader_to(
                &program,
                Rectangle::from_size((13., 9.).into()),
                Rectangle::from_size((13, 9).into()),
                (13, 9).into(),
                None,
                1.,
                &[Uniform::new("red", red)],
            )
            .unwrap();
        drop(frame.finish().unwrap());
    }
    let mapping = gpu
        .copy_texture(
            &output,
            Rectangle::from_size((13, 9).into()),
            Fourcc::Abgr8888,
        )
        .unwrap();
    assert!(
        gpu.map_texture(&mapping)
            .unwrap()
            .chunks_exact(4)
            .all(|p| p == [expected, 0, 255, 255])
    );
}

#[test]
#[ignore = "requires an EGL GLES 3 device supporting program binaries"]
fn reloaded_programs_draw_uniforms_and_repair_incompatible_binaries() {
    let store = Memory::default();
    draw(&store, 0.25, 64);
    assert_eq!(store.saves.get(), 6);
    draw(&store, 0.75, 191);
    assert_eq!(store.saves.get(), 6);
    // One unsupported format and one driver-rejected image in a supported format.
    for (i, (format, bytes)) in store.entries.borrow_mut().values_mut().enumerate() {
        if i == 0 {
            *format = u32::MAX;
        } else {
            bytes.fill(0);
        }
    }
    draw(&store, 1., 255);
    assert_eq!(store.saves.get(), 12);
    draw(&store, 0., 0);
    assert_eq!(store.saves.get(), 12);

    let mut gpu = renderer(&store);
    gpu.compile_custom_texture_shader(include_str!("../../../assets/shaders/blur.frag"), &[])
        .unwrap();
    let entries = store.entries.borrow();
    for defines in ["", "#define NO_ALPHA\n", "#define EXTERNAL\n"] {
        for debug in ["", "#define DEBUG_FLAGS\n"] {
            assert!(entries.keys().any(|source| source.starts_with(&format!("{defines}{debug}\n#ifdef EXTERNAL"))));
        }
    }
}

#[test]
#[ignore = "requires EGL/GLES with RGBA readback"]
fn builtin_tint_toggles_preserve_atlas_and_opaque_pixels() {
    use smithay::backend::renderer::{DebugFlags, ImportMem, gles::AtlasRegion};
    let store = Memory::default();
    for launch in 0..2 {
        let mut gpu = renderer(&store);
        let cached = !store.entries.borrow().is_empty();
        if cached {
            assert_eq!(store.saves.get(), if launch == 0 { 4 } else { 7 });
        }
        let rgba = gpu.import_memory(&[200, 50, 25, 255, 25, 100, 150, 255],
            Fourcc::Abgr8888, (2, 1).into(), false).unwrap();
        let opaque = gpu.import_memory(&[50, 25, 75, 0],
            Fourcc::Xbgr8888, (1, 1).into(), false).unwrap();
        let mut output: GlesTexture = gpu.create_buffer(Fourcc::Abgr8888, (3, 1).into()).unwrap();
        let row = Rectangle::from_size((3, 1).into());
        let cell = |x| Rectangle::new((x, 0).into(), (1, 1).into());
        for (step, tint) in [false, true, false, true].into_iter().enumerate() {
            gpu.set_debug_flags(if tint { DebugFlags::TINT } else { DebugFlags::empty() });
            {
                let mut target = gpu.bind(&mut output).unwrap();
                let mut frame = gpu.render(&mut target, row.size, Transform::Normal).unwrap();
                frame.render_texture_atlas(&rgba, &[
                    AtlasRegion { source: (1, 0).into(), destination: cell(0) },
                    AtlasRegion { source: (0, 0).into(), destination: cell(1) },
                ]).unwrap();
                frame.render_texture_from_to(&opaque, Rectangle::from_size((1., 1.).into()), cell(2),
                    &[cell(0)], &[cell(0)], Transform::Normal, 1., None, &[]).unwrap();
                drop(frame.finish().unwrap());
            }
            let mapping = gpu.copy_texture(&output, Rectangle::from_size((3, 1).into()), Fourcc::Abgr8888).unwrap();
            let expected = if tint {
                [20, 131, 120, 255, 160, 91, 20, 255, 40, 71, 60, 255]
            } else {
                [25, 100, 150, 255, 200, 50, 25, 255, 50, 25, 75, 255]
            };
            assert_eq!(gpu.map_texture(&mapping).unwrap(), expected);
            if cached {
                assert_eq!(store.saves.get(), if launch == 0 && step == 0 { 4 } else { 7 });
            }
        }
    }
}
