# The toolchain file for the build of transcribe.cpp with MSVC (ADR 092, "The library").
# `.cargo/config.toml` in the root of the repository gives it to the `cmake` crate.
#
# CMake reads a toolchain file only when it configures a new build folder. After a change here, run
# `cargo clean -p transcribe-cpp-sys`, and again with `--release` for a release build.

# The source of transcribe.cpp is UTF-8 with no byte order mark, and MSVC reads such a file in the
# code page of the system. With the code page 936 of Simplified Chinese, it does not compile.
add_compile_options("$<$<COMPILE_LANGUAGE:C,CXX>:/utf-8>")

# The DLLs get a static copy of the C++ runtime (vcruntime and the STL), so they do not need the
# Visual C++ Redistributable, which a new Windows does not have.
set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded")

# But they use the C runtime of Windows, the UCRT, as a DLL. The executable of QuipClip uses the same
# one, so the executable and each DLL share one table of file descriptors and one environment. The
# transcribe worker needs both: it points descriptor 1 at stderr, and it removes variables that the
# library reads.
foreach(kind IN ITEMS SHARED MODULE EXE)
  set(CMAKE_${kind}_LINKER_FLAGS_INIT "/NODEFAULTLIB:libucrt.lib /DEFAULTLIB:ucrt.lib")
endforeach()
