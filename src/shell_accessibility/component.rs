//! AT-SPI coordinates use the same logical desktop as shell pointer input.
use super::{
    protocol::{Reference, reference},
    tree::{Item, NULL, Tree},
};
use crate::shell_ui::semantics::Bounds;
use gio::{glib::Variant, prelude::*};

const INVALID: &str = "org.freedesktop.DBus.Error.InvalidArgs";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometry {
    pub local: Bounds,
    pub output: (i32, i32),
    pub layer: Layer,
}

// Numeric values are part of the AT-SPI Component protocol.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    Widget = 3,
    Popup = 5,
    Overlay = 6,
    Window = 7,
}

impl Geometry {
    pub fn screen(self) -> Bounds {
        let (x, y, w, h) = self.local;
        (
            x.saturating_add(self.output.0),
            y.saturating_add(self.output.1),
            w,
            h,
        )
    }

    pub(super) fn in_space(
        self,
        space: u32,
        parent: impl FnOnce() -> Option<Self>,
    ) -> Result<Bounds, &'static str> {
        let (x, y, w, h) = self.local;
        Ok(match space {
            0 => self.screen(),
            1 => self.local,
            2 => match parent() {
                Some(p) => (x - p.local.0, y - p.local.1, w, h),
                None => self.screen(), // The output frame's parent is the application.
            },
            _ => return Err(INVALID),
        })
    }
}

fn contains((x, y, w, h): Bounds, px: i64, py: i64) -> bool {
    (0..i64::from(w)).contains(&(px - i64::from(x)))
        && (0..i64::from(h)).contains(&(py - i64::from(y)))
}

// The toolkit clips children to their parent and orders siblings back to front.
fn descendant<'a>(tree: &'a Tree, item: &'a Item, x: i64, y: i64) -> Option<&'a str> {
    for path in item.children.iter().rev() {
        let child = &tree[path];
        if child.geometry.is_some_and(|g| contains(g.local, x, y)) {
            return Some(descendant(tree, child, x, y).unwrap_or(path));
        }
    }
    None
}

pub fn reply(
    tree: &Tree,
    item: &Item,
    name: &str,
    method: &str,
    args: &Variant,
) -> Result<Variant, &'static str> {
    let geometry = item
        .geometry
        .ok_or("org.freedesktop.DBus.Error.UnknownInterface")?;
    let bounds =
        |space| geometry.in_space(space, || tree.get(&item.parent).and_then(|p| p.geometry));
    let (_, _, width, height) = geometry.local;
    let body = match method {
        "GetExtents" | "GetPosition" => {
            let (space,) = args.get::<(u32,)>().ok_or(INVALID)?;
            let rect = bounds(space)?;
            if method == "GetExtents" {
                (rect,).to_variant()
            } else {
                (rect.0, rect.1).to_variant()
            }
        }
        "Contains" | "GetAccessibleAtPoint" => {
            let (x, y, space) = args.get::<(i32, i32, u32)>().ok_or(INVALID)?;
            let rect = bounds(space)?;
            let (x, y) = (i64::from(x), i64::from(y));
            let inside = contains(rect, x, y);
            if method == "Contains" {
                (inside,).to_variant()
            } else {
                let target: Reference = if inside {
                    let local_x = x - i64::from(rect.0) + i64::from(geometry.local.0);
                    let local_y = y - i64::from(rect.1) + i64::from(geometry.local.1);
                    descendant(tree, item, local_x, local_y).map(|path| reference(name, path))
                } else {
                    None
                }
                .unwrap_or_else(|| reference("", NULL));
                (target,).to_variant()
            }
        }
        "GetSize" | "GetLayer" | "GetMDIZOrder" | "GetAlpha" => {
            args.get::<()>().ok_or(INVALID)?;
            match method {
                "GetSize" => (width, height).to_variant(),
                "GetLayer" => (geometry.layer as u32,).to_variant(),
                "GetMDIZOrder" => (-1i16,).to_variant(),
                _ => (1.0f64,).to_variant(),
            }
        }
        // The shell owns layout and scrolling for these controls.
        "SetSize" if args.is::<(i32, i32)>() => (false,).to_variant(),
        "SetPosition" if args.is::<(i32, i32, u32)>() => (false,).to_variant(),
        "SetExtents" if args.is::<(i32, i32, i32, i32, u32)>() => (false,).to_variant(),
        "ScrollTo" if args.is::<(u32,)>() => (false,).to_variant(),
        "ScrollToPoint" if args.is::<(u32, i32, i32)>() => (false,).to_variant(),
        "SetSize" | "SetPosition" | "SetExtents" | "ScrollTo" | "ScrollToPoint" => {
            return Err(INVALID);
        }
        _ => return Err("org.freedesktop.DBus.Error.UnknownMethod"),
    };
    Ok(body)
}
