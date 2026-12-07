//! Time the same desktop-entry discovery routine used by the shell's background worker.
#[path = "../src/applications.rs"]
mod applications;
use std::io;
use std::time::{Duration, Instant};
use strata_shell::session_data;

fn cpu_time() -> io::Result<Duration> {
    let mut stamp = std::mem::MaybeUninit::uninit();
    // CLOCK_THREAD_CPUTIME_ID measures this caller, excluding time spent descheduled.
    if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, stamp.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let stamp = unsafe { stamp.assume_init() };
    Ok(Duration::new(stamp.tv_sec as u64, stamp.tv_nsec as u32))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1).peekable();
    let cold = args.next_if(|arg| arg == "--cold").is_some();
    let count: usize = args.next().as_deref().unwrap_or("25").parse()?;
    let dump = args.next();
    if count == 0 || args.next().is_some() {
        return Err("usage: profile-app-catalog [--cold] [positive-scan-count [catalog-dump-path]]".into());
    }
    let mut discovery = applications::Discovery::default();
    let baseline = discovery.refresh(&mut |_| {}).expect("initial catalog");
    if let Some(path) = dump {
        std::fs::write(path, format!("{baseline:#?}\n"))?;
    }
    println!("scan,applications,directories,cpu_us,elapsed_us");
    for scan in 1..=count {
        let mut directories = 0;
        let start = Instant::now();
        let cpu = cpu_time()?;
        let mut fresh = applications::Discovery::default();
        let scanner = if cold { &mut fresh } else { &mut discovery };
        let update = scanner.refresh(&mut |_| directories += 1);
        let used = cpu_time()?.saturating_sub(cpu);
        let elapsed = start.elapsed();
        if (cold && update.as_ref() != Some(&baseline)) || (!cold && update.is_some()) {
            return Err(format!("catalogue contents changed during scan {scan}").into());
        }
        println!(
            "{scan},{},{directories},{},{}",
            baseline.len(),
            used.as_micros(),
            elapsed.as_micros()
        );
    }
    Ok(())
}
