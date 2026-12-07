//! Wayland fractional scales are expressed in 120ths. A missing monitor override
//! inherits the desktop setting, which can in turn follow the output's density.
pub const UNITS: u32 = 120;
pub const RANGE: std::ops::RangeInclusive<u32> = 60..=480;

pub fn resolve(setting: Option<f64>, automatic: f64) -> u32 {
    let value = setting
        .filter(|n| n.is_finite() && *n > 0.)
        .unwrap_or(automatic);
    if value.is_finite() && value > 0. {
        (value.clamp(0.5, 4.) * f64::from(UNITS)).round() as u32
    } else {
        UNITS
    }
}

pub fn factor(units: u32) -> f64 {
    f64::from(units) / f64::from(UNITS)
}

/// Match Smithay's outward rounding for the desktop space and xdg-output.
pub fn logical_size(pixels: [i32; 2], units: u32) -> [i32; 2] {
    pixels.map(|n| (f64::from(n) / factor(units)).ceil() as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recommendations_and_overrides_share_wayland_units() {
        assert_eq!(resolve(None, 1.25), 150);
        assert_eq!(resolve(Some(4. / 3.), 2.), 160);
        assert_eq!(resolve(Some(f64::NAN), 1.5), 180);
        assert_eq!(resolve(None, f64::INFINITY), 120);
        assert_eq!(logical_size([1024, 768], 180), [683, 512]);
        assert_eq!(logical_size([800, 600], 160), [600, 450]);
    }
}
