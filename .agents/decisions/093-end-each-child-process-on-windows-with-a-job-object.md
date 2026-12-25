# 093. End each child process on Windows with a job object

- Status: Accepted
- Date: 2026-12-22
- Deciders: capric98
- Amends: ADR 017, ADR 018, ADR 055, ADR 061

## Context

QuipClip runs `ffmpeg`, `ffprobe` and the speech workers as child processes. It ends such a
process early after a cancel, at a time limit, after a failure, and at the exit of the
application. Until now, it used `Child::kill` of the Rust standard library. On Windows, that call
ends one process. It does not end a process that this process started.

The program that QuipClip finds as `ffmpeg` (ADR 005) can be a launcher. A launcher is a small
program that starts the real program, gives it the same standard streams, and waits for its end.
The package manager scoop puts a launcher into a directory of the `PATH` for each program.

The launcher of scoop puts its program into a job object, which ends the program together with the
launcher. But the launcher first starts the program, and only then puts it into the job object. A
kill between these two steps leaves the program behind:

- The launcher starts its program suspended. When the kill comes before the launcher resumes it,
  the program never runs and never ends.
- When the kill comes after that, the program runs until its normal end.
- In both cases, the program keeps the pipes of the launcher open. A thread of QuipClip that reads
  such a pipe waits until the program ends, and the operation that needs this thread waits too.

Such a kill is frequent. For example, each new video window of the preview ends the window that
runs (ADR 046).

## Measurements

The test ran on 2026-12-22 on one computer with Windows 10 and the launcher of scoop. Each run
started `ffmpeg` 200 times, and it ended each child 0 to 39 ms after its start.

| How the test ended the child                           | Runs | Processes that were left |
| ------------------------------------------------------ | ---- | ------------------------ |
| `Child::kill` of the standard library                  | 3    | 13, 13 and 24            |
| A job object, with an assignment after a normal start  | 1    | 0                        |
| A job object, with an assignment before the child runs | 7    | 0 in each run            |

More results of the test:

- After the kill of a job, all its processes were gone after less than 1 ms in half of the cases.
  The longest time was 38 ms.
- A Toolhelp snapshot that finds the first thread of a child took 13.7 ms in half of the cases.
- After a normal start, the launcher was in the job 0.7 ms after its creation in half of 500 cases.
  The longest time was 1.9 ms. The launcher started its program 12.8 ms after its creation or later.
- With a suspended start, the time from the creation of a child to its resume was 1.2 ms in half of
  1000 cases. The longest time was 2.4 ms. For the first child of a process, the longest time was
  3.3 ms.
- A test program exited 0 to 5 ms after it called the suspended start of `ffmpeg`. 158 of 200 such
  exits left a suspended process. With the launcher, 114 of 200 exits did.
- The same program then used the last step of the exit that this record adds. No exit of 400 left a
  process.
- A test program started four children through the launcher and then ended in three ways: a normal
  exit, an abort, and a kill from outside. Each way left no process.
- The application itself was closed 16 times while it examined a new `ffmpeg` (ADR 006). An `ffmpeg`
  ran at 15 of these moments. The application ended 10 to 32 ms after the close. No `ffmpeg` was
  left.
- Eight threads together started 80 children and waited for them. That took 470 ms with
  `procutil::spawn`, and 486 ms with the standard library. With the launcher, the times were 569 ms
  and 567 ms.

## Decision

**On Windows, each child process has a job object of its own, and QuipClip ends the job in place of
the process.** Windows puts each process that a process of the job starts into the same job. So the
job names the launcher, its program, and each other process that they start.

- `procutil::spawn` starts each child process that QuipClip can end. It gives a `procutil::Child`,
  which has the calls of the `Child` of the standard library that this crate uses. So only the
  start changes in each caller.
- The job has the limit `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`. Windows then ends each process of the
  job when the last handle of the job closes. QuipClip has the only handle.
- The child starts suspended. QuipClip puts it into the job, and then resumes it. So a launcher
  cannot start its program before the launcher is in the job.
- A kill ends each process of the job. After a kill, the child counts as ended when no process of
  the job is left. The files and the pipes of the child are closed then.
- A child that ends by itself counts as ended at once, as before.
- When QuipClip drops the `Child` value, Windows ends the processes that are left. The same occurs
  when QuipClip exits or crashes.
- When Windows refuses the job, the child runs without one, as before this record. QuipClip then
  writes a line to its log.

`clippy.toml` puts `Command::spawn` into `disallowed-methods`, as ADR 018 did with `Command::new`.
`Command::output` and `Command::status` stay permitted. They wait for the normal end of the
process, so no caller can end it. Only the tests use them. No lint stops such a call in the
application, so a review must find it.

On macOS and Linux, `procutil::spawn` is `Command::spawn`, and a kill ends one process, as before.

(Added on 2026-12-24.) On macOS and Linux, `procutil::spawn` starts one process at a time. On macOS,
the standard library makes a pipe, and only then keeps later processes from getting it. So a process
that starts between these two steps can get a copy of the pipe of another one. The reader of a pipe
sees its end only when each copy of the write end is closed. So a short probe could wait for the end
of an export that started beside it.

A start can hang, for example when the program is on a network share that does not answer. So a
start that began more than 1 s ago holds up no other one, and each start waits for 1 s at most. On a
loaded computer, the system can add a delay. A start that stopped waiting can run at the same time as
another one. The process of one can then get a pipe of the other.

### The exit during a start

Between its creation and its assignment, a new process is not in its job. If QuipClip exits in that
time, the process stays suspended. It never runs, and nothing ends it. So the exit gets one more
step, `procutil::close_for_exit`. It is the last step of the exit handler (ADR 017):

1. It refuses each later start of a child. `procutil::spawn` then gives an error.
2. It waits until the start that is under way is over. The child is in its job then, and Windows
   ends it with QuipClip.

The wait ends at the latest with the five seconds of ADR 017, but it gets at least 500 ms. An export
that does not stop can use the five seconds before it. A start can take longer than the wait when
Windows waits for the program file, for example on a network share. QuipClip then exits and writes a
line to its log, and a suspended process can stay.

For this step, `procutil::spawn` holds a lock during each start. The standard library has such a
lock too, so parallel starts do not become slower.

### The resume

QuipClip resumes the child with `NtResumeProcess`. Microsoft does not document this function. The
documented function is `ResumeThread`, and it needs a handle of the first thread of the child. The
standard library gives this handle only from Rust 1.100, and this crate builds with Rust 1.90. When
this crate needs Rust 1.100 or later, use `ResumeThread`.

## Rejected alternatives

- **Start the real program, not the launcher.** QuipClip would read the file with which scoop
  configures the launcher. That covers only the launcher of scoop. It also needs a rule for the
  arguments in that file. The path in the Settings window and the key of the capability cache (ADR
  006) need a rule too.
- **Put QuipClip itself into one job object.** The processes of WebView2 would be in that job too.
  At the exit of QuipClip, Windows would end them at once. Data of the page that is not on the disk
  yet can then be lost. A cancel would still need a job object for each child.
- **Put the child into the job after a normal start.** An exit or a crash of QuipClip during a start
  then leaves a process that runs to its normal end, not one that never ends. This also left no
  process after a kill in the test. But no rule limits the time between the start and the
  assignment. When the thread of QuipClip gets no processor time in it, the launcher starts its
  program outside the job. A cancel is frequent, and a crash during a start is rare, so the
  suspended start has the smaller risk.
- **Name the job object in the call that starts the child.** Windows can do that with
  `PROC_THREAD_ATTRIBUTE_JOB_LIST`. The standard library gives access to it only in its unstable
  part, and QuipClip builds with the stable toolchain.
- **Find the first thread with a Toolhelp snapshot, and call `ResumeThread`.** The snapshot lists
  each thread of the system. It took 13.7 ms for each start in the test.
- **Find the processes that the child started at the moment of the kill.** A process gives only the
  ID of its parent. When the parent ended, that ID can be the ID of a different process.

## Consequences

- A cancel, a time limit or a failure leaves no process on Windows, with a launcher and without one.
- An exit of QuipClip leaves no child process on Windows, with two exceptions. One is a start that
  takes longer than the wait. The other is a child without a job. ADR 017, ADR 055 and ADR 061 name
  such processes, and they now refer to this record.
- A crash of QuipClip, or a kill of it from outside, also ends the children that are in their jobs.
  But it can come between the creation of a child and its assignment. The child then stays suspended
  until the user signs out or ends it in the Task Manager. It uses no processor time. The file of
  the program cannot be replaced in that time. In a test, the current directory of such a process
  could be removed.
- After a kill, a wait of QuipClip lasts until the program behind the launcher has ended. Before
  this record, it lasted until the launcher had ended. A program that waits for a network share can
  end late. Without a launcher, the wait was already as long.
- A launcher can end before its program, for example after a crash. QuipClip then still waits for
  the program, because the program has the pipes. That is as before this record.
- A process that a child starts cannot live longer than the `Child` value in QuipClip. No child
  needs that. When `ffmpeg` crashes, the program of Windows that reports the crash can be in the
  job. QuipClip can end it before its report is complete. No test shows whether that occurs.
- A launcher can ask Windows to start its program outside the job of the launcher. Windows refuses
  such a start, because the job does not permit it. The launcher of scoop does not ask for that.
- Windows can refuse the job. A kill or an exit of QuipClip can then leave a program behind, as
  before this record. Windows gave the job in each test, also when QuipClip itself ran in a job.
- `NtResumeProcess` can change in a later version of Windows, because it has no documentation. The
  tests of the crate start child processes, so a change makes them fail.
- The tests of the crate use `cmd.exe` as the launcher, so they need no installation of scoop. One
  test runs the test program again, as a QuipClip that exits during a start. One more test repeats
  the measurement with a real launcher. It runs only on request.
- No test covers the call of `procutil::close_for_exit` in the exit handler, because no test can
  start the application (ADR 017).
- No test finds a start without `CREATE_SUSPENDED`, or a lock that ends before the assignment. Such
  a fault shows only at one exact moment of a start.
- Only the launcher of scoop was tested. The job does not depend on how a launcher works.
