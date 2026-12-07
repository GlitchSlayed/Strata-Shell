//! Window adjustment from the keyboard. Keep the requested geometry locally
//! because a Wayland client can acknowledge several steps in one commit.
use crate::Smallvil;
use smithay::{
    desktop::Window,
    input::keyboard::keysyms,
    reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State,
    utils::{IsAlive, Logical, Rectangle},

};

pub struct Adjustment {
    window: Window,
    resize: bool,
    initial: Rectangle<i32, Logical>,
    target: Rectangle<i32, Logical>,
}

impl Smallvil {
    pub fn begin_adjustment(&mut self, resize: bool) {
        if self.shell.overview || self.shell.quick_open || self.shell.calendar_open {
            return;
        }
        let Some(window) = self.active_window().cloned() else {
            return;
        };
        let Some(top) = window.toplevel() else { return };
        if resize && !crate::window_constraints::SizeLimits::current(top).resizable() { return; }
        if top.with_pending_state(|s| {
            s.states.contains(State::Maximized) || s.states.contains(State::Fullscreen)
        }) {
            return;
        }
        let Some(loc) = self.space.element_location(&window) else {
            return;
        };
        let initial = Rectangle::new(loc, window.geometry().size);
        if initial.size.w <= 0 || initial.size.h <= 0 {
            return;
        }
        self.adjustment = Some(Adjustment {
            window,
            resize,
            initial,
            target: initial,
        });
    }

    pub fn adjust_window(&mut self, key: u32, fine: bool) {
        let Some(mut op) = self.adjustment.take() else {
            return;
        };
        if !op.window.alive() || self.space.element_location(&op.window).is_none() {
            return;
        }
        let Some(top) = op.window.toplevel() else {
            return;
        };
        let done = matches!(
            key,
            keysyms::KEY_Escape | keysyms::KEY_Return | keysyms::KEY_KP_Enter
        );
        if key == keysyms::KEY_Escape {
            op.target = op.initial;
        } else if !done {
            let step = if fine { 1 } else { 10 };
            let (dx, dy) = match key {
                keysyms::KEY_Left => (-step, 0),
                keysyms::KEY_Right => (step, 0),
                keysyms::KEY_Up => (0, -step),
                keysyms::KEY_Down => (0, step),
                _ => {
                    self.adjustment = Some(op);
                    return;
                }
            };
            if op.resize {
                op.target.size.w = op.target.size.w.saturating_add(dx);
                op.target.size.h = op.target.size.h.saturating_add(dy);
            } else {
                op.target.loc.x = op.target.loc.x.saturating_add(dx);
                op.target.loc.y = op.target.loc.y.saturating_add(dy);
                if let Some(output) = self
                    .space
                    .outputs()
                    .next()
                    .and_then(|out| self.space.output_geometry(out))
                {
                    // Keep a reachable strip of the window on screen.
                    let visible = op.target.size.w.clamp(1, 32).min(output.size.w.max(1));
                    op.target.loc.x = op.target.loc.x.clamp(
                        output.loc.x - op.target.size.w + visible,
                        output.loc.x + output.size.w - visible,
                    );
                    op.target.loc.y = op
                        .target
                        .loc
                        .y
                        .clamp(output.loc.y + 32, output.loc.y + output.size.h.max(64) - 32);
                }
            }
        }
        if op.resize {
            op.target.size = crate::window_constraints::SizeLimits::current(top).constrain(op.target.size.w, op.target.size.h);
            top.with_pending_state(|s| {
                s.size = Some(op.target.size);
                if done {
                    s.states.unset(State::Resizing);
                } else {
                    s.states.set(State::Resizing);
                }
            });
            top.send_pending_configure();
        } else {
            self.space
                .map_element(op.window.clone(), op.target.loc, true);
        }
        if !done {
            self.adjustment = Some(op);
        }
    }
}
