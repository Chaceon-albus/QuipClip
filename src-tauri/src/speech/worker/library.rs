//! What the transcribe worker does before it uses transcribe.cpp: it removes variables that change
//! the library, and it sends the messages of the library to stderr (ADR 085). On Windows, `dlls`
//! loads the library between these two steps (ADR 092).

use std::ffi::{c_char, c_void, CStr};
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};

use transcribe_cpp_sys::transcribe_log_level;

/// Debugging variables of transcribe.cpp 0.6.0 and of its ggml that change what a recognition
/// does. A user can set one for another tool, and it must not reach an export:
///
/// - `TRANSCRIBE_DUMP_DIR` makes transcribe.cpp dump tensors. The Silero VAD then keeps the
///   tensors of each frame until its stream ends, about 555 MiB more for a recording of 48
///   minutes, and Fun-ASR-Nano writes files for each segment and builds a larger prefill graph.
/// - `GGML_SCHED_DEBUG_REALLOC` makes the scheduler of ggml abort when it allocates a graph again
///   (`GGML_ABORT`).
/// - `GGML_METAL_CAPTURE_COMPUTE` makes the Metal backend capture a graph to
///   `/tmp/perf-metal-<pid>.gputrace`. The library on Windows has no Metal backend, so nothing
///   reads the variable there.
/// - `GGML_BACKEND_PATH` names a DLL that ggml loads after its own modules. On Windows, the worker
///   takes each module from the folder `speech` only (ADR 092). On macOS, the library has no
///   modules, so nothing reads the variable there.
///
/// `GGML_VK_VISIBLE_DEVICES` is not in this list. With the value `none` it keeps the worker away
/// from a Vulkan driver that stops it, and QuipClip has no option that does the same (ADR 092).
const DEBUG_VARIABLES: [&str; 4] = [
    "TRANSCRIBE_DUMP_DIR",
    "GGML_SCHED_DEBUG_REALLOC",
    "GGML_METAL_CAPTURE_COMPUTE",
    "GGML_BACKEND_PATH",
];

/// Removes [`DEBUG_VARIABLES`] from the environment of the worker.
pub(super) fn remove_debug_variables() {
    // A removal is sound only when no other thread writes the environment at the same time, and no
    // other thread reads it through anything but `std::env`, such as `getenv` in C or C++. `run`
    // calls this first, from `main`, while the worker has one thread: the runtime of Rust starts no
    // thread before `main`, and transcribe.cpp and ggml start their threads, and read these
    // variables, only when the worker loads the library or loads or runs a model, after this call.
    for variable in DEBUG_VARIABLES {
        remove_variable(variable);
    }
}

#[cfg(target_os = "macos")]
fn remove_variable(name: &str) {
    std::env::remove_var(name);
}

/// Removes the variable from the environment of the process and from the copy of the C runtime.
///
/// `std::env::remove_var` changes only the environment of the process. The library reads its
/// variables with `getenv`, from the copy that the C runtime made when the process started, so it
/// would still find the variable. `_putenv_s` with an empty value removes it from both. The DLLs
/// share the C runtime of the executable (`cmake/windows-msvc.cmake`), and so its copy.
#[cfg(windows)]
fn remove_variable(name: &str) {
    use std::ffi::{c_int, CString};
    extern "C" {
        fn _putenv_s(name: *const c_char, value: *const c_char) -> c_int;
    }
    let c_name = CString::new(name).expect("the name of a variable has no NUL");
    // SAFETY: both arguments are NUL-terminated strings that live through the call.
    let error = unsafe { _putenv_s(c_name.as_ptr(), c"".as_ptr()) };
    if error != 0 {
        super::failure::diagnostic(format_args!(
            "the variable {name} cannot be removed: error {error} of the C runtime"
        ));
    }
}

/// Sends the messages of transcribe.cpp and of ggml to stderr, without the debug messages.
///
/// With no sink, transcribe.cpp writes each of its messages to stderr, warnings included, and
/// ggml writes each of its messages to stderr, debug messages included. A few messages of
/// transcribe.cpp go only to a sink: a debug message for each backend that its mask excludes,
/// and an information message that lists the devices after the scan of the backends. The parent
/// keeps only the last 64 KiB of stderr, so the sink keeps the errors, the warnings and the
/// information, and drops the debug messages and the fragments that continue them.
pub(super) fn install_log_sink() {
    // SAFETY: transcribe.cpp supports one call at the start of the process, before a model
    // exists and before another thread uses the library. On macOS, `run` calls this from `main`,
    // before the worker loads a model. On Windows, `dlls::load` calls it one time, right after the
    // library is in the process, and each other use of the library comes after `dlls::load`.
    unsafe { transcribe_cpp_sys::transcribe_log_set(Some(log_to_stderr), std::ptr::null_mut()) };
}

/// Whether the sink dropped the last message, so that it also drops the fragments that continue
/// it.
static DROPPING: AtomicBool = AtomicBool::new(false);

extern "C" fn log_to_stderr(
    level: transcribe_log_level,
    message: *const c_char,
    _userdata: *mut c_void,
) {
    let dropped = match level {
        transcribe_log_level::TRANSCRIBE_LOG_LEVEL_CONT => DROPPING.load(Ordering::Relaxed),
        transcribe_log_level::TRANSCRIBE_LOG_LEVEL_DEBUG
        | transcribe_log_level::TRANSCRIBE_LOG_LEVEL_NONE => true,
        _ => false,
    };
    DROPPING.store(dropped, Ordering::Relaxed);
    if dropped || message.is_null() {
        return;
    }
    // SAFETY: transcribe.cpp passes a NUL-terminated string that stays valid during the call,
    // and the check above excludes a null pointer.
    let text = unsafe { CStr::from_ptr(message) }.to_bytes();
    let mut stderr = io::stderr().lock();
    let _ = stderr.write_all(text);
    let _ = stderr.write_all(b"\n");
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::ffi::CString;

    extern "C" {
        fn getenv(name: *const c_char) -> *const c_char;
        fn _putenv_s(name: *const c_char, value: *const c_char) -> std::ffi::c_int;
    }

    /// What `getenv` of the C runtime finds, as the library does.
    fn c_runtime_has(name: &str) -> bool {
        let name = CString::new(name).expect("no NUL");
        // SAFETY: the name is a NUL-terminated string. The result is only compared with null.
        !unsafe { getenv(name.as_ptr()) }.is_null()
    }

    #[test]
    fn a_removed_variable_is_gone_for_rust_and_for_the_c_runtime() {
        // No other code reads this name, so the test does not disturb the tests that run at the
        // same time.
        const NAME: &str = "QUIPCLIP_TEST_REMOVED_VARIABLE";
        let c_name = CString::new(NAME).expect("no NUL");
        // SAFETY: both arguments are NUL-terminated strings.
        assert_eq!(unsafe { _putenv_s(c_name.as_ptr(), c"1".as_ptr()) }, 0);
        assert!(c_runtime_has(NAME));
        assert_eq!(std::env::var(NAME).as_deref(), Ok("1"));

        // The removal of Rust leaves the copy of the C runtime.
        std::env::remove_var(NAME);
        assert!(c_runtime_has(NAME));

        remove_variable(NAME);
        assert!(!c_runtime_has(NAME));
        assert!(std::env::var_os(NAME).is_none());
    }
}
