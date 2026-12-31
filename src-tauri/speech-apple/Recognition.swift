// A recognition of the audio of stdin with SpeechAnalyzer and SpeechTranscriber (ADR 085).
//
// # The time line
//
// A time of the protocol is a time from the first sample of stdin. The worker gives the analyzer
// one contiguous stream: each input has no start time of its own, so the analyzer puts it right
// after the input before it, and the first input at time zero. The times of the results are
// therefore times of the audio that the worker gave, and not times of the clock. A pause of the
// parent, or a slow analyzer, changes no time.
//
// The analyzer can want another format than the format of stdin. The worker then converts each
// chunk with one `AVAudioConverter` for the whole stream, with the prime method `normal`, which
// gives no latency at the output, and at the end of stdin it takes the last frames out of the
// converter. A conversion without a change of the sample rate gives one frame for each sample, so
// no time moves. On macOS 27.3 the analyzer wants 16-bit integers at 16000 Hz, so the conversion
// changes only the sample format. At the end of stdin the worker checks the time of the last
// sample that the analyzer took against the count of the samples of stdin (`checkTimeLine`).
//
// # The memory
//
// The analyzer asks for the next input when it is ready for it, and only then does the worker
// read one more chunk of stdin. A chunk is at most one second of audio. One read of a pipe can
// give less, such as 4,096 bytes, which is 64 ms. The worker therefore keeps one chunk and the
// output of its conversion, and the parent waits on the pipe while the analyzer is behind.

import AVFoundation
import CoreMedia
import Foundation
import Speech

extension Worker {
    /// Recognizes the audio of stdin in the locale of ADR 085 with `localeIdentifier`, writes the
    /// lines of the protocol, and exits. With `localOnly`, it downloads nothing: it fails with
    /// `assetsNotInstalled` when the assets of the locale need an installation.
    static func recognize(
        localeIdentifier: String, localOnly: Bool, output: ProtocolOutput
    ) async -> Never {
        guard SpeechTranscriber.isAvailable else {
            output.fail(.speechUnavailable, "SpeechTranscriber is not available on this Mac")
        }
        guard
            let locale = await SpeechTranscriber.supportedLocale(
                equivalentTo: Locale(identifier: localeIdentifier))
        else {
            output.fail(.unsupportedLocale, "SpeechTranscriber does not support \(localeIdentifier)")
        }
        // No reporting option: the transcriber gives only final results. The attribute option
        // gives each run of the text its time range in the audio.
        let transcriber = SpeechTranscriber(
            locale: locale,
            transcriptionOptions: [],
            reportingOptions: [],
            attributeOptions: [.audioTimeRange])

        // When the assets of the locale are not installed, macOS downloads and installs them
        // here, before the worker reads stdin. The request alone downloads nothing, so a
        // recognition with `localOnly` ends between the two.
        do {
            if let request = try await AssetInventory.assetInstallationRequest(
                supporting: [transcriber])
            {
                if localOnly {
                    output.fail(
                        .assetsNotInstalled,
                        "the assets of \(locale.identifier(.bcp47)) are not installed, and this "
                            + "recognition downloads nothing")
                }
                diagnostic("macOS installs the assets of \(locale.identifier(.bcp47))")
                try await request.downloadAndInstall()
            }
        } catch {
            output.fail(
                .assetInstallFailed,
                "the assets of \(locale.identifier(.bcp47)) cannot be installed: \(error)")
        }

        guard
            let analyzerFormat = await SpeechAnalyzer.bestAvailableAudioFormat(
                compatibleWith: [transcriber], considering: AudioInput.format)
        else {
            output.fail(.recognitionFailed, "the analyzer has no audio format for the transcriber")
        }
        let input: AudioInput
        do {
            input = try AudioInput(analyzerFormat: analyzerFormat)
        } catch {
            output.fail(error)
        }
        diagnostic(
            "locale \(locale.identifier(.bcp47)), analyzer format \(describe(analyzerFormat)), "
                + (input.converts ? "converted from 32-bit float" : "no conversion"))

        let analyzer = SpeechAnalyzer(modules: [transcriber])
        let results = Task.detached {
            await writeResults(of: transcriber, to: output, input: input)
        }
        let lastTime: CMTime?
        do {
            try await analyzer.prepareToAnalyze(in: analyzerFormat)
            lastTime = try await analyzer.analyzeSequence(
                AsyncStream(unfolding: { await input.next() }))
        } catch {
            output.fail(.recognitionFailed, "the analyzer failed: \(error)")
        }
        // A fault of stdin ends the input stream early, so it shows only here. The worker writes
        // the failure at once and exits, which ends the analysis. A cancel of the analyzer first
        // would end the results with a CancellationError, and that failure could come first.
        if let failure = input.failure {
            output.fail(failure)
        }
        let samples = input.samplesRead
        if let failure = checkTimeLine(lastSample: lastTime, samples: samples, input: input) {
            output.fail(failure)
        }
        do {
            if let lastTime {
                try await analyzer.finalizeAndFinish(through: lastTime)
            } else {
                // Stdin had no sample.
                try await analyzer.finalizeAndFinishThroughEndOfInput()
            }
        } catch {
            output.fail(.recognitionFailed, "the analyzer cannot finish: \(error)")
        }
        // The results of the transcriber end when the analyzer has finished.
        var summary = await results.value
        let lastSample = lastTime.flatMap(seconds).map { "at \(jsonNumber($0)) s" } ?? "none"
        diagnostic(
            "\(samples) samples (\(seconds(samples: samples)) s), the last sample \(lastSample), "
                + "\(summary.results) results, \(summary.segments) segments")
        summary.progress.finish(samples: samples)
        output.last(#"{"kind":"finished"}"#)
        end(0)
    }

    /// Checks that the analyzer took the audio of stdin on the time line of stdin, and gives the
    /// failure when it did not.
    ///
    /// `analyzeSequence` gives the time of the last sample that the analyzer took, or nil when it
    /// took none. After `samples` samples of stdin that time is `(samples - 1) / 16000` s. A
    /// conversion that changes the sample rate can round the count of its frames, so the check
    /// allows one sample at each of the two rates. A conversion of the sample format alone gives
    /// the exact time. Another time means that the times of the results are not times of stdin,
    /// or that the analyzer did not take all of the audio, so the recognition fails.
    static func checkTimeLine(lastSample: CMTime?, samples: UInt64, input: AudioInput) -> Failure? {
        guard samples > 0 else {
            return nil
        }
        let expected = Double(samples - 1) / 16_000
        guard let lastSample, let got = seconds(lastSample) else {
            return Failure(
                code: .recognitionFailed,
                detail: "the analyzer took none of the \(samples) samples of stdin")
        }
        let tolerance = 1 / input.analyzerRate + 1 / 16_000
        if abs(got - expected) > tolerance {
            return Failure(
                code: .recognitionFailed,
                detail: "the last of \(samples) samples is at \(jsonNumber(expected)) s on the time "
                    + "line of stdin, and at \(jsonNumber(got)) s for the analyzer")
        }
        return nil
    }

    /// What `writeResults` did.
    struct ResultsSummary: Sendable {
        var progress: ProgressWriter
        var results = 0
        var segments = 0
    }

    /// Writes a `segment` line for each final result with text, and `progress` lines, until the
    /// results end. A failure of the transcriber ends the worker.
    static func writeResults(
        of transcriber: SpeechTranscriber, to output: ProtocolOutput, input: AudioInput
    ) async -> ResultsSummary {
        var summary = ResultsSummary(progress: ProgressWriter(output: output))
        do {
            for try await result in transcriber.results {
                // With no reporting option every result is final. A volatile result would be
                // replaced by a later result, so it gives no line.
                guard result.isFinal else {
                    continue
                }
                summary.results += 1
                if let line = try segmentLine(result) {
                    output.line(line)
                    summary.segments += 1
                }
                // The transcriber gives no later result that starts before this time, so each
                // segment line after this progress line starts at or after it.
                if let finalized = seconds(result.resultsFinalizationTime) {
                    summary.progress.advance(to: finalized, samplesRead: input.samplesRead)
                }
            }
        } catch let failure as Failure {
            output.fail(failure)
        } catch {
            output.fail(.recognitionFailed, "the transcriber failed: \(error)")
        }
        return summary
    }

    /// The `segment` line of a final result, or nil when its text is empty or only white space.
    static func segmentLine(_ result: SpeechTranscriber.Result) throws(Failure) -> String? {
        let text = String(result.text.characters)
        if text.allSatisfy(\.isWhitespace) {
            return nil
        }
        guard let start = seconds(result.range.start), let end = seconds(result.range.end),
            start >= 0, end >= start
        else {
            throw Failure(
                code: .recognitionFailed,
                detail: "the result \(jsonString(text)) has no valid time range")
        }
        var spans: [String] = []
        // Each run gives its own span. The view of the runs by one attribute,
        // `runs[\.audioTimeRange]`, would join next runs that have the same time range.
        for run in result.text.runs {
            // A run with no time range, or with a time range that is not a valid range of the
            // audio, is part of the text and of no span.
            guard let timeRange = run.audioTimeRange, let spanStart = seconds(timeRange.start),
                let spanEnd = seconds(timeRange.end), spanStart >= 0, spanEnd >= spanStart
            else {
                continue
            }
            let spanText = String(result.text[run.range].characters)
            spans.append(
                #"{"start":\#(jsonNumber(spanStart)),"end":\#(jsonNumber(spanEnd)),"text":\#(jsonString(spanText))}"#
            )
        }
        var line =
            #"{"kind":"segment","start":\#(jsonNumber(start)),"end":\#(jsonNumber(end)),"text":\#(jsonString(text))"#
        if !spans.isEmpty {
            line += #","spans":[\#(spans.joined(separator: ","))]"#
        }
        return line + "}"
    }
}

/// The `progress` lines of a recognition.
///
/// Each line is later than the line before it, and no line is later than the audio that the
/// worker has read. While the results come, `advance` writes a line at most every 250 ms of the
/// clock, so at most four each second. The 250 ms count from the end of the last write, so a
/// write that waits on a full pipe does not let the next line through at once. `finish` writes
/// the last line, the exact end of the audio of stdin, after the results end. That line is free
/// of the 250 ms limit, so it can come right after the line before it.
struct ProgressWriter: Sendable {
    static let interval = Duration.milliseconds(250)

    let output: ProtocolOutput
    private var written: Double?
    private var lastWrite: ContinuousClock.Instant?

    init(output: ProtocolOutput) {
        self.output = output
    }

    /// Writes `progress` for `seconds`, limited to the end of the `samplesRead` samples of stdin
    /// read so far. It writes nothing for a negative time, for a time that is not later than the
    /// last line, or when the last write ended less than `interval` ago.
    mutating func advance(to seconds: Double, samplesRead: UInt64) {
        guard seconds >= 0 else {
            return
        }
        let value = min(seconds, Double(samplesRead) / 16_000)
        if let written, value <= written {
            return
        }
        if let lastWrite, ContinuousClock.now - lastWrite < Self.interval {
            return
        }
        output.line(#"{"kind":"progress","seconds":\#(jsonNumber(value))}"#)
        // Both fields change only after the line is out, so they describe the last line written.
        written = value
        lastWrite = ContinuousClock.now
    }

    /// Writes `progress` for the end of the audio, `samples` samples, with no limit of time.
    ///
    /// `advance` writes no time later than the samples read, so no line is later than the end.
    /// When the last line already has the value of the end, a second line with the same value
    /// would not be later than it, so `finish` writes nothing. The last `progress` line therefore
    /// always has the value of the end.
    mutating func finish(samples: UInt64) {
        let end = Double(samples) / 16_000
        if let written, written >= end {
            return
        }
        output.line(#"{"kind":"progress","seconds":\#(seconds(samples: samples))}"#)
        written = end
    }
}

/// The audio of stdin as the input of the analyzer.
///
/// The analyzer calls `next` for each input, one call at a time. A blocking read must not hold a
/// thread of the cooperative pool of Swift, so each call reads on a serial queue of its own. All
/// the state below is confined to that queue, except `publishedSamples`, which has a lock.
final class AudioInput: @unchecked Sendable {
    /// The format of stdin.
    static let format = AVAudioFormat(
        commonFormat: .pcmFormatFloat32, sampleRate: 16_000, channels: 1, interleaved: false)!

    /// The bytes of one sample.
    private static let sampleBytes = 4

    /// The most bytes of one read: one second of audio. A read of a pipe can give fewer bytes.
    private static let chunkBytes = 16_000 * sampleBytes

    private let queue = DispatchQueue(label: "io.github.capric98.quipclip.speech-apple.stdin")
    private let analyzerFormat: AVAudioFormat
    /// Nil when the analyzer takes the format of stdin.
    private let converter: AVAudioConverter?
    private var bytes = [UInt8](repeating: 0, count: AudioInput.chunkBytes)
    /// The bytes at the start of `bytes` that are the start of a sample from the last read.
    private var carried = 0
    /// The samples read so far.
    private var samples: UInt64 = 0
    /// A copy of `samples` for `samplesRead`. Only the queue writes it, and only with the lock.
    private var publishedSamples: UInt64 = 0
    private let countLock = NSLock()
    /// The inputs that the analyzer has not taken yet, from one chunk.
    private var pending: [AnalyzerInput] = []
    private var ended = false
    private var stoppedBy: Failure?

    init(analyzerFormat: AVAudioFormat) throws(Failure) {
        self.analyzerFormat = analyzerFormat
        if analyzerFormat == Self.format {
            converter = nil
        } else {
            guard let converter = AVAudioConverter(from: Self.format, to: analyzerFormat) else {
                throw Failure(
                    code: .recognitionFailed,
                    detail: "no converter from 32-bit float to \(describe(analyzerFormat))")
            }
            converter.primeMethod = .normal
            self.converter = converter
        }
    }

    /// Whether the audio is converted for the analyzer.
    var converts: Bool { converter != nil }

    /// The sample rate of the audio that the analyzer takes.
    var analyzerRate: Double { analyzerFormat.sampleRate }

    /// The fault of stdin that ended the input, if any.
    var failure: Failure? { queue.sync { stoppedBy } }

    /// The count of the samples read so far.
    ///
    /// The writer of the results reads it while a read of stdin can hold the queue, so the count
    /// has a lock of its own and a reader never waits for stdin.
    var samplesRead: UInt64 { countLock.withLock { publishedSamples } }

    /// The next input, or nil at the end of stdin or after a fault.
    func next() async -> AnalyzerInput? {
        await withCheckedContinuation { continuation in
            queue.async {
                continuation.resume(returning: self.produce())
            }
        }
    }

    private func produce() -> AnalyzerInput? {
        while pending.isEmpty && !ended {
            do {
                if let chunk = try readChunk() {
                    pending = try convert(chunk)
                } else {
                    ended = true
                    pending = try convert(nil)
                }
            } catch {
                stoppedBy = error
                ended = true
                pending = []
            }
        }
        return pending.isEmpty ? nil : pending.removeFirst()
    }

    /// Reads the next samples, at least one and at most one second of audio, or gives nil at the
    /// end of stdin. The chunk has the samples of one read, so a pipe can give a shorter chunk.
    /// The rules are the rules of `input.rs` of the transcribe worker: stdin that ends inside a
    /// sample and a sample that is not finite give `invalidAudio`, and a read error gives
    /// `readFailed`.
    private func readChunk() throws(Failure) -> AVAudioPCMBuffer? {
        while true {
            let count = bytes.withUnsafeMutableBytes { buffer in
                Darwin.read(STDIN_FILENO, buffer.baseAddress! + carried, buffer.count - carried)
            }
            if count == -1 {
                if errno == EINTR {
                    continue
                }
                throw Failure(
                    code: .readFailed,
                    detail: "a read of stdin failed after \(samples) samples: \(errnoText())")
            }
            if count == 0 {
                if carried == 0 {
                    return nil
                }
                throw Failure(
                    code: .invalidAudio,
                    detail: "stdin ended after \(samples) samples and \(carried) bytes of one more")
            }
            let available = carried + count
            let whole = available / Self.sampleBytes
            if whole == 0 {
                carried = available
                continue
            }
            guard
                let chunk = AVAudioPCMBuffer(
                    pcmFormat: Self.format, frameCapacity: AVAudioFrameCount(whole))
            else {
                throw Failure(code: .recognitionFailed, detail: "no buffer for \(whole) samples")
            }
            let channel = chunk.floatChannelData![0]
            let notFinite: Int? = bytes.withUnsafeBytes { raw in
                for index in 0..<whole {
                    let bits = UInt32(
                        littleEndian: raw.loadUnaligned(
                            fromByteOffset: index * Self.sampleBytes, as: UInt32.self))
                    let sample = Float(bitPattern: bits)
                    if !sample.isFinite {
                        return index
                    }
                    channel[index] = sample
                }
                return nil
            }
            if let notFinite {
                throw Failure(
                    code: .invalidAudio,
                    detail: "sample \(samples + UInt64(notFinite)) is not finite")
            }
            chunk.frameLength = AVAudioFrameCount(whole)
            let used = whole * Self.sampleBytes
            for index in 0..<(available - used) {
                bytes[index] = bytes[used + index]
            }
            carried = available - used
            samples += UInt64(whole)
            let total = samples
            countLock.withLock { publishedSamples = total }
            return chunk
        }
    }

    /// The inputs of the analyzer for `chunk`, or for the end of stdin when `chunk` is nil.
    private func convert(_ chunk: AVAudioPCMBuffer?) throws(Failure) -> [AnalyzerInput] {
        guard let converter else {
            return chunk.map { [AnalyzerInput(buffer: $0)] } ?? []
        }
        let ratio = analyzerFormat.sampleRate / Self.format.sampleRate
        // The frames of the chunk at the rate of the analyzer, and room for the frames that the
        // converter keeps from the chunk before and gives at the end of stdin.
        let capacity =
            AVAudioFrameCount((Double(chunk?.frameLength ?? 0) * ratio).rounded(.up)) + 4_096
        let feed = ConverterFeed(chunk: chunk)
        var inputs: [AnalyzerInput] = []
        while true {
            guard let converted = AVAudioPCMBuffer(pcmFormat: analyzerFormat, frameCapacity: capacity)
            else {
                throw Failure(code: .recognitionFailed, detail: "no buffer for \(capacity) frames")
            }
            var error: NSError?
            let status = converter.convert(to: converted, error: &error) { _, inputStatus in
                feed.next(inputStatus)
            }
            if status == .error {
                throw Failure(
                    code: .recognitionFailed,
                    detail: "the conversion to \(describe(analyzerFormat)) failed: "
                        + (error.map { "\($0)" } ?? "no detail"))
            }
            if converted.frameLength > 0 {
                inputs.append(AnalyzerInput(buffer: converted))
            }
            // `haveData` means that the converter gave all the frames that the buffer can hold.
            // It does not tell whether the converter has more output, so the loop asks again.
            // When it has none, the next call gives no frames and another status, because the
            // feed then gives no data or the end of the stream.
            if status != .haveData {
                return inputs
            }
        }
    }
}

/// The input of one `convert` call of `AudioInput`: the chunk once, then no data, or the end of
/// the stream when there is no chunk.
///
/// The macOS 26 SDKs declare the input block of `AVAudioConverter` as `@Sendable`, so the block
/// cannot capture a mutable local variable or a buffer. The macOS 27 SDK declares the block as
/// non-escaping: the converter calls it only during `convert`. `AudioInput` calls `convert` only on
/// its serial queue, so no two calls of the block overlap, and the feed needs no lock.
private final class ConverterFeed: @unchecked Sendable {
    private var chunk: AVAudioPCMBuffer?
    private let endOfStream: Bool

    init(chunk: AVAudioPCMBuffer?) {
        self.chunk = chunk
        endOfStream = chunk == nil
    }

    func next(_ status: UnsafeMutablePointer<AVAudioConverterInputStatus>) -> AVAudioBuffer? {
        if let chunk {
            self.chunk = nil
            status.pointee = .haveData
            return chunk
        }
        status.pointee = endOfStream ? .endOfStream : .noDataNow
        return nil
    }
}

/// A short description of an audio format for a diagnostic.
func describe(_ format: AVAudioFormat) -> String {
    let sample: String
    switch format.commonFormat {
    case .pcmFormatFloat32: sample = "32-bit float"
    case .pcmFormatFloat64: sample = "64-bit float"
    case .pcmFormatInt16: sample = "16-bit integer"
    case .pcmFormatInt32: sample = "32-bit integer"
    default: sample = "other samples"
    }
    return "\(sample), \(format.channelCount) channels, \(format.sampleRate) Hz"
}
