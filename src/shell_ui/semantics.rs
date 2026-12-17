//! Read-only logical allocations and accessibility metadata for compositor-owned controls.
use serde::Serialize;

pub type Bounds = (i32, i32, i32, i32);

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Role {
    Toolbar,
    Notification,
    List,
    SearchBox,
    Dialog,
    Button,
    ToggleButton,
    Slider,
    Grid,
    GridCell,
    Menu,
    MenuItem,
    TextBox,
    Label,
    Alert,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct RangeValue {
    pub current: u8,
    pub maximum: u8,
}

/// Offsets count Unicode scalar values from the beginning of the text.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct TextValue {
    pub content: String,
    pub caret: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection: Option<(usize, usize)>,
}

impl TextValue {
    pub fn from_editor(content: String, caret: usize, selection: Option<(usize, usize)>) -> Self {
        let position = |byte| content[..content.floor_char_boundary(byte)].chars().count();
        let caret = position(caret);
        let selection = selection.and_then(|(a, b)| {
            let (a, b) = (position(a), position(b));
            (a != b).then_some((a.min(b), a.max(b)))
        });
        Self {
            content,
            caret,
            selection,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activation {
    Panel(crate::system_focus::PanelItem),
    Workspace(usize),
}

/// Identifies the keyboard destination in the currently visible shell surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusTarget {
    Panel(crate::system_focus::PanelItem),
    Date(chrono::NaiveDate),
    Calendar(crate::calendar::Section),
    Quick(usize),
    PowerRow(usize),
    Device(usize),
}

#[derive(Serialize)]
pub struct Node {
    pub id: String,
    pub role: Role,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub bounds: Bounds,
    pub enabled: bool,
    #[serde(skip)]
    pub activation: Option<Activation>,
    #[serde(skip)]
    pub focus_target: Option<FocusTarget>,
    #[serde(skip)]
    pub value_target: Option<crate::quick_settings::Slider>,
    pub focused: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expanded: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<RangeValue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<TextValue>,
    #[serde(skip)]
    pub text_target: Option<super::text::TextTarget>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Node>,
}

impl Node {
    pub fn new(id: impl Into<String>, role: Role, name: impl Into<String>, bounds: Bounds) -> Self {
        Self {
            id: id.into(),
            role,
            name: name.into(),
            bounds,
            description: None,
            enabled: true,
            activation: None,
            focus_target: None,
            value_target: None,
            focused: false,
            checked: None,
            selected: None,
            expanded: None,
            value: None,
            text: None,
            text_target: None,
            children: Vec::new(),
        }
    }

    /// Clip a subtree to its visible parent and prune allocations with no visible area.
    pub fn clip(&mut self, (x, y, w, h): Bounds) -> bool {
        let (left, top, width, height) = self.bounds;
        let right = left.saturating_add(width).min(x.saturating_add(w));
        let bottom = top.saturating_add(height).min(y.saturating_add(h));
        let left = x.max(left);
        let top = y.max(top);
        if left >= right || top >= bottom {
            return false;
        }
        self.bounds = (left, top, right - left, bottom - top);
        self.children.retain_mut(|child| child.clip(self.bounds));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editor_offsets_count_characters_and_preserve_the_active_end() {
        let value = TextValue::from_editor("écō🙂".into(), 2, Some((9, 2)));
        assert_eq!(value.caret, 1);
        assert_eq!(value.selection, Some((1, 4)));
        let collapsed = TextValue::from_editor("é".into(), 2, Some((2, 2)));
        assert!(collapsed.selection.is_none());
    }
    #[test]
    fn clipping_propagates_parent_edges_and_discards_invisible_nodes() {
        let mut root = Node::new("parent", Role::Dialog, "Menu", (-2, 4, 12, 80));
        root.children
            .push(Node::new("visible", Role::Button, "Open", (6, 2, 20, 35)));
        root.children
            .push(Node::new("outside", Role::Button, "Closed", (10, 5, 2, 3)));
        assert!(root.clip((0, 0, 15, 20)));
        assert_eq!(root.bounds, (0, 4, 10, 16));
        assert_eq!(root.children.len(), 1);
        assert_eq!(root.children[0].bounds, (6, 4, 4, 16));
    }
}
