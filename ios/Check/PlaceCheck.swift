import AVFoundation
import XCTest

/// `ios/App/FilmedPlace.swift`, without the app.
final class PlaceCheck: XCTestCase {
    private let place = "+12.3456-098.7654+010.000/"

    func testAVideoLosesWhereItWasFilmedAndNothingElse() async throws {
        for (name, type) in [("a.mov", AVFileType.mov), ("b.mp4", .mp4)] {
            // Named as the app's copies are: without what they are.
            let file = URL.temporaryDirectory.appending(path: UUID().uuidString)
            try await film(file, type)
            let before = try await look(file, name)
            XCTAssert(before.said.contains { $0.contains("12.3456") }, "\(name) never said where")
            try await FilmedPlace.remove(from: file, named: name)
            let after = try await look(file, name)
            XCTAssertFalse(after.said.contains { $0.contains("12.3456") }, "\(name): \(after.said)")
            XCTAssertNil(try Data(contentsOf: file).range(of: Data("12.3456".utf8)), name)
            XCTAssertEqual(after.picture, before.picture, name)
            XCTAssertEqual(after.turned, before.turned, name)
            XCTAssertEqual(after.seconds, before.seconds, accuracy: 0.05, name)
            XCTAssertFalse(FileManager.default.fileExists(atPath: file.path + ".bare"))
        }
    }

    func testWhatIsNoVideoFailsAndStays() async throws {
        let file = URL.temporaryDirectory.appending(path: UUID().uuidString)
        try Data("no video".utf8).write(to: file)
        do {
            try await FilmedPlace.remove(from: file, named: "a.mov")
            XCTFail("it went through")
        } catch {}
        XCTAssertEqual(try Data(contentsOf: file), Data("no video".utf8))
    }

    private struct Look {
        var said: [String] = []
        var picture = Data()
        var turned = CGAffineTransform.identity
        var seconds = 0.0
    }

    private func look(_ file: URL, _ name: String) async throws -> Look {
        let kind = name.hasSuffix("mov") ? "video/quicktime" : "video/mp4"
        let video = AVURLAsset(url: file, options: [AVURLAssetOverrideMIMETypeKey: kind])
        var look = Look()
        var items = try await video.load(.metadata)
        for track in try await video.load(.tracks) {
            items += try await track.load(.metadata)
            if track.mediaType == .metadata { look.said += try timed(track, of: video) }
            guard track.mediaType == .video else { continue }
            look.turned = try await track.load(.preferredTransform)
            look.seconds = try await track.load(.timeRange).duration.seconds
            look.picture = try encoded(track, of: video)
        }
        for item in items { if let said = try await item.load(.stringValue) { look.said.append(said) } }
        return look
    }

    /// The samples as they are in the file, so that encoding them again would show.
    private func encoded(_ track: AVAssetTrack, of video: AVAsset) throws -> Data {
        let reader = try AVAssetReader(asset: video)
        let output = AVAssetReaderTrackOutput(track: track, outputSettings: nil)
        reader.add(output)
        reader.startReading()
        var all = Data()
        while let sample = output.copyNextSampleBuffer() {
            if let block = sample.dataBuffer { all += try block.dataBytes() }
        }
        return all
    }

    private func timed(_ track: AVAssetTrack, of video: AVAsset) throws -> [String] {
        try [String(decoding: encoded(track, of: video), as: UTF8.self)]
    }

    private func said(_ id: AVMetadataIdentifier, _ value: String, as type: CFString = kCMMetadataBaseDataType_UTF8) -> AVMetadataItem {
        let item = AVMutableMetadataItem()
        item.identifier = id
        item.value = value as NSString
        item.dataType = type as String
        return item
    }

    /// Two seconds that say where in every way a file of the kind can.
    private func film(_ file: URL, _ type: AVFileType) async throws {
        let isMov = type == .mov
        let writer = try AVAssetWriter(outputURL: file, fileType: type)
        writer.metadata = isMov
            ? [said(.quickTimeMetadataLocationISO6709, place), said(.quickTimeUserDataLocationISO6709, place)]
            : [said(.identifier3GPUserDataLocation, place)]
        let (wide, high) = (320, 240)
        let input = AVAssetWriterInput(
            mediaType: .video,
            outputSettings: [AVVideoCodecKey: AVVideoCodecType.h264, AVVideoWidthKey: wide, AVVideoHeightKey: high])
        input.transform = CGAffineTransform(rotationAngle: .pi / 2)
        if isMov { input.metadata = [said(.quickTimeMetadataLocationISO6709, place)] }
        let frames = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: input, sourcePixelBufferAttributes: nil)
        writer.add(input)
        let kind = kCMMetadataDataType_QuickTimeMetadataLocation_ISO6709
        var places: AVAssetWriterInputMetadataAdaptor?
        if isMov {
            let holds = [
                kCMMetadataFormatDescriptionMetadataSpecificationKey_Identifier: AVMetadataIdentifier.quickTimeMetadataLocationISO6709.rawValue,
                kCMMetadataFormatDescriptionMetadataSpecificationKey_DataType: kind,
            ] as [CFString: Any]
            var about: CMFormatDescription?
            CMMetadataFormatDescriptionCreateWithMetadataSpecifications(
                allocator: nil, metadataType: kCMMetadataFormatType_Boxed, metadataSpecifications: [holds] as CFArray,
                formatDescriptionOut: &about)
            let input = AVAssetWriterInput(mediaType: .metadata, outputSettings: nil, sourceFormatHint: about)
            writer.add(input)
            places = AVAssetWriterInputMetadataAdaptor(assetWriterInput: input)
        }
        XCTAssert(writer.startWriting())
        writer.startSession(atSourceTime: .zero)
        if let places {
            let second = CMTimeRange(start: .zero, duration: CMTime(value: 1, timescale: 1))
            let here = said(.quickTimeMetadataLocationISO6709, place, as: kind)
            XCTAssert(places.append(AVTimedMetadataGroup(items: [here], timeRange: second)))
            places.assetWriterInput.markAsFinished()
        }
        for frame in 0..<60 {
            while !input.isReadyForMoreMediaData { try await Task.sleep(for: .milliseconds(5)) }
            var picture: CVPixelBuffer?
            CVPixelBufferCreate(nil, wide, high, kCVPixelFormatType_32BGRA, nil, &picture)
            XCTAssert(frames.append(try XCTUnwrap(picture), withPresentationTime: CMTime(value: CMTimeValue(frame), timescale: 30)))
        }
        input.markAsFinished()
        await writer.finishWriting()
        XCTAssertEqual(writer.status, .completed)
    }
}
