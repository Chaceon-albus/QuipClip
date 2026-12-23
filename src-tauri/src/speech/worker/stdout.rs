//! The setup of stdout in the transcribe worker (ADR 085, ADR 092).
//!
//! Only the lines of the protocol may go to stdout. So, before anything else writes, the worker
//! gives the protocol a copy of its stdout and then points stdout at stderr:
//!
//! - On macOS, the copy is a copy of descriptor 1, and descriptor 1 then refers to stderr.
//! - On Windows, stdout has two names: the standard handle of Win32, which Rust uses, and
//!   descriptor 1 of the C runtime, which transcribe.cpp and ggml use. The copy is a duplicate of
//!   the standard handle, and both names then refer to stderr. The executable and the DLLs of the
//!   library share one C runtime (`cmake/windows-msvc.cmake`), so descriptor 1 is the same one in
//!   each of them.

use std::fs::File;
use std::io;

/// The stdout of the process after [`set_up_stdout`].
pub(super) enum StdoutSetup<P> {
    /// The protocol has a stdout of its own, and descriptor 1 goes to stderr.
    Ready(P),
    /// Stdout cannot be copied. Descriptor 1 still goes to stdout, and nothing protects it.
    NotCopied(io::Error),
    /// The protocol has a copy of stdout, but descriptor 1 can still go to stdout too.
    NotRedirected(P, io::Error),
}

/// Gives the protocol a stdout of its own with `copy`, and then points descriptor 1 at stderr with
/// `redirect`. The two steps are arguments so that the tests can make them fail.
pub(super) fn set_up_stdout<P>(
    copy: impl FnOnce() -> io::Result<P>,
    redirect: impl FnOnce() -> io::Result<()>,
) -> StdoutSetup<P> {
    let protocol = match copy() {
        Ok(protocol) => protocol,
        Err(error) => return StdoutSetup::NotCopied(error),
    };
    match redirect() {
        Ok(()) => StdoutSetup::Ready(protocol),
        Err(error) => StdoutSetup::NotRedirected(protocol, error),
    }
}

/// The first step of the setup of stdout: a copy of descriptor 1 for the protocol.
///
/// transcribe.cpp and ggml write their messages to stderr or to the log sink, but ggml has
/// `printf` calls in code paths that a recognition does not take today (the search of the IQ
/// quantizations), the abort of ggml on macOS runs `gdb` or `lldb` when `GGML_BACKTRACE_LLDB` is
/// set, and that debugger prints its backtrace to descriptor 1, and the system frameworks under
/// Metal are not ours to check. The protocol therefore writes to a copy of descriptor 1, and
/// [`point_stdout_at_stderr`] sends each other write to stderr.
///
/// `try_clone_to_owned` sets close-on-exec on the copy, so a program that an `exec` starts does
/// not get it. A child that `fork` makes still holds the copy until its `exec` succeeds or it
/// exits: the abort of ggml forks, and its child then tries `execlp` with `gdb` and with `lldb`.
/// Until then, the child could write to the protocol. It writes nothing there, and the worker
/// aborts after the child ends, so the parent gets no last line in that case anyway.
#[cfg(target_os = "macos")]
pub(super) fn copy_stdout() -> io::Result<File> {
    use std::os::fd::AsFd;
    Ok(File::from(io::stdout().as_fd().try_clone_to_owned()?))
}

/// The second step of the setup of stdout: descriptor 1 refers to the file of descriptor 2.
#[cfg(target_os = "macos")]
pub(super) fn point_stdout_at_stderr() -> io::Result<()> {
    use std::ffi::c_int;
    use std::os::fd::AsRawFd;
    extern "C" {
        fn dup2(source: c_int, target: c_int) -> c_int;
    }
    loop {
        // SAFETY: dup2 reads and writes no memory of this process; it only makes descriptor 1
        // refer to the file of descriptor 2. The runtime of Rust opens /dev/null for a standard
        // descriptor that is closed when the process starts, so both descriptors exist.
        if unsafe { dup2(io::stderr().as_raw_fd(), io::stdout().as_raw_fd()) } != -1 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// The first step of the setup of stdout: a duplicate of the standard handle for the protocol.
///
/// ggml has `printf` calls in code paths that a recognition does not take today (the search of the
/// IQ quantizations), and the Vulkan driver and its layers are not ours to check. The protocol
/// therefore writes to the duplicate, and [`point_stdout_at_stderr`] sends each other write to
/// stderr. No child process inherits the duplicate.
///
/// A process that was started with no stdout has no standard handle. The duplicate is then empty,
/// and the first line of the protocol fails.
#[cfg(windows)]
pub(super) fn copy_stdout() -> io::Result<File> {
    use std::os::windows::io::AsHandle;
    Ok(File::from(io::stdout().as_handle().try_clone_to_owned()?))
}

/// The second step of the setup of stdout: descriptor 1 of the C runtime and the standard handle
/// refer to the file of descriptor 2.
///
/// `_dup2` closes the handle that descriptor 1 had, which is the standard handle for stdout. The
/// standard handle must therefore change too, and it becomes the new handle of descriptor 1.
#[cfg(windows)]
pub(super) fn point_stdout_at_stderr() -> io::Result<()> {
    use std::ffi::{c_int, c_void};
    extern "C" {
        fn _dup2(source: c_int, target: c_int) -> c_int;
        fn _get_osfhandle(descriptor: c_int) -> isize;
    }
    #[link(name = "Kernel32")]
    extern "system" {
        fn SetStdHandle(which: u32, handle: *mut c_void) -> i32;
    }
    /// The descriptors of the C runtime for stdout and stderr.
    const STDOUT: c_int = 1;
    const STDERR: c_int = 2;
    /// `_get_osfhandle` gives this value for a descriptor that is not open.
    const NOT_OPEN: isize = -1;
    /// `_get_osfhandle` gives this value for stdin, stdout or stderr when the process was started
    /// with no such handle. The descriptor is open then, but it has no file.
    const NO_FILE: isize = -2;
    /// `STD_OUTPUT_HANDLE` of `winbase.h`.
    const STD_OUTPUT_HANDLE: u32 = -11_i32 as u32;

    // SAFETY: `_get_osfhandle` only reads the table of descriptors of the C runtime. The runtime
    // opens the descriptors 0, 1 and 2 when the process starts, and nothing here closes one.
    let source = match unsafe { _get_osfhandle(STDERR) } {
        // QuipClip always gives the worker a stderr, but a person or a script can start
        // `quipclip --speech-worker --version` with none, as a release build has no console of its
        // own. `_dup2` must not get descriptor 2 then: -2 is also the pseudo handle of the current
        // thread, so `_dup2` would give descriptor 1 a handle of the thread. The messages go
        // nowhere instead.
        NOT_OPEN | NO_FILE => open_nul()?,
        _ => STDERR,
    };
    // SAFETY: `_dup2` reads and writes no memory of this process. Both descriptors are open, so it
    // does not call the invalid parameter handler, which can end the process. No other thread uses
    // stdout: the worker has one thread now, and it has not loaded the library.
    if unsafe { _dup2(source, STDOUT) } != 0 {
        // With open descriptors, only the duplication of the handle can fail, and that is a call
        // of Win32.
        return Err(io::Error::last_os_error());
    }
    // SAFETY: descriptor 1 is open, and its handle stays open as long as the process runs, because
    // nothing closes the descriptor. `SetStdHandle` only stores the value.
    if unsafe { SetStdHandle(STD_OUTPUT_HANDLE, _get_osfhandle(STDOUT) as *mut c_void) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// A new descriptor of the C runtime for the null device. It stays open until the process ends.
#[cfg(windows)]
fn open_nul() -> io::Result<std::ffi::c_int> {
    use std::ffi::c_int;
    use std::os::windows::io::IntoRawHandle;
    extern "C" {
        fn _open_osfhandle(handle: isize, flags: c_int) -> c_int;
    }
    let nul = File::options().write(true).open(r"\\.\NUL")?;
    // SAFETY: the handle is open, and `into_raw_handle` gives it away, so the descriptor is its
    // only owner.
    let descriptor = unsafe { _open_osfhandle(nul.into_raw_handle() as isize, 0) };
    if descriptor == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(descriptor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_setup_stops_at_the_first_step_that_fails() {
        let redirected = std::cell::Cell::new(false);
        let setup = set_up_stdout(
            || Err::<Vec<u8>, _>(io::Error::from(io::ErrorKind::OutOfMemory)),
            || {
                redirected.set(true);
                Ok(())
            },
        );
        assert!(matches!(setup, StdoutSetup::NotCopied(_)));
        assert!(!redirected.get(), "no redirect without a copy");

        let setup = set_up_stdout(
            || Ok(vec![1_u8]),
            || Err(io::Error::from(io::ErrorKind::Other)),
        );
        assert!(matches!(setup, StdoutSetup::NotRedirected(copy, _) if copy == [1]));

        let setup = set_up_stdout(|| Ok(vec![1_u8]), || Ok(()));
        assert!(matches!(setup, StdoutSetup::Ready(copy) if copy == [1]));
    }
}
