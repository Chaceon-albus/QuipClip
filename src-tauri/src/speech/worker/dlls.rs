//! The load of the DLLs of transcribe.cpp on Windows (ADR 092, "The load"). On macOS the library is
//! a part of the executable.

use std::ffi::c_void;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use transcribe_cpp::DeviceType;

use super::failure::{Failure, LIBRARY_LOAD_FAILED};
use super::library::install_log_sink;

/// The library. `build.rs` delays the import of the same name.
const LIBRARY: &str = "transcribe.dll";

/// Loads [`LIBRARY`] and the backend modules, and checks that there is a CPU device: the VAD needs
/// it, and each recognition can fall back to it. A failure gives `libraryLoadFailed`.
///
/// Nothing may call the library before this. The executable imports the DLL with a delayed load, so
/// a call without the DLL ends the process. Each command of the worker calls this first. The first
/// call does the work, and a later call, as in the tests, gives the same result.
pub(super) fn load() -> Result<(), Failure> {
    static LOADED: OnceLock<Result<(), String>> = OnceLock::new();
    LOADED
        .get_or_init(load_library_and_backends)
        .clone()
        .map_err(|detail| Failure::new(LIBRARY_LOAD_FAILED, detail))
}

fn load_library_and_backends() -> Result<(), String> {
    let library = folder()?.join(LIBRARY);
    load_dll(&library)
        .map_err(|error| format!("{} cannot be loaded: {error}", library.display()))?;
    install_log_sink();
    // ggml looks for its backends beside the library. It loads the Vulkan module, and the CPU module
    // that fits the processor. When the Vulkan module cannot be loaded, because the computer has no
    // Vulkan driver, ggml says nothing and continues with the CPU.
    transcribe_cpp::init_backends_default()
        .map_err(|error| format!("the backends of the library cannot be loaded: {error}"))?;
    if !transcribe_cpp::devices()
        .iter()
        .any(|device| device.device_type == DeviceType::Cpu)
    {
        return Err("the library has no CPU device, so no CPU module could be loaded".to_owned());
    }
    Ok(())
}

/// The folder of the DLLs: `speech` beside the executable, where the bundle has them.
#[cfg(not(test))]
fn folder() -> Result<PathBuf, String> {
    let executable = std::env::current_exe()
        .map_err(|error| format!("the path of the executable cannot be read: {error}"))?;
    let folder = executable
        .parent()
        .ok_or_else(|| format!("{} has no folder", executable.display()))?;
    Ok(folder.join("speech"))
}

/// The folder of the DLLs in the tests: the output of the build of the sys crate (`build.rs`),
/// because the executable of the tests has no folder `speech` beside it.
#[cfg(test)]
fn folder() -> Result<PathBuf, String> {
    Ok(PathBuf::from(env!("QUIPCLIP_SPEECH_LIBRARY_DIR")))
}

/// Loads the DLL at `path`, a full path, and keeps it for the life of the process.
///
/// Windows looks for the DLLs that this one imports only in its folder and in the system folder.
/// The delayed import of the executable later asks for the DLL by its name, and gets the module
/// that is already in the process.
fn load_dll(path: &Path) -> io::Result<()> {
    const LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR: u32 = 0x0100;
    const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0800;
    const SEM_FAILCRITICALERRORS: u32 = 0x0001;
    #[link(name = "Kernel32")]
    extern "system" {
        fn GetErrorMode() -> u32;
        fn SetErrorMode(mode: u32) -> u32;
        fn SetDllDirectoryW(folder: *const u16) -> i32;
        fn LoadLibraryExW(name: *const u16, reserved: *mut c_void, flags: u32) -> *mut c_void;
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: the two calls only read and write the error mode of the process.
    //
    // For a damaged DLL, Windows shows a dialog and waits for an answer, unless the error mode has
    // this flag. The worker has no window, so the recognition would wait behind a dialog that the
    // user cannot understand. The flag stays set, because a driver can load a DLL later.
    unsafe { SetErrorMode(GetErrorMode() | SEM_FAILCRITICALERRORS) };
    // ggml loads its modules with a plain `LoadLibraryW`, and Windows then uses the default search
    // for the DLLs that they import, such as `vulkan-1.dll`. That search includes the current
    // folder. The worker has the one of QuipClip, which can be the folder of a video, and a DLL
    // there must not run. An empty name removes the current folder from the search.
    //
    // SAFETY: the name is a NUL-terminated UTF-16 string, and the call copies it.
    if unsafe { SetDllDirectoryW([0_u16].as_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the name is a NUL-terminated UTF-16 string that lives through the call, and the
    // reserved argument is null. The DLL is the one of the bundle, and its initializers are part of
    // the library that this executable was built with.
    let module = unsafe {
        LoadLibraryExW(
            wide.as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    };
    if module.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
