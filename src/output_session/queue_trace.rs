//! Optional per-completion timings used by the adaptive queue.
use crate::output_timing::{CallbackClock, FrameCost};
use smithay::output::Mode;
use std::{
    fs::File,
    io::{self, Write},
};

pub(super) struct Trace {
    file: File,
    output: String,
    row: String,
}

impl Trace {
    pub fn open(output: &str, index: usize) -> Option<Self> {
        let path = crate::profiling::output_path("STRATA_PROFILE_OUTPUT_QUEUE", index)?;
        let create = || -> io::Result<Self> {
            let mut file = File::create_new(path)?;
            writeln!(
                file,
                "completed_us,output,width,height,refresh_mhz,work_ns,flip_wait_ns,dynamic,capacity,pending,callback_clock"
            )?;
            Ok(Self {
                file,
                output: output.to_owned(),
                row: String::new(),
            })
        };
        create()
            .inspect_err(|error| eprintln!("Could not start output queue trace: {error}"))
            .ok()
    }

    pub fn record(
        &mut self,
        mode: Mode,
        cost: FrameCost,
        dynamic: bool,
        limit: usize,
        pending: usize,
        clock: CallbackClock,
    ) -> io::Result<()> {
        use std::fmt::Write as _;
        self.row.clear();
        writeln!(
            self.row,
            "{},{},{},{},{},{},{},{},{},{},{}",
            smithay::utils::Clock::<smithay::utils::Monotonic>::new()
                .now()
                .as_micros(),
            self.output,
            mode.size.w,
            mode.size.h,
            mode.refresh,
            cost.work.as_nanos(),
            cost.flip_wait.as_nanos(),
            u8::from(dynamic),
            limit,
            pending,
            match clock {
                CallbackClock::Timer => "timer",
                CallbackClock::PageFlip => "page_flip",
            }
        )
        .unwrap();
        self.file.write_all(self.row.as_bytes())
    }
}
