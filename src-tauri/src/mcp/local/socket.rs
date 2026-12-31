//! The endpoint on macOS: a Unix socket in a folder that only this user can open.
//!
//! ```text
//! /tmp/quipclip-mcp-501/       the folder of the user 501, mode 0700
//! /tmp/quipclip-mcp-501/K7MX/  the folder of one instance, locked while its listener lives
//! /tmp/quipclip-mcp-501/K7MX/socket
//! ```
//!
//! The path is the same for a QuipClip that the Finder starts and for a bridge that a terminal
//! starts. `TMPDIR` can differ between the two. The path is also short enough for a socket, which
//! the home folder of a user does not promise.
//!
//! Other users can write to `/tmp`, so each use of the folder checks its owner and its mode. They
//! cannot replace it after that, because `/tmp` has the sticky bit. Another user who makes the
//! folder first can stop the pairing, but cannot read from it.
//!
//! # Locks
//!
//! A crash leaves the folder of its instance behind. The lock tells it from a live one, with no
//! connection to the socket: the system releases a lock with the process that holds it. The lock is
//! on the folder itself, because macOS removes old plain files from `/tmp`, and a lock file would
//! be one. A [`Listener::bind`] holds the lock of the folder of the user while it removes what
//! crashes left and makes its own folder. So no other one can take a new folder, which has no lock
//! yet, for an abandoned one.

use super::is_instance;
use std::fs::{self, DirBuilder, File, TryLockError};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};
use tokio::net::{UnixListener, UnixStream};

/// The name of the socket in the folder of its instance.
const SOCKET: &str = "socket";

/// How long a [`Listener::bind`] waits for another one, which needs a few file operations.
const LOCK_LIMIT: Duration = Duration::from_secs(1);

pub(super) struct Listener {
    listener: UnixListener,
    /// Removes the folder after the socket closed.
    _claim: Claim,
}

impl Listener {
    pub(super) fn bind(instance: &str) -> io::Result<Self> {
        Self::bind_in(&root(), instance)
    }

    fn bind_in(root: &Path, instance: &str) -> io::Result<Self> {
        match make_private(root) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
            _ => {}
        }
        // Held until the end of this function.
        let user_folder = open_private(root)?;
        lock(&user_folder)?;
        remove_abandoned(root);

        let claim = Claim::new(root.join(instance))?;
        Ok(Self {
            listener: UnixListener::bind(claim.path.join(SOCKET))?,
            _claim: claim,
        })
    }

    pub(super) async fn accept(&mut self) -> io::Result<UnixStream> {
        loop {
            let (stream, _) = self.listener.accept().await?;
            if is_from_this_user(&stream) {
                return Ok(stream);
            }
        }
    }
}

pub(super) async fn connect(instance: &str) -> io::Result<UnixStream> {
    connect_in(&root(), instance).await
}

async fn connect_in(root: &Path, instance: &str) -> io::Result<UnixStream> {
    let path = root.join(instance);
    open_private(root)?;
    open_private(&path)?;
    let stream = UnixStream::connect(path.join(SOCKET)).await?;
    if is_from_this_user(&stream) {
        Ok(stream)
    } else {
        Err(refused("the socket belongs to another user"))
    }
}

/// The folder of one instance, which this process made and locked.
struct Claim {
    path: PathBuf,
    /// The open folder, which holds the lock.
    folder: File,
}

impl Claim {
    /// Makes the folder at `path`. The caller holds the lock of the folder of the user.
    fn new(path: PathBuf) -> io::Result<Self> {
        make_private(&path).map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => {
                io::Error::new(io::ErrorKind::AddrInUse, "another QuipClip has this name")
            }
            _ => error,
        })?;
        let folder = open_private(&path)?;
        lock(&folder)?;
        Ok(Self { path, folder })
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        // The path can have another folder by now, when something removed this one.
        if is_at(&self.folder, &self.path).unwrap_or(false) {
            remove(&self.path);
        }
    }
}

/// The folder of this user. The tests have one of their own, so they never touch the endpoint of a
/// QuipClip that runs.
fn root() -> PathBuf {
    if cfg!(test) {
        root_in(&std::env::temp_dir(), user())
    } else {
        root_in(Path::new("/tmp"), user())
    }
}

fn root_in(parent: &Path, user: u32) -> PathBuf {
    parent.join(format!("quipclip-mcp-{user}"))
}

/// The user that this process acts as.
fn user() -> u32 {
    extern "C" {
        /// `geteuid` of `unistd.h`. `uid_t` has 32 bits.
        fn geteuid() -> u32;
    }
    // SAFETY: the call takes no argument, changes nothing and cannot fail.
    unsafe { geteuid() }
}

/// Whether the other side of `stream` is a process of this user. A side that already left can have
/// no user any more, and is refused too.
fn is_from_this_user(stream: &UnixStream) -> bool {
    stream.peer_cred().is_ok_and(|peer| peer.uid() == user())
}

/// Makes a folder that only this user can open.
fn make_private(path: &Path) -> io::Result<()> {
    DirBuilder::new().mode(0o700).create(path)
}

/// Opens the folder at `path`. It refuses a link, and a folder that another user owns or can open.
fn open_private(path: &Path) -> io::Result<File> {
    let found = fs::symlink_metadata(path)?;
    if !found.is_dir() || found.uid() != user() || found.mode() & 0o777 != 0o700 {
        return Err(refused("the folder of the endpoint is not private"));
    }
    let folder = File::open(path)?;
    if is_at(&folder, path)? {
        Ok(folder)
    } else {
        Err(refused("the folder of the endpoint changed"))
    }
}

/// Whether `folder` is the one that is at `path` now, and not behind a link there.
fn is_at(folder: &File, path: &Path) -> io::Result<bool> {
    let (open, found) = (folder.metadata()?, fs::symlink_metadata(path)?);
    Ok((open.dev(), open.ino()) == (found.dev(), found.ino()))
}

/// Locks `folder` until it closes. The wait has a limit, because the caller can be a task.
fn lock(folder: &File) -> io::Result<()> {
    let deadline = Instant::now() + LOCK_LIMIT;
    loop {
        match folder.try_lock() {
            Ok(()) => return Ok(()),
            Err(TryLockError::Error(error)) => return Err(error),
            Err(TryLockError::WouldBlock) if Instant::now() >= deadline => {
                return Err(io::ErrorKind::TimedOut.into());
            }
            Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(5)),
        }
    }
}

/// Removes the folder of each instance in `root` that no process holds. The caller holds the lock
/// of `root`. What it cannot remove stays, and stops no other instance.
fn remove_abandoned(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.file_name().to_str().is_some_and(is_instance) {
            continue;
        }
        let path = entry.path();
        if open_private(&path).is_ok_and(|folder| folder.try_lock().is_ok()) {
            remove(&path);
        }
    }
}

/// Removes the folder of an instance with its socket, and nothing else that is in it.
fn remove(path: &Path) {
    let _ = fs::remove_file(path.join(SOCKET));
    let _ = fs::remove_dir(path);
}

fn refused(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, reason)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::local::tests::{failure, new_instance, run};
    use std::fs::Permissions;
    use std::os::unix::fs::{symlink, PermissionsExt};

    /// The folder of a user for one test, which does not exist at first. Its path stays short.
    struct TestRoot(PathBuf);

    impl TestRoot {
        fn new() -> Self {
            Self(std::env::temp_dir().join(format!("qc-{}-{}", std::process::id(), new_instance())))
        }

        fn bind(&self, instance: &str) -> io::Result<Listener> {
            Listener::bind_in(&self.0, instance)
        }

        /// What a crash leaves: a folder with a socket, and no lock.
        fn leave(&self, instance: &str) -> PathBuf {
            let path = self.0.join(instance);
            make_private(&path).expect("the name is free");
            // The drop of a listener of `std` leaves its socket.
            drop(std::os::unix::net::UnixListener::bind(path.join(SOCKET)).expect("a socket"));
            path
        }
    }

    impl Drop for TestRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_path_fits_into_the_address_of_a_socket() {
        let folder = root_in(Path::new("/tmp"), u32::MAX);
        let socket = folder.join("K7MX").join(SOCKET);
        // `sun_path` of macOS has 104 bytes, with the zero at the end.
        assert!(socket.as_os_str().len() < 104, "{socket:?}");
    }

    #[test]
    fn the_folders_are_private_and_the_drop_removes_the_one_of_the_instance() {
        run(async {
            let root = TestRoot::new();
            let listener = root.bind("K7MX").expect("the name is free");
            let folder = root.0.join("K7MX");
            for path in [&root.0, &folder] {
                let found = fs::symlink_metadata(path).expect("it exists");
                assert_eq!((found.mode() & 0o777, found.uid()), (0o700, user()));
            }
            assert!(connect_in(&root.0, "K7MX").await.is_ok());

            drop(listener);
            assert!(!folder.exists());
            assert_eq!(
                failure(connect_in(&root.0, "K7MX").await),
                Some(io::ErrorKind::NotFound)
            );
        });
    }

    #[test]
    fn a_bind_removes_what_a_crash_left_and_no_live_endpoint() {
        run(async {
            let root = TestRoot::new();
            let mut live = root.bind("AAAA").expect("the name is free");
            let abandoned = root.leave("BBBB");
            root.leave("CCCC");
            // Something that is no endpoint stays.
            let other = root.0.join("notes");
            make_private(&other).expect("the name is free");
            assert!(connect_in(&root.0, "BBBB").await.is_err());

            // The name of an abandoned endpoint is free too.
            let mut next = root.bind("CCCC").expect("nobody has the name");
            assert!(!abandoned.exists());
            assert!(other.exists());
            let (server, client) = tokio::join!(live.accept(), connect_in(&root.0, "AAAA"));
            assert!(server.is_ok() && client.is_ok());
            let (server, client) = tokio::join!(next.accept(), connect_in(&root.0, "CCCC"));
            assert!(server.is_ok() && client.is_ok());
        });
    }

    #[test]
    fn a_folder_that_others_can_open_is_refused() {
        run(async {
            let root = TestRoot::new();
            let _listener = root.bind("K7MX").expect("the name is free");
            for path in [root.0.join("K7MX"), root.0.clone()] {
                fs::set_permissions(&path, Permissions::from_mode(0o755)).expect("it is ours");
                assert_eq!(
                    failure(connect_in(&root.0, "K7MX").await),
                    Some(io::ErrorKind::PermissionDenied)
                );
                fs::set_permissions(&path, Permissions::from_mode(0o700)).expect("it is ours");
            }
            fs::set_permissions(&root.0, Permissions::from_mode(0o750)).expect("it is ours");
            assert_eq!(
                failure(root.bind("AAAA")),
                Some(io::ErrorKind::PermissionDenied)
            );
        });
    }

    #[test]
    fn a_link_in_the_place_of_a_folder_is_refused() {
        run(async {
            let real = TestRoot::new();
            let _listener = real.bind("K7MX").expect("the name is free");
            let denied = Some(io::ErrorKind::PermissionDenied);

            let linked = TestRoot::new();
            symlink(&real.0, &linked.0).expect("the name is free");
            assert_eq!(failure(linked.bind("AAAA")), denied);
            assert_eq!(failure(connect_in(&linked.0, "K7MX").await), denied);
            fs::remove_file(&linked.0).expect("the link is ours");

            let inside = real.0.join("BBBB");
            symlink(real.0.join("K7MX"), &inside).expect("the name is free");
            assert_eq!(failure(connect_in(&real.0, "BBBB").await), denied);
            // A bind neither follows nor removes it.
            assert_eq!(failure(real.bind("BBBB")), Some(io::ErrorKind::AddrInUse));
            assert!(real.0.join("K7MX").join(SOCKET).exists());
        });
    }

    #[test]
    fn the_drop_leaves_a_folder_that_took_the_place_of_its_own() {
        run(async {
            let root = TestRoot::new();
            let listener = root.bind("K7MX").expect("the name is free");
            let path = root.0.join("K7MX");
            fs::rename(&path, root.0.join("moved")).expect("it is ours");
            make_private(&path).expect("the name is free");

            drop(listener);
            assert!(path.exists());
        });
    }

    #[test]
    fn two_binds_at_a_time_give_the_name_to_one_of_them() {
        run(async {
            let root = TestRoot::new();
            let runtime = tokio::runtime::Handle::current();
            let results: Vec<_> = thread::scope(|scope| {
                let binds: Vec<_> = (0..4)
                    .map(|_| {
                        scope.spawn(|| {
                            let _context = runtime.enter();
                            root.bind("K7MX")
                        })
                    })
                    .collect();
                binds
                    .into_iter()
                    .map(|bind| bind.join().expect("no panic"))
                    .collect()
            });
            assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
            assert!(connect_in(&root.0, "K7MX").await.is_ok());
        });
    }
}
