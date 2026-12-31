// quipclip-speech-apple, the Apple worker of QuipClip (ADR 085, "The workers").
//
// A recognition with the engine `appleSpeech` runs in this child process, so that a failure of
// the Speech framework stops the worker and not QuipClip. QuipClip starts the worker only on
// macOS 26.0 or later. build.rs compiles this directory with `swiftc` of the macOS SDK and embeds
// `Info.plist` in the executable.
//
// The worker never asks for the authorization of speech recognition. It calls nothing that asks,
// such as `SFSpeechRecognizer.requestAuthorization`.
//
// # The command line
//
// The worker takes one argument, and a locale can have `--local-only` after it:
//
// - `--version` writes one line of plain text, `quipclip-speech-apple <version>`, and exits with
//   0. The version is the version of QuipClip that build.rs compiled the worker for. The check of
//   the bundle reads this line (ADR 085, "Checks of the bundle").
// - `--probe` writes one probe line and exits with 0. It downloads nothing and asks for nothing.
// - `zh-CN`, `en-US` or `ja-JP` recognizes the audio of stdin in that locale. When the assets of
//   the locale are not installed, macOS downloads them first.
// - A locale and then `--local-only` does the same and downloads nothing. When the assets of the
//   locale need an installation, it gives `assetsNotInstalled`.
//
// Any other argument, another second argument, or no argument gives `invalidArguments`.
//
// # The probe line
//
//     {"kind":"probe","available":true,"locales":[
//       {"locale":"zh-CN","supported":true,"installed":true},
//       {"locale":"en-US","supported":true,"installed":false},
//       {"locale":"ja-JP","supported":false,"installed":false}]}
//
// on one line, with no space. `available` is `SpeechTranscriber.isAvailable`. `locales` holds
// the three locales of ADR 085, always in this order. `supported` is true when
// `SpeechTranscriber.supportedLocale(equivalentTo:)` gives a locale, and `installed` is true when
// `SpeechTranscriber.installedLocales` holds that equivalent locale. A locale that is not
// supported is not installed. The worker writes no other field. `appleSpeech` is available when
// `available` is true and at least one locale is `supported` (ADR 085, "The engines").
//
// # The protocol of a recognition
//
// Stdin carries 32-bit float samples, little-endian, mono, at 16000 Hz, with no header, until it
// closes. Stdout carries one JSON object on each line, with the fields in this order:
//
// - `{"kind":"segment","start":s,"end":s,"text":"…","spans":[{"start":s,"end":s,"text":"…"},…]}`
//   for each final result of the transcriber. `start` and `end` are the time range of the result.
//   `text` is the whole text of the result, with no change. `spans` holds one span for each run of
//   the text that has an audio time range, in the order of the text. A run with no time range,
//   such as punctuation that the transcriber added, is part of `text` and of no span. When no run
//   has a time range, the line has no `spans` field.
// - `{"kind":"progress","seconds":s}`: the analyzer has finished the audio up to there.
// - `{"kind":"finished"}`: the last line of a recognition that worked.
// - `{"kind":"failed","code":"…","detail":"…"}`: the last line of a recognition that failed.
//
// A time is in seconds from the first sample of stdin (see `Recognition.swift`). A result whose
// text is empty or only white space gives no `segment` line. The transcriber gives such a result
// for audio with no speech, and the transcribe worker also writes no segment with no text.
//
// Only the lines of the protocol go to stdout. Before it reads the command line, the worker gives
// the protocol a copy of descriptor 1 with close-on-exec, and points descriptor 1 at the file of
// descriptor 2, as the transcribe worker does. A message that a framework prints to stdout then
// goes to stderr. When either step fails, the worker writes `failed` with `stdoutSetupFailed` to
// the descriptor that still reaches stdout. The diagnostics of the worker go to stderr.
//
// # The failure codes
//
// The codes that the transcribe worker also has mean the same thing here:
//
// - `invalidArguments`: the command line has another form than those above.
// - `stdoutSetupFailed`: descriptor 1 cannot be copied, or it cannot be pointed at stderr.
// - `readFailed`: a read of stdin failed.
// - `invalidAudio`: stdin ended inside a sample, or a sample is NaN or infinite.
// - `recognitionFailed`: the analyzer or the transcriber failed, the analyzer has no audio format
//   for the transcriber, the conversion of the audio failed, or a result has no valid time range.
//
// The codes of this worker only:
//
// - `speechUnavailable`: `SpeechTranscriber.isAvailable` is false.
// - `unsupportedLocale`: `SpeechTranscriber.supportedLocale(equivalentTo:)` gives no locale.
// - `assetInstallFailed`: macOS cannot install the assets of the locale.
// - `assetsNotInstalled`: the assets of the locale need an installation, and `--local-only` forbids
//   it.
//
// # The exit codes
//
// - 0: the last line of a recognition is `finished`, or `--version` or `--probe` wrote its line.
// - 1: the last line is `failed`.
// - 2: a write to stdout failed, for example because the parent closed the pipe. The worker
//   ignores `SIGPIPE`, so the write gives an error and not a signal. It writes nothing more to
//   stdout, and the last line can be any line.
//
// A crash of the worker or of a framework ends the worker with no last line.

import Foundation
import Speech

/// The locales of ADR 085, in the order of the probe line.
let workerLocales = ["zh-CN", "en-US", "ja-JP"]

/// The argument after a locale that forbids a download. `engine.rs` has the same text.
let localOnlyArgument = "--local-only"

@main
enum Worker {
    static func main() async {
        // A write to a closed pipe then fails with EPIPE, and the worker exits with 2.
        signal(SIGPIPE, SIG_IGN)
        let output = ProtocolOutput.setUp()
        let arguments = Array(CommandLine.arguments.dropFirst())
        let localOnly =
            arguments.count == 2 && workerLocales.contains(arguments[0])
            && arguments[1] == localOnlyArgument
        guard arguments.count == 1 || localOnly else {
            output.fail(
                .invalidArguments,
                "expected one argument, --version, --probe or a locale (\(workerLocales.joined(separator: ", "))), or a locale and \(localOnlyArgument), got \(arguments.count)"
            )
        }
        let argument = arguments[0]
        switch argument {
        case "--version":
            output.last("quipclip-speech-apple \(workerVersion)")
            end(0)
        case "--probe":
            await probe(output)
        case _ where workerLocales.contains(argument):
            await recognize(localeIdentifier: argument, localOnly: localOnly, output: output)
        default:
            output.fail(
                .invalidArguments,
                "the argument \"\(argument)\" is not --version, --probe or a locale (\(workerLocales.joined(separator: ", ")))"
            )
        }
    }

    /// Writes the probe line and exits.
    static func probe(_ output: ProtocolOutput) async -> Never {
        let available = SpeechTranscriber.isAvailable
        let installed = await SpeechTranscriber.installedLocales
        var entries: [String] = []
        for identifier in workerLocales {
            let equivalent = await SpeechTranscriber.supportedLocale(
                equivalentTo: Locale(identifier: identifier))
            let isInstalled = equivalent.map { locale in
                installed.contains { $0 == locale || $0.identifier(.bcp47) == locale.identifier(.bcp47) }
            } ?? false
            entries.append(
                #"{"locale":\#(jsonString(identifier)),"supported":\#(equivalent != nil),"installed":\#(isInstalled)}"#
            )
        }
        output.last(
            #"{"kind":"probe","available":\#(available),"locales":[\#(entries.joined(separator: ","))]}"#
        )
        end(0)
    }
}

/// Ends the process with `code`. The worker writes stdout and stderr with `write(2)` and keeps no
/// buffer, so it skips the handlers that `exit` runs. The threads of the Speech framework can still
/// run at this point, and a static destructor must not race with them.
func end(_ code: Int32) -> Never {
    _exit(code)
}
