// The lines that the Apple worker writes to stdout, the setup of stdout, and the diagnostics on
// stderr. `Worker.swift` describes the protocol.

import CoreMedia
import Foundation

/// The `code` of a `failed` line. `Worker.swift` explains each one.
enum FailureCode: String {
    case invalidArguments
    case stdoutSetupFailed
    case readFailed
    case invalidAudio
    case recognitionFailed
    case speechUnavailable
    case unsupportedLocale
    case assetInstallFailed
    case assetsNotInstalled
}

/// A failure that ends a recognition.
struct Failure: Error {
    let code: FailureCode
    let detail: String
}

/// Writes the lines of the protocol to the descriptor of the protocol.
///
/// The results of the transcriber and the main task write from different threads, so a lock keeps
/// each line whole. After the last line, `finished`, `failed` or the line of `--version` or
/// `--probe`, the output writes nothing more.
final class ProtocolOutput: @unchecked Sendable {
    private let descriptor: Int32
    private let lock = NSLock()
    /// Guarded by `lock`.
    private var closed = false

    private init(descriptor: Int32) {
        self.descriptor = descriptor
    }

    /// Gives the protocol a copy of descriptor 1, and then points descriptor 1 at stderr. When a
    /// step fails, writes `failed` with `stdoutSetupFailed` to the descriptor that still reaches
    /// stdout, and exits.
    ///
    /// The copy has close-on-exec, so a program that the frameworks start does not get it. Its
    /// number is 3 or more, so it never takes the number of a standard descriptor that was closed
    /// when the worker started.
    static func setUp() -> ProtocolOutput {
        let copy = fcntl(STDOUT_FILENO, F_DUPFD_CLOEXEC, 3)
        if copy == -1 {
            let error = errnoText()
            ProtocolOutput(descriptor: STDOUT_FILENO).fail(
                .stdoutSetupFailed, "stdout cannot be copied: \(error)")
        }
        while dup2(STDERR_FILENO, STDOUT_FILENO) == -1 {
            if errno == EINTR {
                continue
            }
            let error = errnoText()
            ProtocolOutput(descriptor: copy).fail(
                .stdoutSetupFailed, "descriptor 1 cannot be pointed at stderr: \(error)")
        }
        return ProtocolOutput(descriptor: copy)
    }

    /// Writes one line, unless the last line has been written.
    func line(_ text: String) {
        lock.lock()
        defer { lock.unlock() }
        if !closed {
            write(text)
        }
    }

    /// Writes the last line. The caller then ends the process.
    func last(_ text: String) {
        lock.lock()
        defer { lock.unlock() }
        if !closed {
            closed = true
            write(text)
        }
    }

    /// Writes `failed` as the last line, and exits with 1.
    func fail(_ code: FailureCode, _ detail: String) -> Never {
        diagnostic("\(code.rawValue): \(detail)")
        last(#"{"kind":"failed","code":\#(jsonString(code.rawValue)),"detail":\#(jsonString(detail))}"#)
        end(1)
    }

    func fail(_ failure: Failure) -> Never {
        fail(failure.code, failure.detail)
    }

    /// Writes `text` and a line feed with `write(2)`, again after a short write or an interrupt.
    /// A failed write ends the process with 2, because no line can reach the parent any more.
    private func write(_ text: String) {
        if let error = writeAll(descriptor, Array((text + "\n").utf8)) {
            diagnostic("stdout failed: \(error)")
            end(2)
        }
    }
}

/// Writes a diagnostic line to stderr. The parent keeps the end of stderr for the report of a
/// failure (ADR 085). A failed write is ignored: stderr is the last channel the worker has.
func diagnostic(_ message: String) {
    _ = writeAll(STDERR_FILENO, Array("quipclip-speech-apple: \(message)\n".utf8))
}

/// Writes all of `bytes` to `descriptor` with `write(2)`, again after a short write or an
/// interrupt. Returns the error of a write that failed, or nil.
private func writeAll(_ descriptor: Int32, _ bytes: [UInt8]) -> String? {
    var offset = 0
    while offset < bytes.count {
        let written = bytes.withUnsafeBytes { buffer in
            Darwin.write(descriptor, buffer.baseAddress! + offset, buffer.count - offset)
        }
        if written > 0 {
            offset += written
        } else if written == -1 && errno == EINTR {
            continue
        } else {
            return written == -1 ? errnoText() : "write(2) wrote nothing"
        }
    }
    return nil
}

/// The text of the current `errno`.
func errnoText() -> String {
    let code = errno
    return "\(String(cString: strerror(code))) (errno \(code))"
}

/// A JSON string. It escapes the quote, the backslash and each control character, and writes every
/// other character as UTF-8.
func jsonString(_ text: String) -> String {
    var result = "\""
    for scalar in text.unicodeScalars {
        switch scalar {
        case "\"": result += "\\\""
        case "\\": result += "\\\\"
        case "\n": result += "\\n"
        case "\r": result += "\\r"
        case "\t": result += "\\t"
        case _ where scalar.value < 0x20:
            result += String(format: "\\u%04x", scalar.value)
        default:
            result.unicodeScalars.append(scalar)
        }
    }
    result += "\""
    return result
}

/// The seconds of `samples` samples at 16000 Hz, as a JSON number.
///
/// One sample is exactly 0.0000625 s, so each count has a finite decimal form with at most seven
/// digits after the point. The worker writes that form, with no trailing zero, as the transcribe
/// worker does.
func seconds(samples: UInt64) -> String {
    let whole = samples / 16_000
    let fraction = samples % 16_000
    if fraction == 0 {
        return String(whole)
    }
    // fraction / 16000 = fraction * 625 / 10^7.
    var digits = String(fraction * 625)
    digits = String(repeating: "0", count: 7 - digits.count) + digits
    while digits.hasSuffix("0") {
        digits.removeLast()
    }
    return "\(whole).\(digits)"
}

/// A time of the analyzer as a JSON number of seconds, or nil when the time is not a finite
/// number.
///
/// A time of the analyzer is a `CMTime` with a timescale of its own. The worker writes the
/// shortest decimal form of the nearest double, which a parser reads back as the same double.
func seconds(_ time: CMTime) -> Double? {
    guard time.isNumeric else {
        return nil
    }
    let value = CMTimeGetSeconds(time)
    return value.isFinite ? value : nil
}

/// A finite double as a JSON number.
func jsonNumber(_ value: Double) -> String {
    precondition(value.isFinite, "JSON has no number for \(value)")
    return "\(value)"
}
