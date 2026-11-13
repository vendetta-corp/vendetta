import AVFoundation
import MuxscopeKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Muxscope

final class MediaTests: XCTestCase {
    func image(_ size: CGSize) -> UIImage {
        let format = UIGraphicsImageRendererFormat.default()
        format.scale = 1
        return UIGraphicsImageRenderer(size: size, format: format).image { context in
            for x in stride(from: 0, to: Int(size.width), by: 40) {
                UIColor(hue: CGFloat(x) / size.width, saturation: 0.8, brightness: 0.9, alpha: 1).setFill()
                context.fill(CGRect(x: CGFloat(x), y: 0, width: 40, height: size.height))
            }
        }
    }

    func testLargePhotosBecomeBoundedJPEGs() throws {
        let photo = try PhotoPreparation.jpeg(from: image(CGSize(width: 6000, height: 4000)))
        XCTAssertEqual(photo.mime, "image/jpeg")
        XCTAssertLessThanOrEqual(photo.data.count, PhotoPreparation.maxBytes)
        XCTAssertEqual(Array(photo.data.prefix(2)), [0xFF, 0xD8])
        let decoded = try XCTUnwrap(UIImage(data: photo.data))
        XCTAssertLessThanOrEqual(max(decoded.size.width, decoded.size.height), PhotoPreparation.maxDimension)
    }

    func testHEICIsConvertedToJPEG() throws {
        let heic = try XCTUnwrap(image(CGSize(width: 800, height: 600)).heicData())
        let photo = try PhotoPreparation.jpeg(from: heic)
        XCTAssertEqual(Array(photo.data.prefix(2)), [0xFF, 0xD8])
    }

    func testVoiceSettingsProduceM4AThatTheServerAccepts() throws {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).m4a")
        defer { try? FileManager.default.removeItem(at: url) }
        do {
            let file = try AVAudioFile(forWriting: url, settings: VoiceRecorder.settings)
            let format = try XCTUnwrap(AVAudioFormat(standardFormatWithSampleRate: 24_000, channels: 1))
            let buffer = try XCTUnwrap(AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 24_000))
            buffer.frameLength = 24_000
            try file.write(from: buffer)
        }
        let data = try Data(contentsOf: url)
        XCTAssertEqual(String(decoding: data[4..<8], as: UTF8.self), "ftyp")
        XCTAssertTrue(["M4A ", "mp42", "isom"].contains(String(decoding: data[8..<12], as: UTF8.self)))
    }

    func testDocumentsKeepNameAndType() throws {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("notes.txt")
        try Data("hello".utf8).write(to: url)
        let attachment = try FilePreparation.document(at: url, type: .plainText, owned: false)
        XCTAssertEqual(attachment.kind, .document)
        XCTAssertEqual(attachment.fileName, "notes.txt")
        XCTAssertEqual(attachment.mime, "text/plain")
    }

    func testStyledBoldUsesUTF16Ranges() {
        let value = styled("😀 bold", bold: [[3, 7]])
        var bold: [String] = []
        for run in value.runs
        where run[AttributeScopes.UIKitAttributes.FontAttribute.self]?.fontDescriptor.symbolicTraits.contains(.traitBold) == true {
            bold.append(String(value[run.range].characters))
        }
        XCTAssertEqual(bold, ["bold"])
    }

    func testBlobCacheRoundTrip() {
        let cache = BlobCache(directory: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString))
        XCTAssertNil(cache.url("b1"))
        let url = cache.store(id: "b1", data: Data([1, 2, 3]), mime: "image/png")
        XCTAssertEqual(url.pathExtension, "png")
        XCTAssertEqual(cache.url("b1"), url)
        cache.clear()
        XCTAssertNil(cache.url("b1"))
    }
}
