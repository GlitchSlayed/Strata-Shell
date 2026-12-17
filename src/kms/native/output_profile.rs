//! Exercise independent native presentation workers on active connectors.
use super::{Connector, Error, Graphics};
use crate::output_damage::Region;
use serde_json::{Value, json};
use smithay::{
    backend::renderer::{Frame, Renderer},
    utils::Transform,
};
use std::{
    ffi::OsString,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

pub(crate) fn run(mut args: impl Iterator<Item = OsString>) -> Result<(), Error> {
    let card = args.next().ok_or("Expected a DRM card path")?;
    let mut frames: u32 = 60;
    let mut groups = Vec::new();
    while let Some(arg) = args.next() {
        if arg == "--frames" {
            frames = args
                .next()
                .and_then(|n| n.to_str()?.parse().ok())
                .filter(|&n| n > 0)
                .ok_or("--frames requires a positive frame count")?;
        } else if arg != "--allow-software-rendering" {
            let name = arg.into_string().map_err(|_| "Invalid connector name")?;
            if name.is_empty() || name.starts_with('-') {
                return Err(format!("Unexpected argument {name}").into());
            }
            groups.push(vec![name]);
        }
    }
    if groups.len() < 2 {
        return Err("Choose at least two independent active connectors".into());
    }
    crate::output_session::handle_shutdown_signals()?;
    let cancelled = AtomicBool::new(false);
    let outputs = Connector::open_groups(Path::new(&card), &groups)?;
    let reports = thread::scope(|scope| -> Result<Vec<Value>, Error> {
        let mut workers = Vec::new();
        for (index, output) in outputs.into_iter().enumerate() {
            let cancelled = &cancelled;
            workers.push(
                thread::Builder::new()
                    .name(format!("strata-output-{index}"))
                    .spawn_scoped(scope, move || {
                        profile(output, index, frames, cancelled).map_err(|e| {
                            cancelled.store(true, Ordering::Relaxed);
                            e.to_string()
                        })
                    })
                    .inspect_err(|_| cancelled.store(true, Ordering::Relaxed))?,
            );
        }
        workers
            .into_iter()
            .map(|worker| {
                worker
                    .join()
                    .map_err(|_| "Native output worker panicked")?
                    .map_err(Into::into)
            })
            .filter_map(Result::transpose)
            .collect()
    })?;
    if crate::output_session::shutdown_requested() {
        return Err("Output profile interrupted".into());
    }
    println!("{}", serde_json::to_string_pretty(&reports)?);
    Ok(())
}

fn profile(
    output: Arc<Connector>,
    index: usize,
    frames: u32,
    cancelled: &AtomicBool,
) -> Result<Option<Value>, Error> {
    let mut gpu = Graphics::new(output.clone())?;
    let size = gpu.size();
    let whole = Region::from_size(size);
    let marker = Region::from_size((size.w.min(48), size.h.min(32)).into());
    // Different backgrounds expose cross-output buffer reuse. Only the marker changes.
    let color = [
        ((index * 71 + 37) % 256) as u8,
        ((index * 41 + 83) % 256) as u8,
        151,
    ];
    let background = [
        color[0] as f32 / 255.,
        color[1] as f32 / 255.,
        color[2] as f32 / 255.,
        1.,
    ];
    let mut first = None;
    let mut last = None;
    for i in 0..frames {
        if cancelled.load(Ordering::Relaxed) || crate::output_session::shutdown_requested() {
            return Ok(None);
        }
        let dirty = if i == 0 { whole } else { marker };
        {
            let (renderer, mut target) = gpu.bind()?;
            let mut frame = renderer.render(&mut target, size, Transform::Flipped180)?;
            if i == 0 {
                frame.clear(background.into(), &[whole])?;
            }
            let value = if i % 2 == 0 { 1. } else { 0. };
            frame.clear([value, value, value, 1.].into(), &[marker])?;
            drop(frame.finish()?);
        }
        gpu.submit(&[dirty], true, None)?;
        let mut flip = gpu.take_flip().ok_or("Missing native presentation")?;
        flip.wait(None)?;
        let event = flip
            .events
            .primary
            .as_ref()
            .ok_or("Missing primary flip event")?;
        let stamp = (event.frame, event.duration);
        if last.is_some_and(|(sequence, time)| {
            !(1..=i32::MAX as u32).contains(&stamp.0.wrapping_sub(sequence)) || stamp.1 <= time
        }) {
            return Err("Non-advancing KMS flip".into());
        }
        first.get_or_insert(stamp);
        last = Some(stamp);
        gpu.retire(flip);
    }
    let (first_seq, first_time) = first.unwrap();
    let (last_seq, last_time) = last.unwrap();
    Ok(Some(
        json!({"connector":output.name,"crtc":u32::from(output.heads[0].crtc),
        "size":[size.w,size.h],"refresh_millihz":output.mode.refresh,"frames":frames,
        "background_rgb":color,"first_sequence":first_seq,"last_sequence":last_seq,
        "first_event_us":first_time.as_micros() as u64,"last_event_us":last_time.as_micros() as u64}),
    ))
}
