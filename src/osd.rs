//! Transient on-screen feedback for confirmed media-key changes.
use crate::{output_scale::Raster, shell::Shell};
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub enum Control {
    Speakers,
    Microphone,
    Brightness,
}

impl Control {
    pub fn icon(self, value: u8) -> &'static str {
        match self {
            Control::Speakers => match value {
                0 => "audio-volume-muted-symbolic",
                1..=33 => "audio-volume-low-symbolic",
                34..=66 => "audio-volume-medium-symbolic",
                67..=100 => "audio-volume-high-symbolic",
                _ => "audio-volume-overamplified-symbolic",
            },
            Control::Microphone => match value {
                0 => "microphone-sensitivity-muted-symbolic",
                1..=33 => "microphone-sensitivity-low-symbolic",
                34..=66 => "microphone-sensitivity-medium-symbolic",
                _ => "microphone-sensitivity-high-symbolic",
            },
            Control::Brightness => "display-brightness-symbolic",
        }
    }
}

#[derive(Clone, Copy)]
pub struct Level {
    pub control: Control,
    pub percent: u8,
    pub muted: bool,
}

#[derive(Clone)]
pub struct Display {
    pub buffer: MemoryRenderBuffer,
    pub started: Instant,
    pub width: i32,
    pub continuing: bool,
}
pub const HEIGHT: i32 = 56;
const HOLD: Duration = Duration::from_millis(1500);
const FADE: Duration = Duration::from_millis(100);

impl Display {
    pub fn new(shell: &Shell, level: Level, width: i32, scale: f64) -> Self {
        let width = (width - 16).clamp(1, 242);
        let size = (width, HEIGHT);
        let mut raster = Raster::new(size, scale);
        let theme = crate::theme::Theme::new(false, shell.config.accent)
            .contrast(shell.config.high_contrast, false);
        theme.draw_popover(&mut raster, size, (0, 0, width, HEIGHT), 18., false);
        let value = if level.muted { 0 } else { level.percent };
        let icon = level.control.icon(value);
        shell.icon(&mut raster, size, (16, 12), icon, 32, theme.foreground);
        let track = width - 80;
        if track > 0 {
            let maximum = if matches!(level.control, Control::Brightness) {
                100
            } else {
                shell.audio_limit
            };
            theme.level_bar(
                &mut raster,
                size,
                (62, 25, track, 6),
                value,
                maximum,
                theme.foreground,
            );
        }
        Self {
            buffer: raster.into_buffer(),
            started: Instant::now(),
            width,
            continuing: shell
                .osd
                .as_ref()
                .is_some_and(|old| old.started.elapsed() < HOLD),
        }
    }
    pub fn hold_until(&self) -> Instant {
        self.started + HOLD
    }

    pub fn alpha(&self, now: Instant, animations: bool) -> Option<u8> {
        let age = now.saturating_duration_since(self.started);
        if self.continuing && age < FADE {
            Some(255)
        } else {
            opacity(age, animations)
        }
    }

    pub fn bounds(&self, size: smithay::utils::Size<i32, smithay::utils::Physical>, scale: f64)
        -> crate::output_damage::Region {
        let w = crate::output_scale::px(self.width, scale).min(size.w);
        let h = crate::output_scale::px(HEIGHT, scale);
        let x = (size.w - w) / 2;
        let y = (size.h - h - crate::output_scale::px(56, scale)).max(0);
        crate::output_damage::Region::new((x, y).into(), (w, h).into())
    }

    pub fn draw(
        &self,
        gpu: &mut smithay::backend::renderer::gles::GlesRenderer,
        target: &mut smithay::backend::renderer::gles::GlesTarget<'_>,
        size: smithay::utils::Size<i32, smithay::utils::Physical>,
        scale: f64,
        alpha: u8,
    ) -> Result<(), smithay::backend::renderer::gles::GlesError> {
        use smithay::backend::renderer::{
            Frame, Renderer,
            element::{Element, Kind, RenderElement, memory::MemoryRenderBufferRenderElement},
        };
        use smithay::utils::{Rectangle, Transform};
        let bounds = self.bounds(size, scale);
        let (x, y) = (bounds.loc.x, bounds.loc.y);
        let (w, h) = (bounds.size.w, bounds.size.h);
        let layer = MemoryRenderBufferRenderElement::from_buffer(
            gpu,
            (x as f64, y as f64),
            &self.buffer,
            Some(f32::from(alpha) / 255.),
            None,
            Some((w, h).into()),
            Kind::Unspecified,
        )?;
        let dest = layer.geometry(1.0.into());
        let mut frame = gpu.render(target, size, Transform::Flipped180)?;
        layer.draw(
            &mut frame,
            layer.src(),
            dest,
            &[Rectangle::from_size(dest.size)],
            &[],
            None,
        )?;
        drop(frame.finish()?);
        Ok(())
    }
}
pub fn opacity(age: Duration, animate: bool) -> Option<u8> {
    if age >= HOLD + if animate { FADE } else { Duration::ZERO } {
        return None;
    }
    if !animate {
        return Some(255);
    }
    let visible = age.min(FADE).min((HOLD + FADE).saturating_sub(age));
    Some((visible.as_millis() * 255 / FADE.as_millis()) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fades_hold_then_expire_with_reduced_motion_support() {
        assert_eq!(opacity(FADE / 2, true), Some(127));
        assert_eq!(opacity(HOLD, true), Some(255));
        assert_eq!(opacity(HOLD + FADE / 2, true), Some(127));
        assert_eq!(opacity(HOLD + FADE, true), None);
        assert_eq!(opacity(Duration::ZERO, false), Some(255));
        assert_eq!(opacity(HOLD, false), None);
    }
}
