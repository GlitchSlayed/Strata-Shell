use crate::{
    shell_ui::semantics::{Node, Role},
    window_switcher::{Switcher, SwitcherStyle},
};

pub(super) fn surfaces(
    switcher: &Switcher,
    size: (i32, i32),
    style: SwitcherStyle,
    nodes: &mut Vec<Node>,
) {
    let page = switcher.layout(size, style);
    let title = if switcher.window_mode {
        "Windows"
    } else {
        "Applications"
    };
    let mut row = Node::new("switcher", Role::Grid, title, page.bounds());
    for local in 0..page.count {
        let index = page.first + local;
        let entry = &switcher.entries[index];
        let mut cell = Node::new(
            format!("switcher-entry-{index}"),
            Role::GridCell,
            entry.title(),
            page.cell_bounds(local, switcher.window_mode),
        );
        let selected = switcher.selected == index;
        cell.selected = Some(selected);
        cell.focused = selected && switcher.member.is_none();
        row.children.push(cell);
    }
    nodes.push(row);

    if let Some(page) = switcher.member_page(size, style) {
        let entry = &switcher.entries[switcher.selected];
        let mut row = Node::new("switcher-members", Role::Grid, entry.title(), page.bounds());
        for local in 0..page.count {
            let index = page.first + local;
            let mut cell = Node::new(
                format!("switcher-member-{}-{index}", switcher.selected),
                Role::GridCell,
                &entry.members[index].1,
                page.cell_bounds(local, false),
            );
            cell.focused = switcher.member == Some(index);
            cell.selected = Some(cell.focused);
            row.children.push(cell);
        }
        nodes.push(row);
    }
}
