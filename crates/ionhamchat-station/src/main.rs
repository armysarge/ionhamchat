//! An IonHamChat station without a window, for a Raspberry Pi or another Linux
//! computer: the same station as the desktop app's, set up and used from
//! another device (crates/mc-remote). The same program is the service and the
//! commands that talk to it from a terminal.

#[cfg(target_os = "linux")]
mod control;
#[cfg(target_os = "linux")]
mod service;
#[cfg(target_os = "linux")]
mod terminal;

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("ionhamchat-station: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let done = match args[..] {
        ["run"] => runtime.block_on(service::run()),
        _ => runtime.block_on(terminal::run(&args)),
    };
    // A question waiting on the terminal does not keep the program.
    runtime.shutdown_background();
    match done {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ionhamchat-station: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("ionhamchat-station runs on Linux. On this computer, use the IonHamChat app.");
    std::process::ExitCode::FAILURE
}
