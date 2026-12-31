// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use quipclip_lib::mcp::bridge;
use quipclip_lib::speech::worker;

fn main() {
    // The transcribe worker (ADR 085) is this executable with a first argument of its own. The
    // check comes before Tauri starts, so the worker builds no window and runs nothing of the
    // application. `process::exit` skips the destructors of the Rust stack (it still runs the
    // exit handlers of the C runtime, which hold the C++ destructors of the libraries), so the
    // worker returns only after it has freed the models and flushed its last line. On Windows it
    // does not free a model on a GPU that it left (ADR 092).
    let mut args = std::env::args_os().skip(1);
    let first = args.next().unwrap_or_default();
    if first == worker::ARGUMENT {
        std::process::exit(worker::run(args));
    }
    // The MCP bridge is this executable too, for an AI client that starts it. Its standard output
    // carries the protocol alone. `process::exit` also ends a thread that still reads the standard
    // input.
    if first == bridge::ARGUMENT {
        std::process::exit(bridge::run());
    }
    quipclip_lib::run()
}
