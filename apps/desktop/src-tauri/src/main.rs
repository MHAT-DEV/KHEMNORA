#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // The same executable doubles as the detached update supervisor when it is
    // copied to the recovery area and started with a supervisor argument.
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if let Some(code) = khemnora_supervisor::entrypoint::run_if_supervisor(&args) {
        std::process::exit(code);
    }
    khemnora_desktop_lib::run()
}
