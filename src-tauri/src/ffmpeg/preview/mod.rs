//! The remux windows of the preview of a container that the web view cannot open (ADR 046).
//!
//! - `arguments`: the command lines of a remux window and of its PCM process.
//! - `audio`: the PCM windows of the player of an audio source (ADR 109).
//! - `boxes`: the boxes of an MP4.
//! - `headers`: a new header inside a window, where the size of the pictures changes (ADR 103).
//! - `mp4`: whether the pictures of an MP4 change, so that it plays through windows (ADR 103).
//! - `registry`: the running windows, one for each lane, and the credit of the page.
//! - `stream`: the processes, the stdin writer of an FLV window, and the readers.

pub mod arguments;
pub mod audio;
pub mod boxes;
pub mod headers;
pub mod mp4;
pub mod registry;
pub mod stream;

pub use registry::{Lane, PreviewWindows};
