//! Dispatch-owned entities with pull subscriptions. Dropping an observer needs no
//! callback into its source. A single preparation sees the union of changes.
use std::cell::Cell;
use std::marker::PhantomData;
use std::rc::{Rc, Weak};

bitflags::bitflags! {
    #[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
    pub(crate) struct Dirty: u8 {
        const LAYOUT = 1;
        const TRANSFORM = 2;
        const PAINT = 4;
        const ACCESSIBILITY = 8;
    }
}

#[derive(Default)]
pub(crate) struct Update(Dirty);

impl Update {
    pub(crate) fn invalidate(&mut self, changes: Dirty) {
        self.0 |= changes;
    }
}

#[derive(Clone, Copy)]
struct Versions {
    generation: u64,
    aspects: [u64; 4],
}

pub(crate) struct Entity<T> {
    value: T,
    versions: Rc<Cell<Versions>>,
}

/// A weak handle to one generation, never to a replacement in the same slot.
pub(crate) struct Subscription<T> {
    source: Weak<Cell<Versions>>,
    generation: u64,
    seen: [u64; 4],
    mask: Dirty,
    kind: PhantomData<fn(T) -> T>,
}

impl<T> Entity<T> {
    pub(crate) fn new(value: T) -> Self {
        Self {
            value,
            versions: Rc::new(Cell::new(Versions {
                generation: 1,
                aspects: [1; 4],
            })),
        }
    }

    pub(crate) fn read(&self) -> &T {
        &self.value
    }

    pub(crate) fn subscribe(&self, mask: Dirty) -> Subscription<T> {
        Subscription {
            source: Rc::downgrade(&self.versions),
            generation: self.versions.get().generation,
            seen: [0; 4],
            mask,
            kind: PhantomData,
        }
    }

    /// Reusing a slot retires its previous observers, even if the value is equal.
    pub(crate) fn replace(&mut self, value: T) {
        let generation = self.versions.get().generation;
        if let Some(next) = generation.checked_add(1) {
            self.versions.set(Versions {
                generation: next,
                aspects: [1; 4],
            });
            self.value = value;
        } else {
            *self = Self::new(value);
        }
    }

    pub(crate) fn update(&mut self, edit: impl FnOnce(&mut T, &mut Update)) {
        let mut cx = Update::default();
        edit(&mut self.value, &mut cx);
        if !cx.0.is_empty() {
            let mut versions = self.versions.get();
            for change in cx.0.iter() {
                let revision = &mut versions.aspects[change.bits().trailing_zeros() as usize];
                *revision = revision.wrapping_add(1);
            }
            self.versions.set(versions);
        }
    }
}

impl<T> Subscription<T> {
    /// None means the owner has retired; Some(empty) means it is unchanged.
    pub(crate) fn take(&mut self) -> Option<Dirty> {
        let versions = self.source.upgrade()?.get();
        if self.generation != versions.generation {
            return None;
        }
        let mut dirty = Dirty::empty();
        for (i, (seen, current)) in self.seen.iter_mut().zip(versions.aspects).enumerate() {
            if *seen != current {
                *seen = current;
                dirty |= Dirty::from_bits_retain(1 << i);
            }
        }
        Some(dirty & self.mask)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesced_changes_are_independent_for_each_observer() {
        let mut field = Entity::new(0);
        let mut paint = field.subscribe(Dirty::PAINT | Dirty::TRANSFORM);
        let mut all = field.subscribe(Dirty::all());
        assert_eq!(paint.take(), Some(Dirty::PAINT | Dirty::TRANSFORM));
        assert_eq!(all.take(), Some(Dirty::all()));
        field.update(|n, cx| {
            *n = 1;
            cx.invalidate(Dirty::ACCESSIBILITY);
        });
        assert_eq!(paint.take(), Some(Dirty::empty()));
        for _ in 0..8 {
            field.update(|n, cx| {
                *n += 1;
                cx.invalidate(Dirty::PAINT);
                cx.invalidate(Dirty::PAINT);
            });
        }
        assert_eq!(*field.read(), 9);
        assert_eq!(all.take(), Some(Dirty::PAINT | Dirty::ACCESSIBILITY));
        assert_eq!(paint.take(), Some(Dirty::PAINT));
        assert_eq!(paint.take(), Some(Dirty::empty()));
    }

    #[test]
    fn stale_subscriptions_cannot_follow_replacement_or_keep_owners_alive() {
        let mut field = Entity::new("window");
        let mut old = field.subscribe(Dirty::all());
        field.replace("window");
        let mut next = field.subscribe(Dirty::all());
        assert_eq!(old.take(), None);
        assert_eq!(next.take(), Some(Dirty::all()));
        drop(field);
        assert_eq!(next.take(), None);
    }
}
