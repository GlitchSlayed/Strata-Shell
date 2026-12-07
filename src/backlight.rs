//! Screen backlight control shared by the compositor and its preferences application.
use crate::system_command::run;
#[derive(Clone, Copy)]
pub enum Change {
    Percent(u8),
    Step(bool),
}
pub fn read() -> Result<u8, String> {
    let info = run(
        "brightnessctl",
        &["--class=backlight", "--machine-readable", "info"],
    )?;
    parse(&info).ok_or_else(|| "No display backlight is available".into())
}
fn parse(text: &str) -> Option<u8> {
    let mut fields = text.lines().next()?.rsplitn(5, ',');
    let max = fields.next()?.parse::<u64>().ok()?;
    let level = fields.next()?.strip_suffix('%')?.parse::<u8>().ok()?;
    let current = fields.next()?.parse::<u64>().ok()?;
    (fields.next()? == "backlight" && max > 0 && current <= max && level <= 100).then_some(level)
}
pub fn scroll(delta: i16) -> Result<String, String> {
    let current = read()?;
    let level = (i32::from(current) + i32::from(delta)).clamp(0, 100) as u8;
    if current == level { return Ok(String::new()); }
    set(Change::Percent(level))
}
pub fn set(change: Change) -> Result<String, String> {
    let amount = match change {
        Change::Percent(n) => format!("{}%", n.min(100)),
        Change::Step(true) => "5%+".into(),
        Change::Step(false) => "5%-".into(),
    };
    run("brightnessctl", &["--class=backlight", "set", &amount])
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_backlights_but_skips_leds_and_invalid_levels() {
        assert_eq!(parse("intel_backlight,backlight,97,38%,255"), Some(38));
        assert_eq!(parse("kbd,leds,2,67%,3"), None);
        assert_eq!(parse("panel,backlight,99,123%,80"), None);
    }
}
