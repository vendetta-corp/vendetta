import AVFoundation
import MuxscopeKit
import Observation
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import Muxscope

/// The repository's fixtures these tests use, copied beside them so a copy
/// of ios/ alone (as the Linux simulator builds) still has them. MuxscopeKit's
/// AppTestFixtureTests keeps the copies the same as fixtures/.
enum TestFiles {
    static func url(_ path: String) -> URL {
        URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("Fixtures").appendingPathComponent(path)
    }
}
