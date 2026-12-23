//! The job object that holds a child process and each process that it starts, on Windows
//! (ADR 093).
//!
//! Windows puts a process into the job of the process that starts it. So a job names a whole tree
//! of processes, also a program whose launcher has ended. A [`Job`] has one limit,
//! `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`: Windows ends each process of the job when the last handle
//! of the job closes. QuipClip holds the only handle, so the drop of a [`Job`] ends the tree, and
//! so does an exit or a crash of QuipClip. That is true from the moment when the child is in the
//! job. `starts` covers the short time before it.
//!
//! The calls are declared by hand, as in `fsutil`, so this crate needs no Windows binding crate.

use std::ffi::c_void;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::Child;
use std::ptr;

/// `JobObjectBasicAccountingInformation` of `JOBOBJECTINFOCLASS` in `winnt.h`.
const BASIC_ACCOUNTING_INFORMATION: i32 = 1;

/// `JobObjectExtendedLimitInformation` of `JOBOBJECTINFOCLASS` in `winnt.h`.
const EXTENDED_LIMIT_INFORMATION: i32 = 9;

/// `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` of `winnt.h`. Only the extended limits take it.
const LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x2000;

/// The exit code of a process that a kill ends: the one that `std::process::Child::kill` gives.
const KILLED_EXIT_CODE: u32 = 1;

/// `JOBOBJECT_BASIC_LIMIT_INFORMATION` of `winnt.h`.
#[repr(C)]
#[derive(Default)]
struct BasicLimits {
    per_process_user_time: i64,
    per_job_user_time: i64,
    flags: u32,
    minimum_working_set: usize,
    maximum_working_set: usize,
    active_processes: u32,
    affinity: usize,
    priority_class: u32,
    scheduling_class: u32,
}

/// `JOBOBJECT_EXTENDED_LIMIT_INFORMATION` of `winnt.h`.
#[repr(C)]
#[derive(Default)]
struct ExtendedLimits {
    basic: BasicLimits,
    /// `IO_COUNTERS`. Windows does not use it here.
    io: [u64; 6],
    process_memory: usize,
    job_memory: usize,
    peak_process_memory: usize,
    peak_job_memory: usize,
}

/// `JOBOBJECT_BASIC_ACCOUNTING_INFORMATION` of `winnt.h`.
#[repr(C)]
#[derive(Default)]
struct BasicAccounting {
    total_user_time: i64,
    total_kernel_time: i64,
    this_period_total_user_time: i64,
    this_period_total_kernel_time: i64,
    total_page_faults: u32,
    total_processes: u32,
    active_processes: u32,
    total_terminated_processes: u32,
}

#[link(name = "Kernel32")]
extern "system" {
    fn CreateJobObjectW(security_attributes: *const c_void, name: *const u16) -> *mut c_void;
    fn SetInformationJobObject(
        job: *mut c_void,
        class: i32,
        information: *const c_void,
        length: u32,
    ) -> i32;
    fn QueryInformationJobObject(
        job: *mut c_void,
        class: i32,
        information: *mut c_void,
        length: u32,
        returned_length: *mut u32,
    ) -> i32;
    fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
    fn TerminateJobObject(job: *mut c_void, exit_code: u32) -> i32;
}

#[link(name = "ntdll")]
extern "system" {
    fn NtResumeProcess(process: *mut c_void) -> i32;
}

/// How far the end of a child is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// No kill was sent, and the end of the child was not reported.
    Running,
    /// A kill was sent. The end is reported when no process of the job is left.
    Killed,
    /// The end was reported. A later kill does not take the report back.
    Ended,
}

/// A job object with one child process and each process that it starts.
#[derive(Debug)]
pub(super) struct Job {
    handle: OwnedHandle,
    state: State,
}

impl Job {
    /// A new job with no process, which ends its processes when its handle closes.
    pub(super) fn new() -> io::Result<Self> {
        // SAFETY: the two null pointers are the documented "default security", with which no child
        // inherits the handle, and "no name".
        let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = Self {
            // SAFETY: the call above created this handle, and nothing else owns it.
            handle: unsafe { OwnedHandle::from_raw_handle(raw) },
            state: State::Running,
        };
        let limits = ExtendedLimits {
            basic: BasicLimits {
                flags: LIMIT_KILL_ON_JOB_CLOSE,
                ..BasicLimits::default()
            },
            ..ExtendedLimits::default()
        };
        // SAFETY: the handle is open, and the pointer and the length give a whole
        // JOBOBJECT_EXTENDED_LIMIT_INFORMATION that lives through the call.
        succeeded(unsafe {
            SetInformationJobObject(
                job.handle.as_raw_handle(),
                EXTENDED_LIMIT_INFORMATION,
                ptr::from_ref(&limits).cast(),
                size_of::<ExtendedLimits>() as u32,
            )
        })?;
        Ok(job)
    }

    /// Put `process` into the job. Each process that it starts after this is in the job too.
    pub(super) fn assign(&self, process: &Child) -> io::Result<()> {
        // SAFETY: both handles are open for as long as their owners live.
        succeeded(unsafe {
            AssignProcessToJobObject(self.handle.as_raw_handle(), process.as_raw_handle())
        })
    }

    /// End each process of the job, without waiting for the ends. A job whose processes have all
    /// ended gives no error.
    pub(super) fn kill(&mut self) -> io::Result<()> {
        // SAFETY: the handle is open for as long as this job lives.
        succeeded(unsafe { TerminateJobObject(self.handle.as_raw_handle(), KILLED_EXIT_CODE) })?;
        if self.state == State::Running {
            self.state = State::Killed;
        }
        Ok(())
    }

    /// Whether the end of the child can be reported. The caller asks this after the first process
    /// of the job ended.
    ///
    /// After a kill, it can be reported when no process of the job is left. A process that another
    /// one was creating during the kill can be in the job after it, so each question sends the kill
    /// again while there is one.
    ///
    /// With no kill, the end of the first process is the end of the child, as with `std`. A program
    /// that a launcher left behind runs on then. It can still write to the pipes, so a caller that
    /// reads them to their end waits for it. The drop of the job ends what is left after that.
    pub(super) fn has_ended(&mut self) -> bool {
        // A count that Windows does not give must not hold up a wait for good.
        if self.state == State::Killed && self.active_processes().unwrap_or(0) > 0 {
            let _ = self.kill();
            return false;
        }
        self.state = State::Ended;
        true
    }

    /// The number of processes in the job that have not ended.
    fn active_processes(&self) -> io::Result<u32> {
        let mut accounting = BasicAccounting::default();
        // SAFETY: the handle is open, and the pointer and the length give a whole
        // JOBOBJECT_BASIC_ACCOUNTING_INFORMATION to write to. The null pointer is the documented "no
        // returned length".
        succeeded(unsafe {
            QueryInformationJobObject(
                self.handle.as_raw_handle(),
                BASIC_ACCOUNTING_INFORMATION,
                ptr::from_mut(&mut accounting).cast(),
                size_of::<BasicAccounting>() as u32,
                ptr::null_mut(),
            )
        })?;
        Ok(accounting.active_processes)
    }
}

/// Let `process` run, which was started with `CREATE_SUSPENDED`.
///
/// Microsoft does not document `NtResumeProcess`, and the documented way does not fit here.
/// `ResumeThread` needs the handle of the first thread, which `std` gives only from Rust 1.100 on
/// (`ChildExt::main_thread_handle`), above the floor of this crate. A Toolhelp snapshot finds the
/// thread, but it lists each thread of the system: 14 ms for each start in the measurement of
/// ADR 093. Use `ResumeThread` here when the floor is 1.100 or later.
pub(super) fn resume(process: &Child) -> io::Result<()> {
    // SAFETY: the handle is open for as long as `process` lives.
    let status = unsafe { NtResumeProcess(process.as_raw_handle()) };
    // An NTSTATUS below 0 is an error.
    if status < 0 {
        return Err(io::Error::other(format!(
            "the new process could not be resumed: NTSTATUS {status:#010x}"
        )));
    }
    Ok(())
}

/// The result of a Win32 call that gives 0 when it fails.
fn succeeded(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// `cmd.exe` stands in for a launcher in these tests: it starts `ping` and waits for it, and a kill
/// of `cmd.exe` alone leaves `ping`. No test but the last one needs a program outside a default
/// install of Windows.
#[cfg(test)]
mod tests {
    use crate::procutil::{close_for_exit, command_without_console, spawn, Child};
    use std::io::{BufRead, BufReader, Read};
    use std::mem;
    use std::process::{ChildStdout, Command, Stdio};
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};

    /// How long the pipes of killed processes may take to close. `ping` holds them for 60 s.
    const CLOSE_LIMIT: Duration = Duration::from_secs(10);

    /// The variable that gives [`a_quipclip_that_exits_while_it_starts_children`] the number of its
    /// run.
    const EXIT_RUN: &str = "QUIPCLIP_TEST_EXIT_RUN";

    /// The exit code of that process. The test harness gives a different one for each of its ends.
    const EXITED: i32 = 42;

    /// `command` with its stdout in a pipe, and with the other two streams closed.
    fn piped(mut command: Command) -> Command {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        command
    }

    /// The launcher: `cmd.exe`, which starts `ping`. `ping` writes a line each second for 60 s.
    fn launcher() -> Command {
        let mut command = command_without_console("cmd.exe");
        command.args(["/d", "/c", "ping -n 60 127.0.0.1"]);
        piped(command)
    }

    /// `ping` with no launcher.
    fn ping() -> Command {
        let mut command = command_without_console("ping.exe");
        command.args(["-n", "60", "127.0.0.1"]);
        piped(command)
    }

    /// Start the launcher, and return when `ping` wrote its first text. So `ping` runs then.
    fn started_launcher() -> (Child, BufReader<ChildStdout>) {
        let mut child = spawn(&mut launcher()).expect("cmd.exe should start");
        let mut stdout = BufReader::new(child.stdout.take().expect("stdout is piped"));
        // Bytes, because `ping` writes in the language and the code page of the system.
        let mut line = Vec::new();
        while line.trim_ascii().is_empty() {
            line.clear();
            assert_ne!(
                stdout.read_until(b'\n', &mut line).unwrap(),
                0,
                "ping wrote nothing"
            );
        }
        (child, stdout)
    }

    /// How many of `pipes` do not come to their end within [`CLOSE_LIMIT`]. A process that is left
    /// holds the pipe that it inherited from its launcher, so each one of these is such a process.
    fn held_open(pipes: Vec<impl Read + Send + 'static>) -> usize {
        let (closed, ends) = mpsc::channel();
        let count = pipes.len();
        for mut pipe in pipes {
            let closed = closed.clone();
            thread::spawn(move || {
                let _ = pipe.read_to_end(&mut Vec::new());
                let _ = closed.send(());
            });
        }
        let deadline = Instant::now() + CLOSE_LIMIT;
        let in_time = (0..count)
            .take_while(|_| {
                let wait = deadline.saturating_duration_since(Instant::now());
                ends.recv_timeout(wait).is_ok()
            })
            .count();
        count - in_time
    }

    /// Start `command` `runs` times, kill the child 0 to 39 ms after each start, and return how many
    /// processes are left at the end.
    fn left_after_early_kills(command: &mut Command, runs: u64) -> usize {
        let pipes = (0..runs)
            .map(|run| {
                let started = Instant::now();
                let mut child = spawn(command).expect("the launcher should start");
                let delay = Duration::from_millis(run % 40);
                thread::sleep(delay.saturating_sub(started.elapsed()));
                child.kill().unwrap();
                child.wait().unwrap();
                child.stdout.take().expect("stdout is piped")
            })
            .collect();
        held_open(pipes)
    }

    #[test]
    fn a_kill_ends_the_program_behind_a_launcher() {
        let (mut child, stdout) = started_launcher();
        assert_eq!(child.try_wait().unwrap(), None);

        child.kill().unwrap();
        let status = child.wait().unwrap();

        // The exit code that a kill of `std` gives.
        assert_eq!(status.code(), Some(1));
        assert_eq!(held_open(vec![stdout]), 0, "ping is left");
    }

    #[test]
    fn a_kill_at_any_moment_of_the_start_leaves_no_program() {
        assert_eq!(left_after_early_kills(&mut launcher(), 40), 0);
    }

    #[test]
    fn the_end_of_a_killed_child_is_the_end_of_each_of_its_processes() {
        let (mut child, stdout) = started_launcher();
        child.kill().unwrap();
        let deadline = Instant::now() + CLOSE_LIMIT;
        while child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "the processes did not end");
            thread::sleep(Duration::from_millis(1));
        }
        let job = child.job.as_ref().expect("Windows gives a job");
        assert_eq!(job.active_processes().unwrap(), 0);
        assert_eq!(held_open(vec![stdout]), 0, "ping is left");
    }

    #[test]
    fn a_drop_ends_the_program_behind_a_launcher() {
        // The system closes the handle of the job in the same way when QuipClip ends or crashes.
        let (child, stdout) = started_launcher();
        drop(child);
        assert_eq!(held_open(vec![stdout]), 0, "ping is left");
    }

    #[test]
    fn an_exit_during_a_start_leaves_no_process() {
        let (_crate_name, module) = module_path!()
            .split_once("::")
            .expect("this module is in a crate");
        for run in 0..8 {
            let mut command =
                command_without_console(std::env::current_exe().expect("the test binary"));
            command.args(["--ignored", "--exact"]);
            command.arg(format!(
                "{module}::a_quipclip_that_exits_while_it_starts_children"
            ));
            command.env(EXIT_RUN, run.to_string());
            command.stdin(Stdio::null());
            command.stdout(Stdio::null()).stderr(Stdio::null());
            let mut quipclip = spawn(&mut command).expect("the test binary should start");
            assert_eq!(quipclip.wait().unwrap().code(), Some(EXITED));

            // Every process that it created is in its job, also one that it put into no job of its
            // own. The drop of `quipclip` ends what is left, so a failure leaves nothing behind.
            let job = quipclip.job.as_ref().expect("Windows gives a job");
            let deadline = Instant::now() + CLOSE_LIMIT;
            while job.active_processes().unwrap() > 0 {
                assert!(
                    Instant::now() < deadline,
                    "the exit of run {run} left a process"
                );
                thread::sleep(Duration::from_millis(1));
            }
        }
    }

    /// Stands in for a QuipClip that exits. [`an_exit_during_a_start_leaves_no_process`] runs it in
    /// a process of its own.
    #[test]
    #[ignore = "an_exit_during_a_start_leaves_no_process runs it"]
    fn a_quipclip_that_exits_while_it_starts_children() {
        let Ok(run) = std::env::var(EXIT_RUN) else {
            return;
        };
        let run: u64 = run.parse().unwrap();
        let (begin, began) = mpsc::channel();
        // Two threads, so that a start is under way at almost any moment.
        for _ in 0..2 {
            let begin = begin.clone();
            thread::spawn(move || {
                let _ = begin.send(());
                // An exit cuts a thread off, so no drop ends these children. The limit keeps their
                // number small on a busy computer, where the exit can come late.
                (0..8)
                    .map_while(|_| spawn(&mut ping()).ok())
                    .for_each(mem::forget);
            });
        }
        // Without this, the exit could come before a thread runs. It would then show nothing.
        began.recv().unwrap();
        // The exits come 0 to 5 ms after the first start began. A start takes 1 to 3 ms.
        thread::sleep(Duration::from_micros(run / 2 * 1500));
        assert!(close_for_exit(Instant::now() + CLOSE_LIMIT));
        // An exit at once shows that the close waited for the start under way. An exit with a pause
        // before it shows that no other start began.
        if run % 2 == 1 {
            thread::sleep(Duration::from_millis(5));
        }
        std::process::exit(EXITED);
    }

    #[test]
    fn a_child_with_no_job_is_killed_as_by_std() {
        let mut child = spawn(&mut ping()).expect("ping should start");
        // As when Windows refuses the job. A drop of the job would end the child.
        mem::forget(child.job.take().expect("Windows gives a job"));
        assert_eq!(child.try_wait().unwrap(), None);

        child.kill().unwrap();

        assert_eq!(child.wait().unwrap().code(), Some(1));
        assert_eq!(child.try_wait().unwrap().unwrap().code(), Some(1));
    }

    #[test]
    fn a_child_that_ends_by_itself_keeps_its_status_and_its_output() {
        let mut command = command_without_console("cmd.exe");
        command.args(["/d", "/c", "echo quipclip& exit 3"]);
        let mut child = spawn(&mut piped(command)).expect("cmd.exe should start");
        let mut output = String::new();
        let mut stdout = child.stdout.take().expect("stdout is piped");
        stdout.read_to_string(&mut output).unwrap();

        assert_eq!(output.trim_end(), "quipclip");
        assert_eq!(child.wait().unwrap().code(), Some(3));
        // A kill after the end changes nothing, and it is no error.
        child.kill().unwrap();
        assert_eq!(child.try_wait().unwrap().unwrap().code(), Some(3));
        assert_eq!(child.wait().unwrap().code(), Some(3));
    }

    #[test]
    #[allow(clippy::disallowed_methods)]
    fn a_command_that_started_a_child_can_start_another_one() {
        let mut command = command_without_console("cmd.exe");
        command.args(["/d", "/c", "exit 0"]);
        assert!(spawn(&mut command).unwrap().wait().unwrap().success());

        // `spawn` sets a creation flag for one start. A flag that stays would suspend this process
        // for good, and each one of `Command::output` and `Command::status`.
        let mut process = command.spawn().unwrap();
        let deadline = Instant::now() + CLOSE_LIMIT;
        while process.try_wait().unwrap().is_none() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(1));
        }
        // It changes nothing when the process has ended.
        process.kill().unwrap();
        assert!(process.wait().unwrap().success(), "the process did not run");
    }

    /// The measurement of ADR 093 with a real launcher, for example the `ffmpeg.exe` in the `shims`
    /// folder of scoop. Run it alone, with the path of the launcher in `QUIPCLIP_LAUNCHER`:
    ///
    /// ```text
    /// cargo test --lib a_real_launcher -- --ignored --nocapture
    /// ```
    ///
    /// A run that fails leaves processes behind. Their command line has the text
    /// `quipclip-launcher-measurement`.
    #[test]
    #[ignore = "needs a launcher of ffmpeg; QUIPCLIP_LAUNCHER names it, see the comment"]
    fn a_real_launcher_leaves_no_program_after_early_kills() {
        const RUNS: u64 = 200;
        let launcher = std::env::var_os("QUIPCLIP_LAUNCHER").expect("QUIPCLIP_LAUNCHER is set");
        let mut command = command_without_console(launcher);
        // Audio with no end, so no process ends by itself.
        command.args(["-hide_banner", "-nostdin", "-f", "lavfi", "-i", "anullsrc"]);
        command.args(["-metadata", "comment=quipclip-launcher-measurement"]);
        command.args(["-f", "s16le", "pipe:1"]);
        let left = left_after_early_kills(&mut piped(command), RUNS);
        println!("{RUNS} starts, ended 0 to 39 ms after the start: {left} processes are left");
        assert_eq!(left, 0);
    }
}
