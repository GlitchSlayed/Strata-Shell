//! Release frame callbacks at the KMS flip, even while GLES is busy with the next scene.
use super::{Done, Error, Render, RenderMessage, Request, mpsc};
use crate::{
    kms::native::{PageFlip, Preparation},
    presentation::Graphics,
};
use smithay::reexports::calloop::channel::Sender;
use std::{
    io,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

pub(super) struct Presenter {
    jobs: Option<mpsc::Sender<(PageFlip, Done)>>,
    completed: mpsc::Receiver<io::Result<PageFlip>>,
    thread: Option<thread::JoinHandle<()>>,
    preparation: Option<Arc<Preparation>>,
    busy: bool,
}

impl Presenter {
    fn new(feedback: Sender<Result<Done, String>>, trace: bool) -> io::Result<Self> {
        let (jobs, incoming) = mpsc::channel::<(PageFlip, Done)>();
        let (finished, completed) = mpsc::channel();
        let preparation = trace.then(|| Arc::new(Preparation::default()));
        let measuring = preparation.clone();
        let thread = thread::Builder::new()
            .name("strata-kms-flip".into())
            .spawn(move || {
                while let Ok((mut flip, mut done)) = incoming.recv() {
                    match flip.wait(measuring.as_deref()) {
                        Ok(wait) => {
                            done.cost.flip_wait = wait;
                            // Dispatch must receive completions in snapshot order. Make
                            // feedback available before returning the retired slot.
                            let _ = feedback.send(Ok(done));
                            if finished.send(Ok(flip)).is_err() {
                                break;
                            }
                        }
                        Err(error) => {
                            let _ = feedback.send(Err(error.to_string()));
                            let _ = finished.send(Err(error));
                            break;
                        }
                    }
                }
            })?;
        Ok(Self {
            jobs: Some(jobs),
            completed,
            thread: Some(thread),
            preparation,
            busy: false,
        })
    }
}

impl Drop for Presenter {
    fn drop(&mut self) {
        self.jobs.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Render {
    pub(super) fn dispatch(
        &mut self,
        frame: Request,
        start: Instant,
        queued_at: Option<Instant>,
        inbox: &mpsc::Receiver<RenderMessage>,
        queued: &mut Option<RenderMessage>,
    ) -> Result<(), Error> {
        self.previous_wait = Duration::ZERO;
        if let Some(Some(presenter)) = self.presenter.get()
            && presenter.busy
            && let Some(span) = &presenter.preparation
        {
            span.begin();
        }
        let mut rendered = self.draw(frame, super::FrameOrigin::Dispatch { queued_at, started: start })?;
        // A skipped second frame must still follow the first one's feedback.
        self.finish_waiting()?;
        rendered.cost.work = start.elapsed()
            .saturating_sub(self.previous_wait)
            .saturating_sub(rendered.cost.flip_wait);
        if let Graphics::Kms(native) = &mut self.backend
            && native.pending_flip()
        {
            *queued = inbox.try_recv().ok();
            if matches!(queued, Some(RenderMessage::Frame(next, _)) if next.can_overlap())
                && native.can_look_ahead()?
            {
                self.presenter.get_or_init(|| {
                    Presenter::new(self.feedback.clone(), native.trace_preparation())
                        .inspect_err(|e| eprintln!("Using synchronous KMS presentation: {e}"))
                        .ok()
                });
                if let Some(Some(presenter)) = self.presenter.get_mut() {
                    if let Some(span) = &presenter.preparation {
                        span.reset();
                    }
                    let flip = native.take_flip().expect("pending native flip");
                    match presenter.jobs.as_ref().unwrap().send((flip, rendered)) {
                        Ok(()) => {
                            presenter.busy = true;
                            return Ok(());
                        }
                        Err(mpsc::SendError((mut flip, mut done))) => {
                            done.cost.flip_wait = flip.wait(None)?;
                            native.retire(flip);
                            self.feedback
                                .send(Ok(done))
                                .map_err(|_| "Presentation feedback disconnected")?;
                            *self.presenter.get_mut().unwrap() = None;
                            return Ok(());
                        }
                    }
                }
            }
            rendered.cost.flip_wait = native.finish_flip()?;
        }
        self.feedback
            .send(Ok(rendered))
            .map_err(|_| "Presentation feedback disconnected".into())
    }

    pub(super) fn finish_waiting(&mut self) -> Result<(), Error> {
        if let Some(Some(presenter)) = self.presenter.get_mut()
            && presenter.busy
        {
            if let Some(span) = &presenter.preparation {
                span.end();
            }
            let start = Instant::now();
            presenter.busy = false;
            let flip = presenter.completed.recv()??;
            let Graphics::Kms(native) = &mut self.backend else {
                unreachable!("native KMS waiter")
            };
            native.retire(flip);
            self.previous_wait += start.elapsed();
        }
        Ok(())
    }
}
