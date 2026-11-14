import MuxscopeKit
import UIKit
import XCTest

@testable import Muxscope

/// The photo editor's turns, crops, and drawing, as baked into what is sent.
final class PhotoEditorTests: XCTestCase {
    /// 40 by 20: its left half red, its right half blue.
    func halves() -> UIImage {
        PhotoRender.renderer(CGSize(width: 40, height: 20)).image { context in
            UIColor.red.setFill()
            context.fill(CGRect(x: 0, y: 0, width: 20, height: 20))
            UIColor.blue.setFill()
            context.fill(CGRect(x: 20, y: 0, width: 20, height: 20))
        }
    }

    /// The pixel at x, y, as red, green, and blue from 0 to 255.
    func pixel(_ image: UIImage, _ x: Int, _ y: Int) -> [Int] {
        let cg = image.cgImage!
        var bytes = [UInt8](repeating: 0, count: 4)
        let context = CGContext(
            data: &bytes, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        context.draw(cg, in: CGRect(x: -x, y: y - cg.height + 1, width: cg.width, height: cg.height))
        return [Int(bytes[0]), Int(bytes[1]), Int(bytes[2])]
    }

    func isRed(_ value: [Int]) -> Bool { value[0] > 200 && value[1] < 60 && value[2] < 60 }
    func isBlue(_ value: [Int]) -> Bool { value[0] < 60 && value[2] > 200 }

    func testATurnPutsTheLeftEdgeOnTop() {
        let turned = PhotoRender.turned(halves())
        XCTAssertEqual(turned.size, CGSize(width: 20, height: 40))
        XCTAssertTrue(isRed(pixel(turned, 10, 5)), "\(pixel(turned, 10, 5))")
        XCTAssertTrue(isBlue(pixel(turned, 10, 35)), "\(pixel(turned, 10, 35))")
    }

    func testACropKeepsThePartChosen() {
        let right = PhotoRender.cropped(halves(), MarkRect(x: 0.5, y: 0, w: 0.5, h: 1))
        XCTAssertEqual(right.size, CGSize(width: 20, height: 20))
        XCTAssertTrue(isBlue(pixel(right, 2, 10)))
        XCTAssertTrue(isBlue(pixel(right, 18, 10)))
    }

    func testShapesAreBakedWhereTheyWereDrawnAndMoveWithTheTurn() {
        var edit = PhotoEditState(base: halves(), shapes: [])
        // A thick green line down the red half, a quarter in.
        edit.shapes.append(EditShape(
            kind: .pen, color: "#34C759", width: 0.2, points: [MarkPoint(0.25, 0.1), MarkPoint(0.25, 0.9)]))
        let baked = PhotoRender.baked(edit)
        XCTAssertEqual(baked.size, CGSize(width: 40, height: 20))
        let green = pixel(baked, 10, 10)
        XCTAssertTrue(green[1] > 150 && green[0] < 120, "\(green)")
        XCTAssertTrue(isBlue(pixel(baked, 30, 10)))
        // Turned, the line runs across the top half.
        let turned = PhotoRender.baked(edit.rotated())
        XCTAssertEqual(turned.size, CGSize(width: 20, height: 40))
        let moved = pixel(turned, 10, 10)
        XCTAssertTrue(moved[1] > 150 && moved[0] < 120, "\(moved)")
        // Cropped to the blue half, it is gone.
        let cropped = PhotoRender.baked(edit.cropped(MarkRect(x: 0.5, y: 0, w: 0.5, h: 1)))
        XCTAssertTrue(isBlue(pixel(cropped, 2, 10)))
        XCTAssertEqual(edit.cropped(MarkRect(x: 0.5, y: 0, w: 0.5, h: 1)).shapes[0].points[0].x, -0.5, accuracy: 1e-9)
    }

    func testArrowsRectanglesAndTextDraw() {
        var edit = PhotoEditState(base: halves(), shapes: [])
        edit.shapes = [
            EditShape(kind: .rect, color: "#FFFFFF", width: 0.1, points: [MarkPoint(0.1, 0.1), MarkPoint(0.9, 0.9)]),
            EditShape(kind: .arrow, color: "#FFCC00", width: 0.1, points: [MarkPoint(0.5, 0.5), MarkPoint(0.95, 0.5)]),
            EditShape(kind: .text, color: "#000000", width: 0.3, points: [MarkPoint(0.3, 0.3)], text: "x"),
        ]
        let baked = PhotoRender.baked(edit)
        let edge = pixel(baked, 4, 2)
        XCTAssertTrue(edge.allSatisfy { $0 > 200 }, "the rectangle's white edge: \(edge)")
        let tip = pixel(baked, 36, 10)
        XCTAssertTrue(tip[0] > 200 && tip[1] > 150 && tip[2] < 80, "the arrow's yellow head: \(tip)")
        XCTAssertTrue(PhotoRender.tiny(EditShape(kind: .rect, color: "#FFFFFF", width: 0.01, points: [MarkPoint(0, 0), MarkPoint(0.01, 0)]), size: CGSize(width: 100, height: 100)))
        XCTAssertEqual(PhotoRender.fitted(CGSize(width: 400, height: 200), in: CGSize(width: 100, height: 100)), CGSize(width: 100, height: 50))
        XCTAssertEqual(PhotoRender.span(MarkPoint(0.8, 0.2), MarkPoint(0.2, 0.6)), MarkRect(x: 0.2, y: 0.2, w: 0.6000000000000001, h: 0.39999999999999997))
    }
}
