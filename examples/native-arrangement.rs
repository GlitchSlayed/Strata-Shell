//! Inspect or edit the current native monitor arrangement through the Settings backend.
use strata_shell::native_display::monitors::Session;

fn session() -> Result<Session, String> {
    Session::load()?.ok_or_else(|| "Connect to a native Strata session with WAYLAND_DISPLAY".into())
}

fn main() -> Result<(), String> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let mut current = session()?;
    match args.as_slice() {
        [] => {}
        [cmd,monitor,w,h,rate] if cmd=="preview"=>{
            use std::io::Write;
            let index=current.heads.iter().position(|h|h.connectors.contains(monitor)).ok_or("Unknown monitor")?;
            let requested=strata_shell::native_display::mode::Mode{width:w.parse().map_err(|_|"Invalid width")?,
                height:h.parse().map_err(|_|"Invalid height")?,refresh_mhz:rate.parse().map_err(|_|"Invalid refresh rate")?};
            let trial=current.preview(index,requested)?;
            println!("Preview active. Enter keep or revert.");
            std::io::stdout().flush().map_err(|e|e.to_string())?;
            let mut response=String::new();
            std::io::stdin().read_line(&mut response).map_err(|e|e.to_string())?;
            trial.finish(response.trim()=="keep")?;
            return Ok(());
        }
        [monitor, x, y] => {
            let i = current
                .heads
                .iter()
                .position(|h| h.connectors.contains(monitor))
                .ok_or("Unknown monitor")?;
            let mut positions: Vec<_> = current.heads.iter().map(|h| h.origin).collect();
            positions[i] = [
                x.parse().map_err(|_| "Invalid X coordinate")?,
                y.parse().map_err(|_| "Invalid Y coordinate")?,
            ];
            current.apply(&positions)?;
            current = session()?;
        }
        _ => return Err("Usage: native-arrangement [CONNECTOR X Y | preview CONNECTOR WIDTH HEIGHT REFRESH_MHZ]".into()),
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&current.heads).map_err(|e| e.to_string())?
    );
    Ok(())
}
