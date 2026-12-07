//! Damage for changes in visible stacking order.
use super::{
    Element, ElementState, OutputDamageTracker, RenderElementPresentationState, RenderElementStates,
    RendererState,
};
use crate::{
    backend::renderer::utils::CommitCounter,
    utils::{Physical, Rectangle, Scale},
};

type Rect = Rectangle<i32, Physical>;

pub(super) fn append_content_damage(
    damage: &mut Vec<Rect>,
    element: &impl Element,
    commit: CommitCounter,
    scale: Scale<f64>,
    bounds: Rect,
    output: Rect,
) {
    damage.extend(
        element
            .damage_since(scale, Some(commit))
            .into_iter()
            .filter_map(|mut r| {
                r.loc += bounds.loc;
                r.intersection(output)
            }),
    );
}

impl ElementState {
    /// A single instance with the same mapping can be identified across the swap.
    fn commit_at(&self, element: &impl Element, slot: usize, scale: Scale<f64>) -> Option<CommitCounter> {
        let [old] = self.last_instances.as_slice() else {
            return None;
        };
        if old.last_z_index != slot || old.last_is_framebuffer_effect || element.is_framebuffer_effect() {
            return None;
        }
        old.matches(
            element.src(),
            element.geometry(scale),
            element.transform(),
            element.alpha(),
            slot,
            false,
        )
        .then_some(old.last_commit)
    }
}

impl RendererState {
    /// Recover the two damage histories only when their previous visible slots are exactly reversed.
    pub(super) fn swapped_neighbor<'a, E: Element>(
        &self,
        visible: &[&'a E],
        lower: &E,
        lower_state: Option<&ElementState>,
        scale: Scale<f64>,
    ) -> Option<(&'a E, CommitCounter, CommitCounter)> {
        let upper = *visible.last()?;
        let lower_commit = lower_state?.commit_at(lower, visible.len() - 1, scale)?;
        let upper_commit = self
            .elements
            .get(upper.id())?
            .commit_at(upper, visible.len(), scale)?;
        Some((upper, upper_commit, lower_commit))
    }
}

impl OutputDamageTracker {
    pub(super) fn damage_departed_placements<E: Element>(
        &mut self,
        render_elements: &[&E],
        element_render_states: &RenderElementStates,
        output_scale: Scale<f64>,
        output_geo: Rect,
    ) -> bool {
        let mut force_effect_redraw = false;
        for (id, state) in &self.last_state.elements {
            let gone = element_render_states
                .states
                .get(id)
                .is_none_or(|s| s.presentation_state == RenderElementPresentationState::Skipped);
            if !gone && state.last_instances.len() == 1 {
                continue;
            }
            for old in &state.last_instances {
                // One ID can survive while an old placement disappears or moves.
                if !gone
                    && render_elements
                        .get(old.last_z_index)
                        .is_some_and(|e| e.id() == id && e.geometry(output_scale) == old.last_geometry)
                {
                    continue;
                }
                self.damage.extend(old.last_geometry.intersection(output_geo));
                force_effect_redraw = true;
            }
        }
        force_effect_redraw
    }

    /// An insertion or removal changes the numeric slots of layers behind it.
    /// A common suffix remains behind all edits and needs only its own content damage.
    pub(super) fn damage_shifted_suffix<E: Element>(
        &mut self,
        visible: &[&E],
        scale: Scale<f64>,
        output: Rect,
    ) {
        let previous = &self.last_state.elements;
        if visible.len() == previous.len() || previous.values().any(|state| state.last_instances.len() != 1) {
            return;
        }

        // Use the applied slots. A disjoint swap can have updated those without a presentation.
        let count = visible
            .iter()
            .rev()
            .zip((0..previous.len()).rev())
            .take_while(|(element, old_slot)| {
                previous
                    .get(element.id())
                    .and_then(|state| state.commit_at(**element, *old_slot, scale))
                    .is_some()
            })
            .count();
        if count == 0 {
            return;
        }

        let first = visible.len() - count;
        self.damage.truncate(self.element_damage_index[first]);
        for (index, &element) in visible[first..].iter().enumerate() {
            self.element_damage_index[first + index] = self.damage.len();
            let commit = previous[element.id()].last_instances[0].last_commit;
            append_content_damage(
                &mut self.damage,
                element,
                commit,
                scale,
                element.geometry(scale),
                output,
            );
        }
    }
}
