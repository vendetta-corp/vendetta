import AVFoundation
import MuxscopeKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Muxscope

/// A manager's colour, against the vectors both clients test (`COLOR-DECISIONS.md`).
final class ManagerColorTests: XCTestCase {
    func testFNV1aAndIndexMatchTheSharedVectors() {
        let vectors: [(key: String, hash: UInt32, project: UInt32?, index: UInt32)] = [
            ("", 0x811c_9dc5, nil, 5),
            ("a", 0xe40c_292c, nil, 8),
            ("t1762681234567000", 0xc78b_59d9, nil, 9),
            ("t1762681234567000", 0xc78b_59d9, 9, 4),
            ("t1762681234567001", 0xc68b_5846, 4, 5),
            ("t-lead", 0x93a0_aba8, nil, 8),
            ("t-store", 0x1ece_318b, 3, 5),
            ("t-checkout", 0x83b9_b8ce, nil, 8),
            ("tΩβ", 0xb2c8_9a8a, nil, 8),
        ]
        for vector in vectors {
            XCTAssertEqual(ManagerColor.fnv1a(vector.key), vector.hash, vector.key)
            XCTAssertEqual(ManagerColor.index(key: vector.key, projectColor: vector.project), vector.index, vector.key)
        }
        // Moving off its project's colour wraps from the last allowed colour to the first.
        XCTAssertEqual(ManagerColor.index(hash: 0x0000_0005, projectColor: 9), 4)
        // Never an attention-like hue.
        for hash in UInt32(0)..<64 {
            for project in [UInt32?.none] + (UInt32(0)..<12).map(Optional.some) {
                XCTAssert(ManagerColor.allowed.contains(ManagerColor.index(hash: hash, projectColor: project)))
            }
        }
    }
}
