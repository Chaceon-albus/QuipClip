// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use quipclip_lib::speech::worker;

fn main() {
    // The transcribe worker (ADR 085) is this executable with a first argument of its own. The
    // check comes before Tauri starts, so the worker builds no window and runs nothing of the
    // application. `process::exit` skips the destructors of the Rust stack (it still runs the
    // exit handlers of the C runtime, which hold the C++ destructors of the libraries), so the
    // worker returns only after it has freed the models and flushed its last line. On Windows it
    // does not free a model on a GPU that it left (ADR 092).
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|first| first == worker::ARGUMENT) {
        std::process::exit(worker::run(args));
    }
    quipclip_lib::run()
}
