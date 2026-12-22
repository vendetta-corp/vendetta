import VendettaKit
import SwiftUI
import UIKit

/// An attached photo before it goes: draw on it with a pen, rectangles,
/// ellipses, arrows, and text in a few colours, crop it, turn it, and undo
/// any of it. Done hands back the photo with all of it drawn in.
struct PhotoEditor: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    /// Names the photo's draft.
    private let photo: String
    var done: (UIImage) -> Void

    enum Tool: String, CaseIterable, Identifiable {
        case pen, rect, ellipse, arrow, text, crop
        var id: String { rawValue }

        var label: String {
            switch self {
            case .pen: "Pen"
            case .rect: "Rectangle"
            case .ellipse: "Ellipse"
            case .arrow: "Arrow"
            case .text: "Text"
            case .crop: "Crop"
            }
        }

        var symbol: String {
            switch self {
            case .pen: "scribble"
            case .rect: "rectangle"
            case .ellipse: "circle"
            case .arrow: "arrow.up.right"
            case .text: "textformat"
            case .crop: "crop"
            }
        }

        var shape: EditShape.Kind? {
            switch self {
            case .pen: .pen
            case .rect: .rect
            case .ellipse: .ellipse
            case .arrow: .arrow
            case .text: .text
            case .crop: nil
            }
        }
    }

    @State private var edit: PhotoEditState
    @State private var undone: [PhotoEditState] = []
    @State private var history: [PhotoEditState] = []
    @State private var tool: Tool = .pen
    @State private var color = PhotoEdit.colors[0]
    @State private var width = PhotoEdit.widths[1]
    /// The shape being drawn, until the finger lifts.
    @State private var drawing: EditShape?
    /// The part a crop keeps, while cropping.
    @State private var crop: MarkRect?
    @State private var typing: MarkPoint?
    @State private var typed = ""

    init(image: UIImage, photo: String, done: @escaping (UIImage) -> Void) {
        _edit = State(initialValue: PhotoEditState(base: PhotoRender.upright(image), shapes: []))
        self.photo = photo
        self.done = done
    }

    var body: some View {
        VStack(spacing: 0) {
            topBar
            stage
                .padding(12)
                .background(Color.black)
            if tool == .crop {
                cropBar
            } else {
                paletteBar
            }
            toolBar
        }
        // Its bars hold their buttons in one row each, as system bars do.
        .dynamicTypeSize(...DynamicTypeSize.xLarge)
        .background(Color.black.ignoresSafeArea())
        .preferredColorScheme(.dark)
        .accessibilityIdentifier("photo-editor")
        .alert("Text", isPresented: typingShown) {
            TextField("Text on the photo", text: $typed)
            Button("Cancel", role: .cancel) { typing = nil }
            Button("Add") { addText() }
        }
        .onAppear {
            if let kept = model.forms.take(draftName, as: Draft.self) { (edit, history, undone, typing, typed) = (kept.edit, kept.history, kept.undone, kept.typing, kept.typed) }
        }
        .keepsDraft(draftName) {
            history.isEmpty && undone.isEmpty && (typing == nil || typed.isEmpty)
                ? nil : Draft(edit: edit, history: history, undone: undone, typing: typing, typed: typed)
        }
    }

    /// What was drawn and typed, kept as a link closes the editor.
    struct Draft {
        var edit: PhotoEditState
        var history, undone: [PhotoEditState]
        var typing: MarkPoint?
        var typed: String
    }

    private var draftName: String { Self.draftName(photo) }
    static func draftName(_ photo: String) -> String { "photo \(photo)" }

    private var typingShown: Binding<Bool> {
        Binding(get: { typing != nil }, set: { if !$0 { typing = nil } })
    }

    /// The photo fitted to the space, what is drawn over it, and the crop being chosen.
    private var stage: some View {
        GeometryReader { geometry in
            let frame = PhotoRender.fitted(edit.base.size, in: geometry.size)
            picture(frame)
                .frame(width: frame.width, height: frame.height)
                .contentShape(Rectangle())
                .gesture(drag(in: frame))
                .position(x: geometry.size.width / 2, y: geometry.size.height / 2)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel("Photo")
                .accessibilityHint(tool == .crop ? "Drag across the part to keep" : "Drag to draw a \(tool.label.lowercased())")
                .accessibilityIdentifier("photo-editor-canvas")
        }
    }

    private func picture(_ frame: CGSize) -> some View {
        let shapes = edit.shapes + (drawing.map { [$0] } ?? [])
        return ZStack(alignment: .topLeading) {
            Image(uiImage: edit.base)
                .resizable()
                .frame(width: frame.width, height: frame.height)
            Image(uiImage: PhotoRender.overlay(shapes, size: frame))
                .frame(width: frame.width, height: frame.height)
            .allowsHitTesting(false)
            if tool == .crop, let crop {
                CropShade(crop: crop).frame(width: frame.width, height: frame.height).allowsHitTesting(false)
            }
        }
    }

    private var topBar: some View {
        HStack(spacing: 16) {
            Button("Cancel") { dismiss() }
                .accessibilityIdentifier("photo-editor-cancel")
            Spacer()
            Button { undo() } label: { Image(systemName: "arrow.uturn.backward") }
                .disabled(history.isEmpty)
                .accessibilityLabel("Undo")
                .accessibilityIdentifier("photo-editor-undo")
            Button { redo() } label: { Image(systemName: "arrow.uturn.forward") }
                .disabled(undone.isEmpty)
                .accessibilityLabel("Redo")
            Button { change { $0 = $0.rotated() } } label: { Image(systemName: "rotate.right") }
                .accessibilityLabel("Turn")
                .accessibilityHint("Turns the photo a quarter clockwise")
                .accessibilityIdentifier("photo-editor-rotate")
            Spacer()
            Button("Done") {
                done(PhotoRender.baked(edit))
                dismiss()
            }
            .fontWeight(.semibold)
            .accessibilityIdentifier("photo-editor-done")
        }
        .font(.body)
        .foregroundStyle(.white)
        .padding(.horizontal, 16)
        .frame(height: 48)
    }

    private var paletteBar: some View {
        HStack(spacing: 6) {
            ForEach(PhotoEdit.colors, id: \.self) { hex in
                Button { color = hex } label: {
                    // The chosen one ringed apart from its fill, so white shows it too.
                    Circle()
                        .fill(Color(uiColor: PhotoRender.color(hex)))
                        .overlay(Circle().strokeBorder(.white.opacity(0.25), lineWidth: 1))
                        .frame(width: 20, height: 20)
                        .frame(width: 32, height: 44)
                        .overlay(Circle().strokeBorder(.white.opacity(hex == color ? 1 : 0), lineWidth: 2))
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(PhotoRender.colorName(hex))
                .accessibilityAddTraits(hex == color ? .isSelected : [])
            }
            Spacer(minLength: 0)
            ForEach(PhotoEdit.widths, id: \.self) { value in
                Button { width = value } label: {
                    Circle()
                        .fill(.white)
                        .frame(width: 4 + value * 400, height: 4 + value * 400)
                        .frame(width: 30, height: 30)
                        .background(value == width ? Color.white.opacity(0.18) : .clear, in: Circle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(PhotoRender.widthName(value))
                .accessibilityAddTraits(value == width ? .isSelected : [])
            }
        }
        .padding(.horizontal, 16)
        .frame(height: 48)
    }

    private var cropBar: some View {
        HStack {
            Text(crop == nil ? "Drag across the part to keep" : "Keep this part?")
                .font(.footnote)
                .foregroundStyle(.white.opacity(0.7))
            Spacer()
            Button("Reset") { crop = nil }.disabled(crop == nil)
            Button("Crop") { applyCrop() }
                .fontWeight(.semibold)
                .disabled(crop == nil)
                .accessibilityIdentifier("photo-editor-apply-crop")
        }
        .foregroundStyle(.white)
        .padding(.horizontal, 16)
        .frame(height: 48)
    }

    private var toolBar: some View {
        HStack(spacing: 0) {
            ForEach(Tool.allCases) { item in
                Button {
                    Haptics.select()
                    tool = item
                    if item != .crop { crop = nil }
                } label: {
                    VStack(spacing: 3) {
                        Image(systemName: item.symbol).font(.system(size: 17)).frame(height: 22)
                        Text(item.label).font(.caption).lineLimit(1).minimumScaleFactor(0.6)
                    }
                    .foregroundStyle(item == tool ? Color.white : .white.opacity(0.7))
                    .frame(maxWidth: .infinity, minHeight: 52)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(item.label)
                .accessibilityAddTraits(item == tool ? .isSelected : [])
                .accessibilityIdentifier("photo-tool-\(item.rawValue)")
            }
        }
        .padding(.horizontal, 8)
        .padding(.bottom, 4)
    }

    private func drag(in size: CGSize) -> some Gesture {
        DragGesture(minimumDistance: 0, coordinateSpace: .local)
            .onChanged { value in
                let start = PhotoRender.normalized(value.startLocation, in: size)
                let point = PhotoRender.normalized(value.location, in: size)
                switch tool {
                case .crop:
                    crop = PhotoRender.span(start, point)
                case .text:
                    break
                case .pen:
                    if var shape = drawing {
                        shape.points.append(point)
                        drawing = shape
                    } else {
                        drawing = EditShape(kind: .pen, color: color, width: width, points: [start, point])
                    }
                default:
                    if let kind = tool.shape {
                        drawing = EditShape(kind: kind, color: color, width: width, points: [start, point])
                    }
                }
            }
            .onEnded { value in
                if tool == .text {
                    typed = ""
                    typing = PhotoRender.normalized(value.location, in: size)
                    return
                }
                guard let shape = drawing else { return }
                drawing = nil
                // A tap leaves no rectangle, ellipse, or arrow: only a pen dot.
                if shape.kind != .pen, PhotoRender.tiny(shape, size: size) { return }
                change { $0.shapes.append(shape) }
            }
    }

    private func addText() {
        guard let at = typing else { return }
        typing = nil
        let text = typed.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        change { $0.shapes.append(EditShape(kind: .text, color: color, width: width * 4, points: [at], text: text)) }
    }

    private func applyCrop() {
        guard let crop else { return }
        self.crop = nil
        change { $0 = $0.cropped(PhotoEdit.clamped(crop)) }
        tool = .pen
    }

    private func change(_ body: (inout PhotoEditState) -> Void) {
        var next = edit
        body(&next)
        history.append(edit)
        if history.count > Self.undoLimit { history.removeFirst() }
        undone = []
        edit = next
    }

    private static let undoLimit = Int(photoEditUndoLimit())

    private func undo() {
        guard let last = history.popLast() else { return }
        undone.append(edit)
        edit = last
    }

    private func redo() {
        guard let next = undone.popLast() else { return }
        history.append(edit)
        edit = next
    }
}

/// The dimmed outside of a crop being chosen.
private struct CropShade: View {
    var crop: MarkRect

    var body: some View {
        GeometryReader { geometry in
            let rect = CGRect(
                x: crop.x * geometry.size.width, y: crop.y * geometry.size.height,
                width: crop.w * geometry.size.width, height: crop.h * geometry.size.height)
            Path { path in
                path.addRect(CGRect(origin: .zero, size: geometry.size))
                path.addRect(rect)
            }
            .fill(Color.black.opacity(0.55), style: FillStyle(eoFill: true))
            Rectangle().strokeBorder(Color.white, lineWidth: 1.5).frame(width: rect.width, height: rect.height)
                .offset(x: rect.minX, y: rect.minY)
        }
    }
}

/// A photo as edited: the picture after any turns and crops, and what is drawn on it.
struct PhotoEditState {
    var base: UIImage
    var shapes: [EditShape]

    func rotated() -> PhotoEditState {
        PhotoEditState(base: PhotoRender.turned(base), shapes: PhotoEdit.rotated(shapes))
    }

    func cropped(_ crop: MarkRect) -> PhotoEditState {
        let aspect = base.size.height > 0 ? base.size.width / base.size.height : 1
        return PhotoEditState(base: PhotoRender.cropped(base, crop), shapes: PhotoEdit.cropped(shapes, crop: crop, aspect: aspect))
    }
}

/// Draws an edit's shapes and bakes them into the photo.
enum PhotoRender {
    /// The image drawn upright at one pixel a point, so its pixels are its size.
    static func upright(_ image: UIImage) -> UIImage {
        guard image.imageOrientation != .up || image.scale != 1 else { return image }
        let size = CGSize(width: (image.size.width * image.scale).rounded(), height: (image.size.height * image.scale).rounded())
        return renderer(size).image { _ in image.draw(in: CGRect(origin: .zero, size: size)) }
    }

    static func renderer(_ size: CGSize) -> UIGraphicsImageRenderer {
        let format = UIGraphicsImageRendererFormat.default()
        format.scale = 1
        format.opaque = true
        return UIGraphicsImageRenderer(size: size, format: format)
    }

    /// A quarter turn clockwise.
    static func turned(_ image: UIImage) -> UIImage {
        let size = CGSize(width: image.size.height, height: image.size.width)
        return renderer(size).image { context in
            context.cgContext.translateBy(x: size.width, y: 0)
            context.cgContext.rotate(by: .pi / 2)
            image.draw(in: CGRect(origin: .zero, size: image.size))
        }
    }

    static func cropped(_ image: UIImage, _ crop: MarkRect) -> UIImage {
        let full = image.size
        let rect = CGRect(x: crop.x * full.width, y: crop.y * full.height, width: crop.w * full.width, height: crop.h * full.height)
            .integral.intersection(CGRect(origin: .zero, size: full))
        guard rect.width >= 1, rect.height >= 1 else { return image }
        return renderer(rect.size).image { _ in
            image.draw(in: CGRect(origin: CGPoint(x: -rect.minX, y: -rect.minY), size: full))
        }
    }

    /// The photo with everything drawn in.
    static func baked(_ edit: PhotoEditState) -> UIImage {
        guard !edit.shapes.isEmpty else { return edit.base }
        let size = edit.base.size
        return renderer(size).image { context in
            edit.base.draw(in: CGRect(origin: .zero, size: size))
            draw(edit.shapes, in: context.cgContext, size: size)
        }
    }

    /// The shapes alone, on a clear picture of the size shown.
    static func overlay(_ shapes: [EditShape], size: CGSize) -> UIImage {
        guard size.width >= 1, size.height >= 1 else { return UIImage() }
        let format = UIGraphicsImageRendererFormat.default()
        format.opaque = false
        return UIGraphicsImageRenderer(size: size, format: format).image { context in
            draw(shapes, in: context.cgContext, size: size)
        }
    }

    /// Draws the shapes over a picture `size` large.
    static func draw(_ shapes: [EditShape], in context: CGContext, size: CGSize) {
        let shorter = min(size.width, size.height)
        let at = { (point: MarkPoint) in CGPoint(x: point.x * size.width, y: point.y * size.height) }
        for shape in shapes {
            let color = Self.color(shape.color)
            let line = max(1, shape.width * shorter)
            context.saveGState()
            context.setStrokeColor(color.cgColor)
            context.setFillColor(color.cgColor)
            context.setLineWidth(line)
            context.setLineCap(.round)
            context.setLineJoin(.round)
            let points = shape.points.map(at)
            switch shape.kind {
            case .pen:
                guard let first = points.first else { break }
                context.move(to: first)
                for point in points.dropFirst() { context.addLine(to: point) }
                if points.count == 1 { context.addLine(to: first) }
                context.strokePath()
            case .rect, .ellipse:
                guard points.count >= 2 else { break }
                let rect = CGRect(
                    x: min(points[0].x, points[1].x), y: min(points[0].y, points[1].y),
                    width: abs(points[1].x - points[0].x), height: abs(points[1].y - points[0].y))
                if shape.kind == .rect { context.stroke(rect) } else { context.strokeEllipse(in: rect) }
            case .arrow:
                guard points.count >= 2 else { break }
                let head = PhotoEdit.arrowHead(
                    from: (points[0].x, points[0].y), to: (points[1].x, points[1].y), width: line)
                context.move(to: points[0])
                context.addLine(to: CGPoint(x: head[3].x, y: head[3].y))
                context.strokePath()
                context.move(to: CGPoint(x: head[0].x, y: head[0].y))
                context.addLine(to: CGPoint(x: head[1].x, y: head[1].y))
                context.addLine(to: CGPoint(x: head[2].x, y: head[2].y))
                context.closePath()
                context.fillPath()
            case .text:
                guard let point = points.first, let text = shape.text, !text.isEmpty else { break }
                let font = UIFont.systemFont(ofSize: max(8, shape.width * shorter), weight: .bold)
                let shadow = NSShadow()
                shadow.shadowColor = UIColor.black.withAlphaComponent(0.6)
                shadow.shadowBlurRadius = font.pointSize * 0.12
                UIGraphicsPushContext(context)
                (text as NSString).draw(at: point, withAttributes: [.font: font, .foregroundColor: color, .shadow: shadow])
                UIGraphicsPopContext()
            }
            context.restoreGState()
        }
    }

    static func color(_ hex: String) -> UIColor {
        let value = UInt32(hex.dropFirst(), radix: 16) ?? 0xFF3B30
        return UIColor(
            red: CGFloat((value >> 16) & 0xFF) / 255, green: CGFloat((value >> 8) & 0xFF) / 255,
            blue: CGFloat(value & 0xFF) / 255, alpha: 1)
    }

    /// Each offered colour's name, from the kit once.
    private static let colorNames = Dictionary(uniqueKeysWithValues: PhotoEdit.colors.map { ($0, photoEditColorName(hex: $0)) })

    static func colorName(_ hex: String) -> String { colorNames[hex] ?? hex }

    /// Each offered width's name, from the kit once.
    private static let widthNames = Dictionary(uniqueKeysWithValues: PhotoEdit.widths.map { ($0, photoEditWidthName(width: $0)) })

    static func widthName(_ width: Double) -> String { widthNames[width] ?? "Medium" }

    /// The largest size of `image`'s shape that fits.
    static func fitted(_ image: CGSize, in space: CGSize) -> CGSize {
        guard image.width > 0, image.height > 0, space.width > 0, space.height > 0 else { return .zero }
        let scale = min(space.width / image.width, space.height / image.height)
        return CGSize(width: image.width * scale, height: image.height * scale)
    }

    static func normalized(_ point: CGPoint, in size: CGSize) -> MarkPoint {
        guard size.width > 0, size.height > 0 else { return MarkPoint(0, 0) }
        return MarkPoint(min(max(point.x / size.width, 0), 1), min(max(point.y / size.height, 0), 1))
    }

    /// The rectangle two corners span.
    static func span(_ a: MarkPoint, _ b: MarkPoint) -> MarkRect {
        MarkRect(x: min(a.x, b.x), y: min(a.y, b.y), w: abs(b.x - a.x), h: abs(b.y - a.y))
    }

    /// Drawn across less than a few points: a tap, not a shape.
    static func tiny(_ shape: EditShape, size: CGSize) -> Bool {
        guard shape.points.count >= 2 else { return true }
        let dx = (shape.points[1].x - shape.points[0].x) * size.width
        let dy = (shape.points[1].y - shape.points[0].y) * size.height
        return hypot(dx, dy) < 6
    }
}
