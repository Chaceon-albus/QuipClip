//! The endpoint on Windows: a named pipe that only this user can open.
//!
//! All users of a computer share the names of pipes, and any program can make a pipe with any free
//! name. These rules keep the two sides safe:
//!
//! - The pipe names this user as its owner, and its access list has this user alone. Windows refuses
//!   each other user, and also another program that wants to add an instance to the pipe.
//! - The first instance must be the first one of its name. So a listener never joins a pipe that
//!   another program made before.
//! - The pipe refuses clients on other computers.
//! - A client reads the owner of the pipe before it gives the stream to its caller. Only an
//!   administrator can make a pipe with an owner that is somebody else. The client also opens the
//!   pipe as anonymous, so the server cannot act as the user.
//!
//! The owner is set, because a QuipClip that runs as administrator would otherwise make a pipe that
//! belongs to the group of the administrators, and a client could not tell whose it is.
//!
//! The calls are declared by hand, as in `fsutil`, so this crate needs no Windows binding crate.

use std::ffi::c_void;
use std::io;
use std::mem;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr;
use std::slice;
use std::time::Duration;
use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};
use tokio::time::sleep;

/// `ERROR_PIPE_BUSY` of `winerror.h`: no instance of the pipe is free.
const ERROR_PIPE_BUSY: i32 = 231;

/// `ERROR_NO_DATA` of `winerror.h`: the client left before the server saw it.
const ERROR_NO_DATA: i32 = 232;

/// `SECURITY_ANONYMOUS` of `winbase.h`: the server learns nothing about the client.
const SECURITY_ANONYMOUS: u32 = 0;

/// `TOKEN_QUERY` of `winnt.h`.
const TOKEN_QUERY: u32 = 0x8;

/// `TokenUser` of `TOKEN_INFORMATION_CLASS` in `winnt.h`.
const TOKEN_USER: i32 = 1;

/// `SE_KERNEL_OBJECT` of `SE_OBJECT_TYPE` in `accctrl.h`.
const KERNEL_OBJECT: i32 = 6;

/// `OWNER_SECURITY_INFORMATION` of `winnt.h`.
const OWNER_INFORMATION: u32 = 0x1;

/// `SDDL_REVISION_1` of `sddl.h`.
const SDDL_REVISION: u32 = 1;

/// How long a client waits before it asks a busy pipe again. The listener makes the next instance
/// right after a client connects.
const BUSY_WAIT: Duration = Duration::from_millis(10);

/// `SECURITY_ATTRIBUTES` of `minwinbase.h`.
#[repr(C)]
struct SecurityAttributes {
    length: u32,
    descriptor: *mut c_void,
    inherit_handle: i32,
}

#[link(name = "Kernel32")]
extern "system" {
    fn GetCurrentProcess() -> *mut c_void;
    fn LocalFree(memory: *mut c_void) -> *mut c_void;
}

#[link(name = "Advapi32")]
extern "system" {
    fn OpenProcessToken(process: *mut c_void, access: u32, token: *mut *mut c_void) -> i32;
    fn GetTokenInformation(
        token: *mut c_void,
        class: i32,
        information: *mut c_void,
        length: u32,
        returned_length: *mut u32,
    ) -> i32;
    fn ConvertSidToStringSidW(sid: *mut c_void, text: *mut *mut u16) -> i32;
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
        text: *const u16,
        revision: u32,
        descriptor: *mut *mut c_void,
        length: *mut u32,
    ) -> i32;
    fn GetSecurityInfo(
        object: *mut c_void,
        object_type: i32,
        information: u32,
        owner: *mut *mut c_void,
        group: *mut *mut c_void,
        access_list: *mut *mut c_void,
        audit_list: *mut *mut c_void,
        descriptor: *mut *mut c_void,
    ) -> u32;
}

/// Memory that a call of the system gave, and that `LocalFree` takes back.
struct LocalMemory(*mut c_void);

impl Drop for LocalMemory {
    fn drop(&mut self) {
        // SAFETY: each constructor takes a pointer that a call documents for `LocalFree`, and this
        // value is its only owner.
        unsafe { LocalFree(self.0) };
    }
}

pub(super) struct Listener {
    name: String,
    /// The SID of this user.
    user: String,
    /// The instance of the pipe that the next client gets.
    waiting: NamedPipeServer,
}

impl Listener {
    pub(super) fn bind(instance: &str) -> io::Result<Self> {
        let name = pipe_name(instance);
        let user = current_user()?;
        let waiting = create(&name, &user, true).map_err(|error| {
            // What Windows says about a name that has a pipe: an access that is denied when this is
            // not the first instance, and a busy pipe when no more instances are allowed.
            if error.kind() == io::ErrorKind::PermissionDenied
                || error.raw_os_error() == Some(ERROR_PIPE_BUSY)
            {
                io::Error::new(io::ErrorKind::AddrInUse, "another program has this name")
            } else {
                error
            }
        })?;
        Ok(Self {
            name,
            user,
            waiting,
        })
    }

    pub(super) async fn accept(&mut self) -> io::Result<NamedPipeServer> {
        loop {
            let connected = self.waiting.connect().await;
            // The next instance comes before the caller gets this one. So the name always has a pipe
            // of this listener, and a client always finds one. When it fails, this instance stays,
            // and the next call gives its client.
            let next = create(&self.name, &self.user, false)?;
            let current = mem::replace(&mut self.waiting, next);
            match connected {
                Ok(()) => return Ok(current),
                Err(error) if error.raw_os_error() == Some(ERROR_NO_DATA) => {}
                Err(error) => return Err(error),
            }
        }
    }
}

pub(super) async fn connect(instance: &str) -> io::Result<NamedPipeClient> {
    let name = pipe_name(instance);
    let user = current_user()?;
    let client = loop {
        let opened = ClientOptions::new()
            .security_qos_flags(SECURITY_ANONYMOUS)
            .open(&name);
        match opened {
            Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY) => sleep(BUSY_WAIT).await,
            opened => break opened?,
        }
    };
    if owner(&client)? == user {
        Ok(client)
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the pipe belongs to another user",
        ))
    }
}

fn pipe_name(instance: &str) -> String {
    format!(r"\\.\pipe\quipclip-mcp-{instance}")
}

/// Makes an instance of the pipe `name`, which belongs to `user` and which `user` alone can open.
/// With `first`, it fails when the name already has a pipe.
fn create(name: &str, user: &str, first: bool) -> io::Result<NamedPipeServer> {
    // The owner, then a protected access list with one entry: all access for the user.
    let descriptor = security_descriptor(&format!("O:{user}D:P(A;;GA;;;{user})"))?;
    let mut attributes = SecurityAttributes {
        length: size_of::<SecurityAttributes>() as u32,
        descriptor: descriptor.0,
        inherit_handle: 0,
    };
    let mut options = ServerOptions::new();
    options
        .first_pipe_instance(first)
        .reject_remote_clients(true);
    // SAFETY: the pointer is to a whole SECURITY_ATTRIBUTES. It and its descriptor live through the
    // call, and Windows keeps a copy of its own.
    unsafe {
        options.create_with_security_attributes_raw(name, ptr::from_mut(&mut attributes).cast())
    }
}

/// The security descriptor that `text` describes in the language of Windows for them (SDDL).
fn security_descriptor(text: &str) -> io::Result<LocalMemory> {
    let text: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    let mut descriptor = ptr::null_mut();
    // SAFETY: the text ends with a zero, the out pointer is valid, and the null pointer is the
    // documented "no length".
    succeeded(unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text.as_ptr(),
            SDDL_REVISION,
            &mut descriptor,
            ptr::null_mut(),
        )
    })?;
    Ok(LocalMemory(descriptor))
}

/// The SID of the user of this process.
fn current_user() -> io::Result<String> {
    let mut token = ptr::null_mut();
    // SAFETY: the handle of the own process is always valid and needs no close, and the out pointer
    // is valid.
    succeeded(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) })?;
    // SAFETY: the call above opened this handle, and nothing else owns it.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };

    // A TOKEN_USER is a pointer to a SID and a number, and the call puts the SID behind them. A SID
    // has 68 bytes at most, so 128 bytes hold it all. The words align the pointer.
    let mut information = [0_u64; 16];
    let mut length = 0;
    // SAFETY: the token is open, and the pointer and the length give the whole buffer.
    succeeded(unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TOKEN_USER,
            information.as_mut_ptr().cast(),
            size_of_val(&information) as u32,
            &mut length,
        )
    })?;
    // SAFETY: the call succeeded, so the buffer begins with a TOKEN_USER, whose first member is the
    // pointer to the SID. The buffer is aligned for it, and it lives through the read of the text.
    unsafe { sid_text(information.as_ptr().cast::<*mut c_void>().read()) }
}

/// The SID of the owner of `pipe`.
fn owner(pipe: &impl AsRawHandle) -> io::Result<String> {
    let mut owner = ptr::null_mut();
    let mut descriptor = ptr::null_mut();
    // SAFETY: the handle is open for as long as `pipe` lives, the two out pointers are valid, and
    // the null pointers are the documented "not wanted".
    let error = unsafe {
        GetSecurityInfo(
            pipe.as_raw_handle(),
            KERNEL_OBJECT,
            OWNER_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    if error != 0 {
        return Err(io::Error::from_raw_os_error(error as i32));
    }
    // The owner is a pointer into this memory.
    let _descriptor = LocalMemory(descriptor);
    if owner.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the pipe has no owner",
        ));
    }
    // SAFETY: the call succeeded, so this is a valid SID, and its memory lives to the end of this
    // function.
    unsafe { sid_text(owner) }
}

/// The text of a SID, such as `S-1-5-21-1-2-3-1001`.
///
/// # Safety
///
/// `sid` must point to a valid SID.
unsafe fn sid_text(sid: *mut c_void) -> io::Result<String> {
    let mut text = ptr::null_mut();
    // SAFETY: the caller gives a valid SID, and the out pointer is valid.
    succeeded(unsafe { ConvertSidToStringSidW(sid, &mut text) })?;
    let _memory = LocalMemory(text.cast());
    let mut length = 0;
    // SAFETY: the text ends with a zero, and no read goes behind it.
    while unsafe { text.add(length).read() } != 0 {
        length += 1;
    }
    // SAFETY: the loop above read each of these characters, and the memory lives to the end of this
    // function.
    let text = unsafe { slice::from_raw_parts(text, length) };
    String::from_utf16(text).map_err(io::Error::other)
}

/// The result of a Win32 call that gives 0 when it fails.
fn succeeded(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::local::tests::{failure, new_instance, run};

    /// `DACL_SECURITY_INFORMATION` of `winnt.h`.
    const ACCESS_INFORMATION: u32 = 0x4;

    #[link(name = "Advapi32")]
    extern "system" {
        fn ConvertSecurityDescriptorToStringSecurityDescriptorW(
            descriptor: *mut c_void,
            revision: u32,
            information: u32,
            text: *mut *mut u16,
            length: *mut u32,
        ) -> i32;
    }

    /// The security descriptor of `pipe` with the access list that Windows keeps for it.
    fn access_of(pipe: &NamedPipeServer) -> LocalMemory {
        let mut descriptor = ptr::null_mut();
        // SAFETY: as in `owner`.
        let error = unsafe {
            GetSecurityInfo(
                pipe.as_raw_handle(),
                KERNEL_OBJECT,
                ACCESS_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut descriptor,
            )
        };
        assert_eq!(error, 0);
        LocalMemory(descriptor)
    }

    /// The entries of the access list of `descriptor`, as text.
    fn entries(descriptor: &LocalMemory) -> String {
        let mut text = ptr::null_mut();
        let mut length = 0;
        // SAFETY: the descriptor is valid, and so are the two out pointers.
        succeeded(unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor.0,
                SDDL_REVISION,
                ACCESS_INFORMATION,
                &mut text,
                &mut length,
            )
        })
        .expect("a descriptor has a text");
        let _memory = LocalMemory(text.cast());
        // SAFETY: the call gave this text and its length.
        let text = unsafe { slice::from_raw_parts(text, length as usize) };
        let text = String::from_utf16_lossy(text);
        let first = text.find('(').expect("the list has an entry");
        text[first..].trim_end_matches('\0').to_owned()
    }

    #[test]
    fn the_pipe_belongs_to_this_user_who_alone_can_open_it() {
        run(async {
            let user = current_user().expect("a process has a user");
            assert!(user.starts_with("S-1-"), "{user}");

            let listener = Listener::bind(&new_instance()).expect("the name is free");
            assert_eq!(owner(&listener.waiting).expect("it has an owner"), user);
            // Windows writes the SIDs of some accounts as two letters, so both texts come from it. It
            // also turns the general access of `create` into the one for files, `FA`.
            let expected =
                security_descriptor(&format!("D:P(A;;FA;;;{user})")).expect("it is valid");
            assert_eq!(entries(&access_of(&listener.waiting)), entries(&expected));
        });
    }

    #[test]
    fn a_listener_does_not_join_a_pipe_that_another_program_made() {
        run(async {
            let instance = new_instance();
            let _other = ServerOptions::new()
                .create(pipe_name(&instance))
                .expect("the name is free");
            assert_eq!(
                failure(Listener::bind(&instance)),
                Some(io::ErrorKind::AddrInUse)
            );
        });
    }
}
