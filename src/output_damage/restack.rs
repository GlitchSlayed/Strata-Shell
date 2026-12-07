//! Exercise the damage tracker used by the GLES desktop and overview previews.
use smithay::{
    backend::renderer::{
        damage::OutputDamageTracker,
        element::{Element, Id},
        utils::{CommitCounter, DamageSet, OpaqueRegions},
    },
    utils::{Buffer, Physical, Rectangle, Scale, Transform},
};

type Rect = Rectangle<i32, Physical>;

fn rect(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect::new((x, y).into(), (w, h).into())
}

#[derive(Clone)]
struct Layer {
    id: Id,
    bounds: Rect,
    commit: CommitCounter,
    patch: Rect,
    effect: bool,
    alpha: f32,
}

impl Layer {
    fn new(bounds: Rect) -> Self {
        Self {
            id: Id::new(),
            bounds,
            commit: CommitCounter::default(),
            patch: Rect::from_size(bounds.size),
            effect: false,
            alpha: 0.75,
        }
    }
}

impl Element for Layer {
    fn id(&self) -> &Id {
        &self.id
    }
    fn current_commit(&self) -> CommitCounter {
        self.commit
    }
    fn src(&self) -> Rectangle<f64, Buffer> {
        Rectangle::from_size((32., 32.).into())
    }
    fn geometry(&self, _: Scale<f64>) -> Rect {
        self.bounds
    }
    fn damage_since(
        &self,
        _: Scale<f64>,
        previous: Option<CommitCounter>,
    ) -> DamageSet<i32, Physical> {
        if previous == Some(self.commit) {
            DamageSet::default()
        } else {
            DamageSet::from_slice(&[self.patch])
        }
    }
    fn opaque_regions(&self, _: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        if self.alpha == 1.0 {
            OpaqueRegions::from_slice(&[Rect::from_size(self.bounds.size)])
        } else {
            OpaqueRegions::default()
        }
    }
    fn is_framebuffer_effect(&self) -> bool {
        self.effect
    }
    fn alpha(&self) -> f32 {
        self.alpha
    }
}

fn tracker(layers: &[Layer]) -> OutputDamageTracker {
    let mut tracker = OutputDamageTracker::new((160, 96), 1., Transform::Normal);
    assert_eq!(
        tracker
            .damage_output(0, layers)
            .unwrap()
            .0
            .unwrap()
            .as_slice(),
        &[rect(0, 0, 160, 96)]
    );
    tracker
}

fn frame(tracker: &mut OutputDamageTracker, layers: &[Layer], age: usize) -> Vec<Rect> {
    tracker
        .damage_output(age, layers)
        .unwrap()
        .0
        .cloned()
        .unwrap_or_default()
}

fn covers(damage: &[Rect], area: Rect) -> bool {
    (area.loc.y..area.loc.y + area.size.h).all(|y| {
        (area.loc.x..area.loc.x + area.size.w).all(|x| damage.iter().any(|r| r.contains((x, y))))
    })
}

#[test]
fn clipped_overlap_and_content_damage_survive_the_same_restack() {
    let mut layers = [
        Layer::new(rect(-12, 20, 52, 48)),
        Layer::new(rect(-4, 32, 100, 48)),
    ];
    let overlap = rect(0, 32, 40, 36);
    let mut t = tracker(&layers);
    layers.swap(0, 1);
    assert_eq!(frame(&mut t, &layers, 1), [overlap]);
    layers.swap(0, 1);
    layers[0].commit.increment();
    layers[0].patch = rect(16, 1, 4, 3);
    layers[1].commit.increment();
    layers[1].patch = rect(82, 42, 3, 2);
    let dirty = frame(&mut t, &layers, 1);
    for region in [rect(4, 21, 4, 3), overlap, rect(78, 74, 3, 2)] {
        assert!(covers(&dirty, region), "missing {region:?} in {dirty:?}");
    }
    assert!(!covers(&dirty, rect(94, 79, 1, 1)));
    // After a later change, a reused backbuffer still needs the previous swap.
    layers[0].commit.increment();
    let repair = frame(&mut t, &layers, 2);
    assert!(covers(&repair, overlap) && covers(&repair, rect(78, 74, 3, 2)));
    assert_eq!(frame(&mut t, &layers, 0), [rect(0, 0, 160, 96)]);
}

#[test]
fn disjoint_swaps_remain_quiet_and_a_later_intersection_is_repaired() {
    let mut layers = [
        Layer::new(rect(4, 4, 32, 32)),
        Layer::new(rect(68, 4, 32, 32)),
    ];
    let mut t = tracker(&layers);
    layers.swap(0, 1);
    assert!(frame(&mut t, &layers, 1).is_empty());
    assert!(frame(&mut t, &layers, 1).is_empty());
    layers[0].bounds.loc.x = 20;
    let moved = frame(&mut t, &layers, 1);
    for area in [rect(68, 4, 32, 32), rect(20, 4, 32, 32)] {
        assert!(covers(&moved, area));
    }
    assert!(
        !covers(&moved, rect(4, 4, 1, 1)),
        "unmoved sibling damaged: {moved:?}"
    );
    layers.swap(0, 1);
    assert_eq!(frame(&mut t, &layers, 1), [rect(20, 4, 16, 32)]);
}

#[test]
fn two_independent_swaps_preserve_earlier_damage_and_backdrop_capture() {
    let mut layers = [
        Layer::new(rect(4, 4, 16, 16)),
        Layer::new(rect(16, 4, 16, 16)),
        Layer::new(rect(64, 8, 16, 16)),
        Layer::new(rect(72, 8, 16, 16)),
    ];
    let mut t = tracker(&layers);
    layers.swap(0, 1);
    layers.swap(2, 3);
    let dirty = frame(&mut t, &layers, 1);
    assert_eq!(dirty, [rect(16, 4, 4, 16), rect(72, 8, 8, 16)]);
    let mut backdrop = Layer::new(rect(13, 0, 12, 24));
    backdrop.effect = true;
    let mut elements = vec![backdrop.clone()];
    elements.extend(layers);
    let mut t = tracker(&elements);
    elements.swap(1, 2);
    let (dirty, states) = t.damage_output(1, &elements).unwrap();
    assert!(
        states
            .element_render_state(backdrop.id)
            .unwrap()
            .needs_capture
    );
    assert!(covers(dirty.unwrap(), backdrop.bounds));

    // Moving content in front of an unchanged effect leaves its captured backdrop valid.
    elements.rotate_left(1);
    let mut t = tracker(&elements);
    elements.swap(0, 1);
    let (dirty, states) = t.damage_output(1, &elements).unwrap();
    assert_eq!(dirty.unwrap().as_slice(), &[rect(16, 4, 4, 16)]);
    assert!(
        !states
            .element_render_state(elements.last().unwrap().id.clone())
            .unwrap()
            .needs_capture
    );
}

#[test]
fn changed_mappings_repeated_instances_and_effects_use_full_footprints() {
    let a = Layer::new(rect(4, 8, 32, 32));
    let b = Layer::new(rect(24, 8, 32, 32));
    for reason in ["effect", "alpha", "move", "duplicate", "nonadjacent"] {
        let mut layers = vec![a.clone(), b.clone()];
        match reason {
            "effect" => layers[0].effect = true,
            "duplicate" => {
                let mut extra = a.clone();
                extra.bounds.loc.x = 100;
                layers.push(extra);
            }
            "nonadjacent" => layers.insert(1, Layer::new(rect(110, 4, 20, 20))),
            _ => {}
        }
        let mut t = tracker(&layers);
        let last = if reason == "nonadjacent" { 2 } else { 1 };
        layers.swap(0, last);
        match reason {
            "alpha" => layers[0].alpha = 0.5,
            "move" => layers[0].bounds.loc.y += 4,
            _ => {}
        }
        let damage = frame(&mut t, &layers, 1);
        for area in [a.bounds, b.bounds, layers[0].bounds] {
            assert!(
                covers(&damage, area),
                "{reason} missed {area:?} in {damage:?}"
            );
        }
    }
}

#[test]
fn occluding_a_child_preserves_parent_and_background_damage() {
    let child = Layer::new(rect(24, 24, 32, 24));
    let mut parent = Layer::new(rect(8, 8, 88, 64));
    parent.alpha = 1.0;
    let mut floor = Layer::new(rect(0, 0, 160, 96));
    let mut layers = vec![child.clone(), parent.clone(), floor.clone()];
    let mut t = tracker(&layers);
    layers.swap(0, 1);
    assert_eq!(frame(&mut t, &layers, 1), [child.bounds]);
    // The two unchanged mappings can each report new damage alongside the reveal.
    parent.commit.increment();
    parent.patch = rect(69, 48, 3, 2);
    floor.commit.increment();
    floor.patch = rect(139, 80, 4, 3);
    layers = vec![child.clone(), parent, floor];
    let dirty = frame(&mut t, &layers, 1);
    for r in [child.bounds, rect(77, 56, 3, 2), rect(139, 80, 4, 3)] {
        assert!(covers(&dirty, r), "missing {r:?} in {dirty:?}");
    }
    assert!(!covers(&dirty, rect(115, 70, 1, 1)));
    assert!(frame(&mut t, &layers, 1).is_empty());
}

#[test]
fn count_changes_respect_mapping_effects_and_duplicate_ids() {
    let leaf = Layer::new(rect(8, 4, 32, 20));
    let base = Layer::new(rect(0, 0, 144, 88));
    // An overlapping effect above a removed surface still recaptures its backdrop.
    let mut effect = Layer::new(rect(24, 12, 52, 32));
    effect.effect = true;
    let mut t = tracker(&[effect.clone(), leaf.clone(), base.clone()]);
    let (dirty, states) = t.damage_output(1, &[effect.clone(), base.clone()]).unwrap();
    assert!(
        states
            .element_render_state(effect.id)
            .unwrap()
            .needs_capture
    );
    assert!(covers(dirty.unwrap(), effect.bounds));
    assert!(!covers(dirty.unwrap(), rect(130, 80, 1, 1)));
    // If the bottom mapping changes, the entire old and new bounds need repair.
    let mut t = tracker(&[leaf.clone(), base.clone()]);
    let mut moved = base.clone();
    moved.bounds.loc.x += 8;
    let dirty = frame(&mut t, &[moved], 1);
    assert!(covers(&dirty, rect(0, 0, 152, 88)));
    // Multiple placements of the same ID retain their independent footprints.
    let mut other = leaf.clone();
    other.bounds.loc.x += 80;
    let mut t = tracker(&[leaf.clone(), other.clone(), base.clone()]);
    assert!(covers(
        &frame(&mut t, &[other.clone(), base.clone()], 1),
        leaf.bounds
    ));
    assert!(covers(
        &frame(&mut t, &[leaf.clone(), other, base], 1),
        leaf.bounds
    ));
}

#[test]
fn visible_stack_edits_repair_every_changed_pixel_across_ordered_subsets() {
    let mut layers = [
        Layer::new(rect(-2, 4, 26, 21)),
        Layer::new(rect(8, 8, 22, 18)),
        Layer::new(rect(20, 1, 12, 28)),
        Layer::new(rect(2, 1, 26, 14)),
    ];
    layers[1].alpha = 1.;
    layers[3].alpha = 1.;
    let mut t = tracker(&[]);
    let mut previous = [0u8; 32 * 32];
    fn subsets(prefix: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
        out.push(prefix.clone());
        for n in 0..4 {
            if !prefix.contains(&n) {
                prefix.push(n);
                subsets(prefix, out);
                prefix.pop();
            }
        }
    }
    let mut orders = Vec::new();
    subsets(&mut Vec::new(), &mut orders);
    assert_eq!(orders.len(), 65);
    for step in 0..130 {
        let order = &orders[(step * 37 + step / 65) % orders.len()];
        let stack: Vec<_> = order.iter().map(|&i| layers[i].clone()).collect();
        let dirty = frame(&mut t, &stack, 1);
        for (index, last) in previous.iter_mut().enumerate() {
            let pos = ((index % 32) as i32, (index / 32) as i32);
            let mut value = 0.;
            for &i in order.iter().rev() {
                if layers[i].bounds.contains(pos) {
                    let alpha = layers[i].alpha;
                    value = (1. - alpha) * value + alpha * (20. + 55. * i as f32);
                }
            }
            let pixel = value.round() as u8;
            if pixel != *last {
                assert!(
                    dirty.iter().any(|r| r.contains(pos)),
                    "missed {pos:?} in step {step}, stack {order:?}"
                );
            }
            *last = pixel;
        }
    }
}

#[test]
fn removing_a_translucent_copy_retires_only_its_visible_footprint() {
    let left = Layer::new(rect(8, 12, 28, 22));
    let mut right = left.clone();
    right.bounds.loc.x = 145;
    let both = [left.clone(), right.clone()];
    let mut t = tracker(&both);
    let clipped = rect(145, 12, 15, 22);
    assert_eq!(frame(&mut t, std::slice::from_ref(&left), 1), [clipped]);
    // A recycled target must still repair the retired copy even when this commit is quiet.
    assert_eq!(frame(&mut t, std::slice::from_ref(&left), 2), [clipped]);
    assert!(frame(&mut t, std::slice::from_ref(&left), 1).is_empty());
    let mut effect = Layer::new(rect(135, 8, 25, 45));
    effect.effect = true;
    let mut t = tracker(&[effect.clone(), left.clone(), right]);
    let (dirty, states) = t.damage_output(1, &[effect.clone(), left]).unwrap();
    assert!(covers(dirty.unwrap(), effect.bounds));
    assert!(
        states
            .element_render_state(effect.id)
            .unwrap()
            .needs_capture
    );
}

#[test]
fn each_placement_uses_its_own_last_presented_commit() {
    let left = Layer::new(rect(8, 10, 32, 24));
    let mut right = left.clone();
    right.bounds.loc.x = 96;
    let mut layers = [left, right];
    let mut t = tracker(&layers);
    layers[0].patch = rect(2, 1, 5, 3);
    layers[0].commit.increment();
    assert_eq!(frame(&mut t, &layers, 1), [rect(10, 11, 5, 3)]);
    assert!(frame(&mut t, &layers, 1).is_empty());
    layers[1].patch = rect(3, 5, 4, 2);
    layers[1].commit.increment();
    assert_eq!(frame(&mut t, &layers, 1), [rect(99, 15, 4, 2)]);
    layers[1].bounds.loc.x = 121;
    let moved = frame(&mut t, &layers, 1);
    assert!(covers(&moved, rect(96, 10, 32, 24)) && covers(&moved, layers[1].bounds));
    assert!(!covers(&moved, layers[0].bounds));
}

#[test]
fn a_copy_that_becomes_fully_covered_does_not_retire_its_peer() {
    let front = Layer::new(rect(96, 8, 32, 32));
    let left = Layer::new(rect(8, 8, 32, 32));
    let mut right = left.clone();
    right.bounds = front.bounds;
    let mut scene = [front, left, right];
    let mut t = tracker(&scene);
    scene[0].alpha = 1.;
    assert_eq!(frame(&mut t, &scene, 1), [scene[0].bounds]);
    assert!(frame(&mut t, &scene, 1).is_empty());
    scene[0].alpha = 0.75;
    let revealed = frame(&mut t, &scene, 1);
    assert!(covers(&revealed, scene[2].bounds));
    assert!(frame(&mut t, &scene, 1).is_empty());
}

#[test]
fn mixed_shared_slots_with_the_same_count_still_repair_a_departure() {
    let front = Layer::new(rect(0, 2, 6, 6));
    let a = Layer::new(rect(10, 2, 6, 6));
    let mut b = a.clone();
    b.bounds.loc.x = 30;
    let gap = Layer::new(rect(50, 2, 6, 6));
    let mut c = a.clone();
    c.bounds.loc.x = 70;
    let mut scene = [front, a, b, gap, c];
    let mut tracker = tracker(&scene);
    // The shared ID starts at slot one and appears on both sides of a distinct ID.
    scene[4].commit.increment();
    scene[4].patch = rect(1, 2, 1, 1);
    assert_eq!(frame(&mut tracker, &scene, 1), [rect(71, 4, 1, 1)]);
    scene[2] = Layer::new(rect(90, 2, 6, 6));
    let dirty = frame(&mut tracker, &scene, 1);
    assert!(covers(&dirty, rect(30, 2, 6, 6)));
    assert!(covers(&dirty, scene[2].bounds));
    assert!(!covers(&dirty, scene[1].bounds));
    // Move the last remaining copy into an adjacent slot to exercise a dense run
    // with a nonzero origin on the next content-only update.
    scene.swap(2, 4);
    frame(&mut tracker, &scene, 1);
    scene[2].commit.increment();
    scene[2].patch = rect(2, 1, 1, 1);
    assert_eq!(frame(&mut tracker, &scene, 1), [rect(72, 3, 1, 1)]);
}
