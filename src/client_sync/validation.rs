//! Bounded handoff of protocol import requests to the context that validates them.
use crate::Smallvil;
use smithay::reexports::calloop::LoopSignal;
use smithay::{backend::allocator::dmabuf::Dmabuf, wayland::dmabuf::ImportNotifier};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

pub struct Import {
    pub buffer: Dmabuf,
    notify: Option<ImportNotifier>,
    pending: Arc<AtomicUsize>,
    dispatch: LoopSignal,
}

impl Import {
    pub fn finish(mut self, valid: bool) {
        if valid {
            let _ = self.notify.take().unwrap().successful::<Smallvil>();
        }
        // Drop rejects unsuccessful imports and returns the queue slot.
    }
}

impl Drop for Import {
    fn drop(&mut self) {
        if let Some(notify) = self.notify.take() {
            notify.failed();
        }
        self.pending.fetch_sub(1, Ordering::Relaxed);
        self.dispatch.wakeup();
    }
}

pub(super) struct Validator {
    submit: Box<dyn Fn(Import)>,
    pending: Arc<AtomicUsize>,
    dispatch: LoopSignal,
}
impl Validator {
    pub fn new(submit: impl Fn(Import) + 'static, dispatch: LoopSignal) -> Self {
        Self {
            submit: Box::new(submit),
            pending: Arc::default(),
            dispatch,
        }
    }
    pub fn validate(&self, buffer: Dmabuf, notify: ImportNotifier) {
        // Dispatch is the only producer. The renderer can only return slots.
        if self.pending.load(Ordering::Relaxed) >= 128 {
            notify.failed();
            return;
        }
        self.pending.fetch_add(1, Ordering::Relaxed);
        (self.submit)(Import {
            buffer,
            notify: Some(notify),
            pending: self.pending.clone(),
            dispatch: self.dispatch.clone(),
        });
    }
}
