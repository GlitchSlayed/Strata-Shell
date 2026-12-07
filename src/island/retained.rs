//! Retain unclipped history measurements independently of the output-specific card layout.
use super::{CardMetrics, CardStyle, Island, Layout, Rect};
use crate::{
    config::NotificationLayout,
    notifications::HistorySnapshot,
    shell_ui::{ComponentTrace, Memo},
    typography::{InterfaceFace, Typography},
};
use std::{rc::Rc, sync::Arc};

#[derive(Clone, PartialEq)]
struct History {
    revision: (u64, u64),
    expanded: bool,
    group: Option<Arc<str>>,
    detail: Option<u32>,
}

impl History {
    fn new(revision: (u64, u64), island: &Island) -> Self {
        Self {
            revision,
            expanded: island.expanded,
            group: island.group.clone(),
            detail: island.detail,
        }
    }
}

#[derive(PartialEq)]
struct Cards {
    history: History,
    bounds: Rect,
    height: i32,
    style: CardStyle,
    placement: NotificationLayout,
    first_row: usize,
    detail_line: usize,
    detail_font: Option<(InterfaceFace, f32)>,
}

pub struct Nodes {
    fit: Memo<(History, CardMetrics), Option<i32>>,
    cards: Memo<Cards, Option<Arc<Layout>>>,
}

impl Nodes {
    pub fn new(trace: Option<Rc<ComponentTrace>>) -> Self {
        Self {
            fit: Memo::new("notification-fit", trace.clone()),
            cards: Memo::new("notification-cards", trace),
        }
    }

    pub fn required_space(
        &self,
        island: &Island,
        history: HistorySnapshot<'_>,
        style: CardStyle,
        placement: NotificationLayout,
    ) -> Option<i32> {
        let props = (
            History::new(history.revision, island),
            style.metrics(placement),
        );
        self.fit.get(props, |(_, metrics)| {
            island.required_space(&history.items, *metrics)
        })
    }

    pub fn layout(
        &self,
        island: &Island,
        history: HistorySnapshot<'_>,
        bounds: Rect,
        height: i32,
        style: CardStyle,
        placement: NotificationLayout,
        typography: &mut Typography,
    ) -> Option<Arc<Layout>> {
        let props = Cards {
            history: History::new(history.revision, island),
            bounds,
            height,
            style,
            placement,
            first_row: island.start,
            detail_line: island.detail_line,
            detail_font: island
                .detail
                .map(|_| (typography.face.clone(), typography.scale)),
        };
        self.cards.get(props, |_| {
            island
                .layout(bounds, height, &history.items, style, placement, typography)
                .map(Arc::new)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::NotificationLayout::{Island as Separate, Merged},
        notifications::Banner,
    };
    use std::{cell::RefCell, collections::VecDeque};

    #[test]
    fn scrolling_text_reflow_and_source_changes_replace_only_affected_snapshots() {
        let items = RefCell::new(VecDeque::new());
        for (id, source) in [(1, "Mail"), (2, "Mail"), (3, "Clock")] {
            let mut b = Banner::default();
            b.id = id;
            b.source = source.into();
            b.body = "long message with enough words to wrap ".repeat(20);
            items.borrow_mut().push_back(b);
        }
        let history = |revision| HistorySnapshot {
            revision,
            items: items.borrow(),
        };
        let nodes = Nodes::new(None);
        let mut island = Island::default();
        island.expanded = true;
        let mut text = Typography::default();
        let style = CardStyle::default();
        let layout = |island: &Island, text: &mut Typography, revision, placement| {
            nodes
                .layout(
                    island,
                    history(revision),
                    (24, 40, 360, 250),
                    1100,
                    style,
                    placement,
                    text,
                )
                .unwrap()
        };
        let version = (3, 0);
        let first = layout(&island, &mut text, version, Separate);
        assert_eq!(first.rows.len(), 2);
        island.hover = Some(3);
        text.scale = 2.;
        assert!(Arc::ptr_eq(
            &first,
            &layout(&island, &mut text, version, Separate)
        ));
        island.group = Some("Mail".into());
        let grouped = layout(&island, &mut text, version, Separate);
        assert_eq!(grouped.rows.len(), 3);

        island.detail = Some(2);
        let required = nodes
            .required_space(&island, history(version), style, Separate)
            .unwrap();
        let detail = layout(&island, &mut text, version, Separate);
        assert_eq!(detail.detail.as_ref().unwrap().id, 2);
        text.scale = 1.;
        assert!(!Arc::ptr_eq(
            &detail,
            &layout(&island, &mut text, version, Separate)
        ));
        island.detail_line = 1;
        island.start = 1;
        let scrolled = layout(&island, &mut text, version, Merged);
        assert_eq!(scrolled.detail.as_ref().unwrap().start, 1);
        assert_eq!(scrolled.rows[0].0, 2);
        assert_eq!(
            nodes.required_space(&island, history(version), style, Separate),
            Some(required)
        );

        items.borrow_mut().retain(|b| b.id != 2);
        let next = layout(&island, &mut text, (4, 0), Separate);
        assert!(next.rows.iter().all(|row| row.0 != 2));
        assert!(
            nodes
                .required_space(&island, history((4, 0)), style, Separate)
                .unwrap()
                < required
        );
        assert_eq!(scrolled.detail.as_ref().unwrap().id, 2);
    }

    /// Measures the combined adaptive-height and card-layout query on stable history.
    #[test]
    #[ignore = "run with --ignored --exact and --nocapture to collect layout timings"]
    fn profile_stable_grouped_history() {
        use std::{hint::black_box, time::Instant};
        let items = RefCell::new(VecDeque::new());
        for id in 1..=64 {
            let mut banner = Banner::default();
            banner.id = id;
            banner.pinned = id < 3;
            banner.source = format!("Source {}", id % 8);
            items.borrow_mut().push_back(banner);
        }
        let nodes = Nodes::new(None);
        let mut island = Island::default();
        island.expanded = true;
        let view = || HistorySnapshot {
            items: items.borrow(),
            revision: (64, 0),
        };
        let mut text = Typography::default();
        let style = CardStyle::default();
        let bounds = (870, 40, 400, 224);
        let mut query = |cached| {
            let island = black_box(&island);
            let height = if cached {
                nodes.required_space(island, view(), style, Separate)
            } else {
                island.required_space(&items.borrow(), style.metrics(Separate))
            };
            let rect = if cached {
                nodes
                    .layout(island, view(), bounds, 720, style, Separate, &mut text)
                    .unwrap()
                    .rect
            } else {
                island
                    .layout(bounds, 720, &items.borrow(), style, Separate, &mut text)
                    .unwrap()
                    .rect
            };
            black_box((height, rect))
        };
        let expected = query(false);
        assert_eq!(query(true), expected);
        for trial in 0..7 {
            for cached in [trial % 2 == 0, trial % 2 != 0] {
                let start = Instant::now();
                for _ in 0..10_000 {
                    assert_eq!(query(cached), expected);
                }
                println!(
                    "trial={trial} retained={cached} ns_per_pair={}",
                    start.elapsed().as_nanos() / 10_000
                );
            }
        }
    }
}
