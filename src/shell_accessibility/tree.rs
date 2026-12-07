//! Stable AT-SPI object paths and an ordered projection of the visible shell.
use super::component::{Geometry, Layer};
use crate::shell_ui::{
    semantics::{Node, RangeValue, Role},
    snapshot::{Output, Snapshot},
};
use std::collections::BTreeMap;
use std::fmt::Write;

pub const ROOT: &str = "/org/a11y/atspi/accessible/root";
pub const CACHE: &str = "/org/a11y/atspi/cache";
pub const NULL: &str = "/org/a11y/atspi/null";

pub const FOCUSED: u64 = 1 << 12;

pub const STATES: &[(u32, &str)] = &[
    (4, "checked"),
    (7, "editable"),
    (8, "enabled"),
    (9, "expandable"),
    (10, "expanded"),
    (11, "focusable"),
    (12, "focused"),
    (22, "selectable"),
    (23, "selected"),
    (24, "sensitive"),
    (25, "showing"),
    (26, "single-line"),
    (30, "visible"),
    (38, "selectable-text"),
    (41, "checkable"),
];

#[derive(Debug, PartialEq)]
pub struct Item {
    pub geometry: Option<Geometry>,
    pub id: String,
    pub name: String,
    pub description: String,
    pub role: (u32, &'static str),
    pub states: u64,
    pub text_target: Option<crate::shell_ui::text::TextTarget>,
    pub text: Option<Box<super::text::Published>>,
    pub value: Option<RangeValue>,
    pub activation: Option<crate::shell_ui::semantics::Activation>,
    pub parent: String,
    pub index: i32,
    pub children: Vec<String>,
}
impl Item {
    /// Fields transmitted in the cache record. The object path is its tree key.
    pub fn same_cache_item(&self, other: &Self) -> bool {
        self.index == other.index
            && self.children.len() == other.children.len()
            && self.geometry.is_some() == other.geometry.is_some()
            && self.role == other.role
            && self.states == other.states
            && self.parent == other.parent
            && self.name == other.name
            && self.description == other.description
            && self.activation.is_some() == other.activation.is_some()
            && self.text_target.is_some() == other.text_target.is_some()
            && self.text.is_some() == other.text.is_some()
            && self.value.is_some() == other.value.is_some()
    }
}
pub type Tree = BTreeMap<String, Item>;

fn child(parent: &str, id: &str) -> String {
    let mut result = format!("{parent}/n");
    for byte in id.bytes() {
        if byte.is_ascii_alphanumeric() {
            result.push(byte as char);
        } else {
            write!(result, "_{byte:02x}").unwrap();
        }
    }
    result
}
/// Reverse the path segment emitted by `child`. Borrow common ASCII IDs.
pub fn segment_id(segment: &str) -> Option<std::borrow::Cow<'_, str>> {
    use std::borrow::Cow;
    let id = segment.strip_prefix('n')?;
    if id.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return Some(Cow::Borrowed(id));
    }
    let hex = |digit| match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        _ => None,
    };
    let mut decoded = Vec::with_capacity(id.len());
    let mut bytes = id.bytes();
    while let Some(byte) = bytes.next() {
        if byte.is_ascii_alphanumeric() {
            decoded.push(byte);
        } else if byte == b'_' {
            let byte = (hex(bytes.next()?)? << 4) | hex(bytes.next()?)?;
            if byte.is_ascii_alphanumeric() {
                return None;
            }
            decoded.push(byte);
        } else {
            return None;
        }
    }
    String::from_utf8(decoded).ok().map(Cow::Owned)
}

const VISIBLE: u64 = (1 << 25) | (1 << 30);
const ENABLED: u64 = (1 << 8) | (1 << 24);

fn role(node: &Node) -> (u32, &'static str) {
    match node.role {
        Role::Toolbar => (63, "tool bar"),
        Role::Notification => (101, "notification"),
        Role::List => (31, "list"),
        Role::SearchBox | Role::TextBox => (79, "entry"),
        Role::Dialog => (16, "dialog"),
        Role::Button => (43, "push button"),
        Role::ToggleButton => (62, "toggle button"),
        Role::Slider => (51, "slider"),
        Role::Grid => (55, "table"),
        Role::GridCell => (56, "table cell"),
        Role::Menu => (33, "menu"),
        Role::MenuItem if node.checked.is_some() => (8, "check menu item"),
        Role::MenuItem => (35, "menu item"),
        Role::Label => (29, "label"),
        Role::Alert => (2, "alert"),
    }
}

fn insert(tree: &mut Tree, parent: &str, mut item: Item) -> String {
    let path = child(parent, &item.id);
    let siblings = &mut tree.get_mut(parent).unwrap().children;
    item.index = siblings.len() as i32;
    siblings.push(path.clone());
    tree.insert(path.clone(), item);
    path
}

fn append(tree: &mut Tree, parent: &str, node: Node) {
    let container = tree[parent]
        .geometry
        .expect("semantic nodes belong to an output");
    let layer = if container.layer == Layer::Window {
        match node.role {
            Role::Dialog | Role::Menu => Layer::Popup,
            Role::Notification => Layer::Overlay,
            _ => Layer::Widget,
        }
    } else {
        container.layer
    };
    let geometry = Some(Geometry {
        local: node.bounds,
        output: container.output,
        layer,
    });
    let role = role(&node);
    let mut states = VISIBLE;
    if node.enabled {
        states |= ENABLED;
    }
    for (value, bit) in [
        (node.focused, 12),
        (node.text_target.is_some(), 26),
        (node.text_target.is_some(), 38),
        (node.checked.is_some(), 41),
        (node.checked == Some(true), 4),
        (node.selected.is_some(), 22),
        (node.selected == Some(true), 23),
        (node.expanded.is_some(), 9),
        (node.expanded == Some(true), 10),
        (matches!(node.role, Role::TextBox | Role::SearchBox), 7),
        (
            node.focused
                || (node.enabled
                    && matches!(
                        node.role,
                        Role::Button
                            | Role::ToggleButton
                            | Role::MenuItem
                            | Role::GridCell
                            | Role::TextBox
                            | Role::SearchBox
                            | Role::Slider
                    )),
            11,
        ),
    ] {
        if value {
            states |= 1 << bit;
        }
    }
    let path = insert(
        tree,
        parent,
        Item {
            geometry,
            id: node.id,
            name: node.name,
            description: node.description.unwrap_or_default(),
            role,
            states,
            text_target: node.text_target.filter(|_| node.enabled),
            text: node
                .text
                .map(|value| Box::new(super::text::Published::new(value))),
            value: node.value,
            activation: node.activation,
            parent: parent.into(),
            index: 0,
            children: Vec::new(),
        },
    );
    for sub in node.children {
        append(tree, &path, sub);
    }
}

pub fn build(snapshot: Snapshot) -> Tree {
    from_outputs(if snapshot.locked {
        Vec::new()
    } else {
        snapshot.outputs
    })
}

fn from_outputs(outputs: Vec<Output>) -> Tree {
    let mut tree = Tree::new();
    tree.insert(
        ROOT.into(),
        Item {
            geometry: None,
            id: "strata-shell".into(),
            name: "Strata Shell".into(),
            description: String::new(),
            role: (75, "application"),
            states: ENABLED | VISIBLE,
            text_target: None,
            text: None,
            value: None,
            activation: None,
            parent: String::new(),
            index: -1,
            children: Vec::new(),
        },
    );
    for output in outputs {
        let path = insert(
            &mut tree,
            ROOT,
            Item {
                geometry: Some(Geometry {
                    local: (0, 0, output.size.0, output.size.1),
                    output: output.origin,
                    layer: Layer::Window,
                }),
                id: output.name.clone(),
                name: output.name,
                description: String::new(),
                role: (23, "frame"),
                states: ENABLED | VISIBLE,
                text_target: None,
                text: None,
                value: None,
                activation: None,
                parent: ROOT.into(),
                index: 0,
                children: Vec::new(),
            },
        );
        for surface in output.surfaces {
            append(&mut tree, &path, surface);
        }
    }
    tree
}

#[cfg(test)]
mod tests {
    use super::*;
    fn output(name: &str, origin: (i32, i32), scale: f64, surfaces: Vec<Node>) -> Output {
        Output {
            name: name.into(),
            origin,
            size: (800, 600),
            scale,
            surfaces,
        }
    }

    #[test]
    fn mixed_scale_outputs_preserve_window_and_parent_coordinates_across_moves() {
        use crate::shell_accessibility::{component, protocol::Reference};
        use gio::prelude::*;
        let surfaces = || {
            let mut dialog = Node::new("dialog", Role::Dialog, "Popup", (8, 20, 100, 90));
            dialog
                .children
                .push(Node::new("left", Role::Button, "Left", (10, 30, 40, 12)));
            dialog
                .children
                .push(Node::new("right", Role::Button, "Right", (40, 30, 40, 12)));
            vec![dialog]
        };
        let desktop = |origin| {
            from_outputs(vec![
                output("left", origin, 1.75, surfaces()),
                output("main", (0, 0), 1.25, surfaces()),
            ])
        };
        let tree = desktop((-800, -100));
        let frame = &tree[&tree[ROOT].children[0]];
        let popup = &tree[&frame.children[0]];
        let button = &tree[&popup.children[1]];
        let extents = |item: &Item, space: u32| {
            component::reply(&tree, item, "", "GetExtents", &(space,).to_variant())
                .unwrap()
                .get::<((i32, i32, i32, i32),)>()
                .unwrap()
                .0
        };
        assert_eq!(extents(frame, 2), (-800, -100, 800, 600));
        assert_eq!(extents(button, 0), (-760, -70, 40, 12));
        assert_eq!(extents(button, 1), (40, 30, 40, 12));
        assert_eq!(extents(button, 2), (32, 10, 40, 12));
        let hit = |x: i32, y: i32| {
            component::reply(
                &tree,
                frame,
                ":1.1",
                "GetAccessibleAtPoint",
                &(x, y, 0u32).to_variant(),
            )
            .unwrap()
            .get::<(Reference,)>()
            .unwrap()
            .0
            .1
        };
        assert_eq!(hit(-760i32, -70i32).as_str(), popup.children[1]);
        assert_eq!(hit(-720, -70).as_str(), frame.children[0]);
        assert_eq!(hit(i32::MAX, i32::MIN).as_str(), NULL);
        let moved = desktop((175, 260));
        for (path, item) in &tree {
            assert!(item.same_cache_item(&moved[path]));
        }
        assert_eq!(
            moved[&popup.children[1]].geometry.unwrap().screen(),
            (215, 290, 40, 12)
        );
        let other = &tree[&tree[ROOT].children[1]];
        assert_eq!(
            tree[&other.children[0]].geometry,
            moved[&other.children[0]].geometry
        );
    }

    #[test]
    fn focus_and_checked_state_are_independent_from_action_availability() {
        let mut checked = Node::new("sticky", Role::MenuItem, "Always on Top", (0, 0, 10, 10));
        checked.checked = Some(true);
        checked.focused = true;
        let mut disabled = Node::new("resize", Role::MenuItem, "Resize", (0, 10, 10, 10));
        disabled.enabled = false;
        let mut root = Node::new("menu", Role::Menu, "Window Menu", (0, 0, 10, 20));
        root.children = vec![checked, disabled];
        let tree = from_outputs(vec![output("main", (0, 0), 1.0, vec![root])]);
        let frame = &tree[&tree[ROOT].children[0]];
        let menu = &tree[&frame.children[0]];
        let sticky = &tree[&menu.children[0]];
        let resize = &tree[&menu.children[1]];
        assert_eq!(sticky.role, (8, "check menu item"));
        assert_eq!(sticky.index, 0);
        assert!(sticky.activation.is_none());
        let expected = (1u64 << 4) | (1u64 << 12) | (1u64 << 41);
        assert_eq!(sticky.states & expected, expected);
        assert_eq!(resize.role, (35, "menu item"));
        assert_eq!(resize.index, 1);
        assert_eq!(resize.states, VISIBLE);
    }

    #[test]
    fn cache_tracks_value_interface_presence_and_leaves_levels_to_property_events() {
        let slider = |value| Item {
            geometry: None,
            id: "output-volume".into(),
            name: "Output Volume".into(),
            description: String::new(),
            role: (51, "slider"),
            states: ENABLED | VISIBLE,
            text_target: None,
            text: None,
            value,
            activation: None,
            parent: ROOT.into(),
            index: 0,
            children: Vec::new(),
        };
        let muted = slider(Some(RangeValue {
            current: 0,
            maximum: 100,
        }));
        let boosted = slider(Some(RangeValue {
            current: 125,
            maximum: 153,
        }));
        let unavailable = slider(None);
        assert!(muted.same_cache_item(&boosted));
        assert!(!boosted.same_cache_item(&unavailable));
    }

    #[test]
    fn unicode_slashes_and_literal_escapes_have_distinct_legal_paths() {
        let mut paths = std::collections::HashSet::new();
        for id in ["", "a/b", "a_2fb", "é", "_c3_a9", "12"] {
            let path = child(ROOT, id);
            assert!(gio::glib::variant::ObjectPath::try_from(path.as_str()).is_ok());
            assert_eq!(
                segment_id(path.rsplit('/').next().unwrap()).as_deref(),
                Some(id)
            );
            assert!(paths.insert(path));
        }
        for invalid in ["", "xid", "na_61", "na_2F", "n_", "n_a", "n_ff", "na-b"] {
            assert!(segment_id(invalid).is_none());
        }
    }
}
