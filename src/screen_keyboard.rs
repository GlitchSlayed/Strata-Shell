//! Touch keyboard for the bottom-edge gesture. Keycaps follow the active XKB layout.
use crate::Smallvil;
use smithay::{
    backend::input::{InputTime, KeyState},
    input::keyboard::{FilterResult, Keycode},
    utils::SERIAL_COUNTER,
};
use std::collections::BTreeMap;

const ROWS: &[&[u32]] = &[
    &[2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14],
    &[16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27],
    &[30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 28],
    &[42, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53],
    &[0, 57, 105, 106],
];
#[derive(Default)]
pub struct Keyboard {
    pub visible: bool,
    shifted: bool,
    labels: BTreeMap<u32, String>,
}
fn height(h: i32) -> i32 {
    (h * 2 / 5).clamp(1, 260)
}
fn cells(size: (i32, i32)) -> impl Iterator<Item = (u32, (i32, i32, i32, i32))> {
    let (w, h) = size;
    let board = height(h);
    ROWS.iter().enumerate().flat_map(move |(r, row)| {
        let bottom = h - board + board * (r + 1) as i32 / 5;
        let y = h - board + board * r as i32 / 5;
        let total = if r == 4 { 10 } else { row.len() as i32 };
        let mut start = 0;
        row.iter().map(move |&key| {
            let end = start + if key == 57 { 7 } else { 1 };
            let x = start * w / total;
            let rect = (x, y, end * w / total - x, bottom - y);
            start = end;
            (key, rect)
        })
    })
}
impl Keyboard {
    pub fn contains(&self, h: i32, y: f64) -> bool {
        self.visible && y >= (h - height(h)) as f64
    }
    pub fn draw(
        &self,
        pixels: &mut crate::output_scale::Raster,
        size: (i32, i32),
        theme: crate::theme::Theme,
        font: &mut crate::typography::Typography,
    ) {
        let (w, h) = size;
        crate::theme::rounded(
            pixels,
            size,
            (0, h - height(h), w, height(h)),
            0.,
            theme.surface,
        );
        for (key, (x, y, w, h)) in cells(size) {
            let label = match key {
                0 => "Hide",
                14 => "⌫",
                28 => "Enter",
                42 => "⇧",
                57 => "Space",
                105 => "←",
                106 => "→",
                _ => self.labels.get(&key).map_or("", String::as_str),
            };
            crate::theme::rounded(
                pixels,
                size,
                (x + 2, y + 2, (w - 4).max(1), (h - 4).max(1)),
                5.,
                if key == 42 && self.shifted {
                    theme.accent
                } else {
                    theme.raised
                },
            );
            font.draw(
                pixels,
                size,
                (x + w / 2, y + (h - 20) / 2),
                label,
                16.,
                theme.foreground,
                true,
            );
        }
    }
}
impl Smallvil {
    pub fn toggle_keyboard(&mut self) {
        self.shell.screen_keyboard.visible = !self.shell.screen_keyboard.visible;
        self.shell.screen_keyboard.shifted = false;
        self.refresh_keycaps();
    }
    pub fn refresh_keycaps(&mut self) {
        let shift = self.shell.screen_keyboard.shifted;
        let labels = self
            .seat
            .get_keyboard()
            .unwrap()
            .with_xkb_state(self, |ctx| {
                let xkb = ctx.xkb().lock().unwrap();
                // Only read the borrowed keymap while holding the XKB mutex.
                let map = unsafe { xkb.keymap() };
                ROWS.iter()
                    .flat_map(|row| row.iter())
                    .filter_map(|&key| {
                        let level = u32::from(shift);
                        let code = Keycode::from(key + 8);
                        let layout = unsafe { xkb.state() }.key_get_layout(code);
                        let ch = map
                            .key_get_syms_by_level(code, layout, level)
                            .first()
                            .or_else(|| map.key_get_syms_by_level(code, layout, 0).first())?
                            .key_char()?;
                        Some((key, ch.to_string()))
                    })
                    .collect()
            });
        self.shell.screen_keyboard.labels = labels;
        self.shell.invalidate_overlay();
    }
    pub fn tap_key(&mut self, size: (i32, i32), p: (i32, i32), time: InputTime) {
        let Some((key, _)) = cells(size)
            .find(|(_, (x, y, w, h))| p.0 >= *x && p.0 < x + w && p.1 >= *y && p.1 < y + h)
        else {
            return;
        };
        match key {
            0 => self.toggle_keyboard(),
            42 => {
                self.shell.screen_keyboard.shifted = !self.shell.screen_keyboard.shifted;
                self.refresh_keycaps();
            }
            _ => {
                let shift = self.shell.screen_keyboard.shifted;
                let keyboard = self.seat.get_keyboard().unwrap();
                let source = smithay::input::keyboard::KeyboardSource::new_auxiliary();
                let press = |this: &mut Self, key: u32, state| {
                    keyboard.input_from_source::<(), _>(
                        source,
                        this,
                        (key + 8).into(),
                        state,
                        SERIAL_COUNTER.next_serial(),
                        time,
                        |_, _, _| FilterResult::Forward,
                    );
                };
                if self.shell.run_dialog.is_some()
                    || self.shell.overview
                    || self.shell.calendar_open
                    || self.shell.quick_open
                {
                    let sym = match key {
                        14 => 0xff08,
                        28 => 0xff0d,
                        57 => 32,
                        105 => 0xff51,
                        106 => 0xff53,
                        _ => 0,
                    };
                    let ch = if key == 57 {
                        Some(' ')
                    } else {
                        self.shell
                            .screen_keyboard
                            .labels
                            .get(&key)
                            .and_then(|s| s.chars().next())
                            .filter(|s| !s.is_control())
                    };
                    if self.shell.run_dialog.is_some() {
                        self.command_key(sym, ch, 0);
                    } else if self.shell.overview
                        && !self.shell.quick_open
                        && !self.shell.calendar_open
                    {
                        if key == 14 {
                            self.shell.query.pop();
                        } else if key == 28 {
                            self.activate_result(false);
                        } else if let Some(c) = ch {
                            self.shell.query.push(c);
                        }
                        self.shell.focused_result = None;
                    }
                } else {
                    let virtual_shift = shift && !keyboard.modifier_state().shift;
                    if virtual_shift {
                        press(self, 42, KeyState::Pressed);
                    }
                    press(self, key, KeyState::Pressed);
                    press(self, key, KeyState::Released);
                    if virtual_shift {
                        press(self, 42, KeyState::Released);
                    }
                }
                if shift {
                    self.shell.screen_keyboard.shifted = false;
                    self.refresh_keycaps();
                }
                self.shell.invalidate_overlay();
            }
        }
    }
}
