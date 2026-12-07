//! Check damaged GLES draws against individually submitted rectangles, or time a steady batch.
use smithay::{
    backend::{
        allocator::Fourcc,
        egl::{EGLContext, EGLDevice, EGLDisplay},
        renderer::{
            Bind, ExportMem, Frame, ImportMem, Offscreen, Renderer,
            gles::{
                AtlasRegion, Capability, GlesError, GlesFrame, GlesPixelProgram, GlesRenderer,
                GlesTexture,
            },
        },
    },
    utils::{Physical, Rectangle, Transform},
};
use std::{error::Error, time::Instant};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
type Rect = Rectangle<i32, Physical>;
const EDGE: i32 = 96;
const COUNTS: [usize; 14] = [0, 1, 9, 10, 11, 31, 32, 33, 63, 64, 65, 128, 129, 257];
const SHADER: &str = "precision highp float;
varying vec2 v_coords;
uniform float alpha;
void main() { gl_FragColor = alpha * vec4(v_coords, 0.7, 1.0); }";

#[derive(Clone, Copy, Debug)]
enum Draw {
    Solid,
    Texture,
    Pixel,
    Atlas,
}
const DRAWS: [Draw; 4] = [Draw::Solid, Draw::Texture, Draw::Pixel, Draw::Atlas];

fn renderer(instanced: bool) -> Result<GlesRenderer> {
    for device in EGLDevice::enumerate()? {
        let Ok(display) = (unsafe { EGLDisplay::new(device) }) else {
            continue;
        };
        let Ok(ctx) = EGLContext::new(&display) else {
            continue;
        };
        let mut caps = unsafe { GlesRenderer::supported_capabilities(&ctx) }?;
        if instanced && !caps.contains(&Capability::Instancing) {
            continue;
        }
        if !instanced {
            caps.retain(|c| *c != Capability::Instancing);
        }
        return Ok(unsafe { GlesRenderer::with_capabilities(ctx, caps) }?);
    }
    Err(format!("no EGL device for instancing={instanced}").into())
}

struct Scene {
    regions: Vec<AtlasRegion>,
    damage: Vec<Rect>,
    texture: GlesTexture,
    shader: GlesPixelProgram,
}

impl Scene {
    fn new(gpu: &mut GlesRenderer) -> Result<Self> {
        let pixels: Vec<_> = (0u8..64)
            .flat_map(|i| [3 * i, 126 - 2 * i, 95, 255])
            .collect();
        let texture = gpu.import_memory(&pixels, Fourcc::Abgr8888, (8, 8).into(), false)?;
        let shader = gpu.compile_custom_pixel_shader(SHADER, &[])?;
        let damage: Vec<_> = (0..257)
            .map(|i| {
                // Permute the grid so stale pointers paint visibly different locations.
                let cell = i * 137 % 576;
                Rect::new((cell % 24 * 4, cell / 24 * 4).into(), (2 + i % 2, 2).into())
            })
            .collect();
        let regions = damage
            .iter()
            .enumerate()
            .map(|(i, r)| AtlasRegion {
                destination: *r,
                source: (i as i32 % 6, i as i32 % 7).into(),
            })
            .collect();
        Ok(Self {
            regions,
            damage,
            texture,
            shader,
        })
    }

    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        kind: Draw,
        start: usize,
        end: usize,
    ) -> std::result::Result<(), GlesError> {
        let dest = Rect::from_size((EDGE, EDGE).into());
        let damage = &self.damage[start..end];
        match kind {
            Draw::Solid => frame.draw_solid(dest, damage, [0.2, 0.5, 0.7, 1.].into()),
            Draw::Texture => frame.render_texture_from_to(
                &self.texture,
                Rectangle::new((0.25, 0.5).into(), (7.5, 7.).into()),
                dest,
                damage,
                &[],
                Transform::Flipped180,
                1.,
                None,
                &[],
            ),
            Draw::Pixel => frame.render_pixel_shader_to(
                &self.shader,
                Rectangle::from_size((EDGE as f64, EDGE as f64).into()),
                dest,
                (EDGE, EDGE).into(),
                Some(damage),
                1.,
                &[],
            ),
            Draw::Atlas => frame.render_texture_atlas(&self.texture, &self.regions[start..end]),
        }
    }
}

fn read(gpu: &mut GlesRenderer, tex: &GlesTexture) -> Result<Vec<u8>> {
    let map = gpu.copy_texture(
        tex,
        Rectangle::from_size((EDGE, EDGE).into()),
        Fourcc::Abgr8888,
    )?;
    Ok(gpu.map_texture(&map)?.to_vec())
}

// Exercise both ExportMem entries with an odd-sized subregion. Keep both
// mappings alive across target destruction, as the screenshot encoder can do.
fn verify_readback(gpu: &mut GlesRenderer, format: Fourcc, pixel: &[u8]) -> Result<()> {
    let mut texture: GlesTexture = gpu.create_buffer(format, (11, 9).into())?;
    let mut fb = gpu.bind(&mut texture)?;
    let bounds = Rect::from_size((11, 9).into());
    let mut frame = gpu.render(&mut fb, bounds.size, Transform::Normal)?;
    frame.clear([1., 0., 0., 1.].into(), &[bounds])?;
    drop(frame.finish()?);
    let region = Rectangle::new((3, 1).into(), (5, 3).into());
    let first = gpu.copy_framebuffer(&fb, region, format)?;
    drop(fb);
    let second = gpu.copy_texture(&texture, region, format)?;
    assert!(gpu.copy_texture(&texture, region, Fourcc::Nv12).is_err());
    drop(texture);
    let expected = pixel.repeat(15);
    for map in [first, second] {
        assert_eq!(gpu.map_texture(&map)?, expected);
        assert_eq!(gpu.map_texture(&map)?, expected);
    }
    Ok(())
}

fn verify(modes: &[bool]) -> Result<()> {
    println!("instanced,transform,draw,rectangles,different_pixels,painted_pixels,expected_pixels");
    let mut failures = 0;
    for &instanced in modes {
        let mut gpu = renderer(instanced)?;
        verify_readback(&mut gpu, Fourcc::Abgr8888, &[255, 0, 0, 255])?;
        let scene = Scene::new(&mut gpu)?;
        let rect = Rect::from_size((EDGE, EDGE).into());
        let mut target: GlesTexture = gpu.create_buffer(Fourcc::Abgr8888, (EDGE, EDGE).into())?;
        for transform in [Transform::Normal, Transform::_90] {
            for kind in DRAWS {
                for n in COUNTS {
                    let mut capture = |separate| -> Result<Vec<u8>> {
                        let mut fb = gpu.bind(&mut target)?;
                        let mut frame = gpu.render(&mut fb, rect.size, transform)?;
                        frame.clear([0., 0., 0., 1.].into(), &[rect])?;
                        if separate {
                            for i in 0..n {
                                scene.draw(&mut frame, kind, i, i + 1)?;
                            }
                        } else {
                            scene.draw(&mut frame, kind, 0, n)?;
                        }
                        drop(frame.finish()?);
                        drop(fb);
                        read(&mut gpu, &target)
                    };
                    let expected = capture(true)?;
                    let actual = capture(false)?;
                    let different = expected
                        .chunks_exact(4)
                        .zip(actual.chunks_exact(4))
                        .filter(|(a, b)| a != b)
                        .count();
                    let painted = actual
                        .chunks_exact(4)
                        .filter(|p| *p != [0, 0, 0, 255])
                        .count();
                    let area: usize = scene.damage[..n]
                        .iter()
                        .map(|r| (r.size.w * r.size.h) as usize)
                        .sum();
                    println!("{instanced},{transform:?},{kind:?},{n},{different},{painted},{area}");
                    failures += usize::from(different != 0 || painted != area);
                }
            }
        }
    }
    if failures != 0 {
        return Err(format!("{failures} pixel comparisons failed").into());
    }
    Ok(())
}

fn bench() -> Result<()> {
    println!("instanced,draw,rectangles,repetitions,elapsed_ns");
    for instanced in [false, true] {
        let mut gpu = renderer(instanced)?;
        let scene = Scene::new(&mut gpu)?;
        let rect = Rect::from_size((EDGE, EDGE).into());
        let mut target: GlesTexture = gpu.create_buffer(Fourcc::Abgr8888, (EDGE, EDGE).into())?;
        let mut fb = gpu.bind(&mut target)?;
        let mut frame = gpu.render(&mut fb, rect.size, Transform::Normal)?;
        for kind in DRAWS {
            for n in [1, 11, 65, 257] {
                for sample in 0..6 {
                    let start = Instant::now();
                    for _ in 0..128 {
                        scene.draw(&mut frame, kind, 0, n)?;
                    }
                    frame.with_context(|gl| unsafe { gl.Finish() })?;
                    if sample != 0 {
                        println!(
                            "{instanced},{kind:?},{n},128,{}",
                            start.elapsed().as_nanos()
                        );
                    }
                }
            }
        }
        drop(frame.finish()?);
    }
    Ok(())
}

fn main() -> Result<()> {
    match std::env::args().nth(1).as_deref() {
        None => verify(&[false, true]),
        Some("--fallback-only") => verify(&[false]),
        Some("--bench") => bench(),
        Some("--readback-fp16") => {
            let pixel: Vec<_> = [0x3c00u16, 0, 0, 0x3c00]
                .into_iter()
                .flat_map(u16::to_ne_bytes)
                .collect();
            verify_readback(&mut renderer(true)?, Fourcc::Abgr16161616f, &pixel)
        }
        _ => {
            Err("usage: profile-gles-batches [--bench | --fallback-only | --readback-fp16]".into())
        }
    }
}

#[test]
#[ignore = "requires EGL/GLES with instancing support"]
fn fragmented_draws_match_single_rectangles() {
    verify(&[false, true]).unwrap();
}
