//! Logical panel display lists. A fresh shell raster replays these commands;
//! no per-output pixel strips or graphics handles live on the UI thread.
use super::{CLOCK_PADDING, Layout};
use crate::{
    quick_settings::Direction,
    shell_ui::{
        ComponentTrace,
        entity::{Dirty, Entity, Subscription},
    },
    typography::{InterfaceFace, TextStyle::Tabular, Typography},
};
use std::{borrow::Cow, rc::Rc, time::Instant};

pub(crate) type Icons = Vec<(Cow<'static, str>, Option<Direction>)>;
type Dot = (i32, i32, i32, bool);

#[derive(Clone)]
pub(crate) struct Label {
    pub(crate) text: Rc<str>,
    pub(crate) font: f32,
    pub(crate) top: i32,
}

struct Measurement {
    face: InterfaceFace,
    scale: f32,
    label: Label,
    width: i32,
}

pub(crate) struct Paint {
    pub(crate) dots: Rc<[Dot]>,
    pub(crate) clock: Option<Label>,
    pub(crate) icons: Rc<Icons>,
}

type Clock = Option<Measurement>;

pub(crate) struct Tree {
    clock: Entity<Clock>,
    label: Subscription<Clock>,
    text: Option<Label>,
    available: i32,
    activity: Entity<(usize, usize, usize)>,
    selection: Subscription<(usize, usize, usize)>,
    dots: Rc<[Dot]>,
    icons: Rc<Icons>,
}

impl Default for Tree {
    fn default() -> Self {
        let clock = Entity::new(None);
        let activity = Entity::new((0, 0, 0));
        Self {
            label: clock.subscribe(Dirty::LAYOUT | Dirty::PAINT),
            clock,
            text: None,
            available: 0,
            selection: activity.subscribe(Dirty::LAYOUT | Dirty::PAINT),
            activity,
            dots: Rc::from([]),
            icons: Rc::default(),
        }
    }
}

impl Tree {
    /// A new session must not retain the previous session's shaped labels.
    pub(crate) fn clear(&mut self) {
        self.clock.replace(None);
        self.label = self.clock.subscribe(Dirty::LAYOUT | Dirty::PAINT);
        self.text = None;
        self.activity.replace((0, 0, 0));
        self.selection = self.activity.subscribe(Dirty::LAYOUT | Dirty::PAINT);
        self.dots = Rc::from([]);
        self.icons = Rc::default();
    }

    pub(crate) fn measure(&mut self, typography: &mut Typography, label: &str) -> i32 {
        if let Some(m) = self.clock.read()
            && m.face == typography.face
            && m.scale == typography.scale
            && &*m.label.text == label
        {
            return m.width;
        }
        let scale = typography.scale;
        let font = 14_f32.min(32. / (1.35 * scale));
        let width = typography.measure_weight(label, font, Tabular(700));
        self.clock.update(|old, cx| {
            if old.as_ref().is_none_or(|m| m.width != width) {
                cx.invalidate(Dirty::LAYOUT);
            }
            cx.invalidate(Dirty::PAINT | Dirty::ACCESSIBILITY);
            *old = Some(Measurement {
                face: typography.face.clone(),
                scale,
                width,
                label: Label {
                    text: Rc::from(label),
                    font,
                    top: ((32. - font * scale * 1.35) / 2.).floor() as i32,
                },
            });
        });
        width
    }

    pub(crate) fn prepaint(
        &mut self,
        typography: &mut Typography,
        layout: &Layout,
        count: usize,
        active: usize,
        icons: Icons,
        trace: Option<&ComponentTrace>,
    ) -> Paint {
        let start = trace.map(|_| Instant::now());
        let space = layout.clock.end - layout.clock.start - 2 * CLOCK_PADDING;
        let new_label = self.label.take() != Some(Dirty::empty()) || self.available != space;
        if new_label {
            self.available = space;
            self.text = self.clock.read().as_ref().filter(|_| space > 0).map(|m| {
                let mut label = m.label.clone();
                if m.width > space {
                    label.text = Rc::from(typography.fit_weight(
                        &label.text,
                        label.font,
                        space,
                        Tabular(700),
                    ));
                }
                label
            });
        }
        self.activity.update(|state, cx| {
            if (state.0, state.1) != (layout.visible_workspaces, count) {
                cx.invalidate(Dirty::LAYOUT | Dirty::PAINT | Dirty::ACCESSIBILITY);
            }
            if state.2 != active {
                cx.invalidate(Dirty::PAINT | Dirty::ACCESSIBILITY);
            }
            *state = (layout.visible_workspaces, count, active);
        });
        let new_dots = self.selection.take() != Some(Dirty::empty());
        if new_dots {
            self.dots = layout.dots(count, active).collect();
        }
        let new_icons = *self.icons != icons;
        if new_icons {
            self.icons = Rc::new(icons);
        }
        if let (Some(trace), Some(start)) = (trace, start) {
            let event = if new_label || new_dots || new_icons {
                "build"
            } else {
                "reuse"
            };
            trace.record("panel-prepaint", event, start, None);
        }
        Paint {
            dots: self.dots.clone(),
            clock: self.text.clone(),
            icons: self.icons.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(
        tree: &mut Tree,
        t: &mut Typography,
        width: i32,
        active: usize,
        label: &str,
        icon: &'static str,
    ) -> Paint {
        let measured = tree.measure(t, label);
        let layout = Layout::new(width, 5, measured, 46, false);
        tree.prepaint(t, &layout, 5, active, vec![(icon.into(), None)], None)
    }

    fn same_clock(a: &Paint, b: &Paint) -> bool {
        Rc::ptr_eq(
            &a.clock.as_ref().unwrap().text,
            &b.clock.as_ref().unwrap().text,
        )
    }

    #[test]
    fn changed_children_do_not_rebuild_the_other_panel_lists() {
        let mut tree = Tree::default();
        let mut t = Typography::default();
        let first = render(&mut tree, &mut t, 1280, 1, "09:01", "a");
        let banner = render(&mut tree, &mut t, 1280, 1, "09:01", "a");
        assert!(same_clock(&first, &banner));
        assert!(Rc::ptr_eq(&first.dots, &banner.dots));
        assert!(Rc::ptr_eq(&first.icons, &banner.icons));
        let workspace = render(&mut tree, &mut t, 1280, 3, "09:01", "a");
        assert!(same_clock(&banner, &workspace));
        assert_ne!(banner.dots, workspace.dots);
        assert!(Rc::ptr_eq(&banner.icons, &workspace.icons));
        let minute = render(&mut tree, &mut t, 1280, 3, "09:02", "a");
        assert!(!same_clock(&workspace, &minute));
        assert!(Rc::ptr_eq(&workspace.dots, &minute.dots));
        assert!(Rc::ptr_eq(&workspace.icons, &minute.icons));
        let status = render(&mut tree, &mut t, 1280, 3, "09:02", "b");
        assert!(same_clock(&minute, &status));
        assert!(Rc::ptr_eq(&minute.dots, &status.dots));
        assert_ne!(minute.icons, status.icons);
        assert_eq!(&*first.clock.unwrap().text, "09:01");
    }

    #[test]
    fn narrowing_font_change_and_session_reset_revalidate_the_visible_clock() {
        let mut tree = Tree::default();
        let mut t = Typography::default();
        let label = "Monday, June 10 09:00";
        let wide = render(&mut tree, &mut t, 1280, 2, label, "icon");
        let narrow = render(&mut tree, &mut t, 80, 2, label, "icon");
        assert!(narrow.clock.is_none());
        assert!(narrow.dots.is_empty());
        let back = render(&mut tree, &mut t, 1280, 2, label, "icon");
        assert_eq!(&*back.clock.as_ref().unwrap().text, label);
        assert_eq!(back.dots, wide.dots);
        t.scale = 2.;
        let scaled = render(&mut tree, &mut t, 1280, 2, label, "icon");
        assert!(scaled.clock.as_ref().unwrap().font < back.clock.as_ref().unwrap().font);
        assert!(!same_clock(&scaled, &back));
        tree.clear();
        let reset = render(&mut tree, &mut t, 1280, 2, label, "icon");
        assert!(!same_clock(&scaled, &reset));
        assert!(!Rc::ptr_eq(&scaled.dots, &reset.dots));
        assert!(!Rc::ptr_eq(&scaled.icons, &reset.icons));
    }
}
