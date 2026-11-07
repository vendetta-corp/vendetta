import AVFoundation
import AVKit
import MuxscopeKit
import SwiftUI
import UIKit

// MARK: Player surface

/// A player's picture, fitted, with Picture in Picture where the system offers it.
struct PlayerSurface: UIViewRepresentable {
    let player: AVPlayer
    var fill = false
    /// Marks drawn over the picture, where the player draws it.
    var marks: [Mark] = []
    /// Width over height, until the player knows where it draws.
    var aspect: Double = 16 / 9
    /// Hands back the Picture in Picture controller once there is one.
    var pip: ((AVPictureInPictureController) -> Void)? = nil

    /// Where marks go: the picture's rect in the player's own view, as the
    /// player lays it out, else the picture fitted to the view.
    static func pictureRect(videoRect: CGRect, bounds: CGRect, aspect: Double) -> CGRect {
        if videoRect.width > 1, videoRect.height > 1 { return videoRect }
        guard aspect > 0, aspect.isFinite else { return bounds }
        return AVMakeRect(aspectRatio: CGSize(width: aspect, height: 1), insideRect: bounds)
    }

    final class Surface: UIView {
        override class var layerClass: AnyClass { AVPlayerLayer.self }
        var playerLayer: AVPlayerLayer { layer as! AVPlayerLayer }
        var pip: AVPictureInPictureController?
        let overlay = Overlay()

        override init(frame: CGRect) {
            super.init(frame: frame)
            addSubview(overlay)
        }

        required init?(coder: NSCoder) { fatalError() }

        override func layoutSubviews() {
            super.layoutSubviews()
            overlay.frame = bounds
            overlay.setNeedsDisplay()
        }
    }

    /// Draws in the player view's own space, so marks sit on the picture whatever the safe area.
    final class Overlay: DrawingView {
        var marks: [Mark] = []
        var aspect: Double = 16 / 9

        override func draw(_ rect: CGRect) {
            guard let context = UIGraphicsGetCurrentContext(), let surface = superview as? Surface else { return }
            let picture = PlayerSurface.pictureRect(videoRect: surface.playerLayer.videoRect, bounds: bounds, aspect: aspect)
            MarkDrawing.draw(marks, in: picture, context: context)
        }
    }

    func makeUIView(context: Context) -> Surface {
        let view = Surface()
        view.backgroundColor = .black
        view.playerLayer.player = player
        view.playerLayer.videoGravity = fill ? .resizeAspectFill : .resizeAspect
        if pip != nil, AVPictureInPictureController.isPictureInPictureSupported() {
            view.pip = AVPictureInPictureController(playerLayer: view.playerLayer)
        }
        if let controller = view.pip { pip?(controller) }
        return view
    }

    func updateUIView(_ view: Surface, context: Context) {
        if view.playerLayer.player !== player { view.playerLayer.player = player }
        // Drawn again on each update while it has marks: the player's picture
        // rect settles once its item is ready, which comes as an update.
        if view.overlay.marks != marks || view.overlay.aspect != aspect || !marks.isEmpty {
            view.overlay.marks = marks
            view.overlay.aspect = aspect
            view.overlay.setNeedsDisplay()
        }
    }
}

struct RoutePicker: UIViewRepresentable {
    func makeUIView(context: Context) -> AVRoutePickerView {
        let picker = AVRoutePickerView()
        picker.tintColor = .white
        picker.activeTintColor = .white
        picker.prioritizesVideoDevices = true
        return picker
    }

    func updateUIView(_ uiView: AVRoutePickerView, context: Context) {}
}

// MARK: Scrubber

/// Something drawn on a scrubber: a frame (`end` nil) or a segment.
struct ScrubberMarker: Equatable {
    var id: String
    var number: Int
    var start: Double
    var end: Double?
    var selected = false
}

/// A filmstrip of the video to drag along, with marks as ticks and ranges.
/// UIKit, so a drag here begins at once and the pager never takes it.
struct Scrubber: UIViewRepresentable {
    var duration: Double
    var time: Double
    var frames: [UIImage]
    var markers: [ScrubberMarker] = []
    /// A segment being made: its start, until its end is set.
    var pendingStart: Double? = nil
    var began: () -> Void = {}
    var moved: (Double) -> Void
    var ended: (Double) -> Void
    var tapped: (ScrubberMarker) -> Void = { _ in }

    func makeUIView(context: Context) -> ScrubberView {
        let view = ScrubberView()
        view.accessibilityIdentifier = "scrubber"
        view.isAccessibilityElement = true
        view.accessibilityTraits = .adjustable
        view.accessibilityLabel = "Position"
        return view
    }

    func updateUIView(_ view: ScrubberView, context: Context) {
        view.duration = duration
        if !view.dragging { view.time = time }
        view.markers = markers
        view.pendingStart = pendingStart
        view.setFrames(frames)
        view.began = began
        view.moved = moved
        view.ended = ended
        view.tapped = tapped
        view.accessibilityValue = MarkFormat.time(Int(time * 1000))
        view.setNeedsLayout()
    }
}

final class ScrubberView: UIView {
    var duration: Double = 0
    var time: Double = 0
    var markers: [ScrubberMarker] = []
    var pendingStart: Double?
    var began: () -> Void = {}
    var moved: (Double) -> Void = { _ in }
    var ended: (Double) -> Void = { _ in }
    var tapped: (ScrubberMarker) -> Void = { _ in }
    private(set) var dragging = false
    private let strip = UIStackView()
    private let overlay = CAShapeLayer()
    private let ranges = CAShapeLayer()
    private let head = UIView()
    private var frameCount = 0
    private var startPoint: CGPoint = .zero
    private var moving = false
    private var badges: [UILabel] = []

    static let stripHeight: CGFloat = 40

    override init(frame: CGRect) {
        super.init(frame: frame)
        strip.axis = .horizontal
        strip.distribution = .fillEqually
        strip.clipsToBounds = true
        strip.layer.cornerRadius = 6
        strip.backgroundColor = UIColor(white: 0.18, alpha: 1)
        addSubview(strip)
        ranges.fillColor = MarkDrawing.ink.withAlphaComponent(0.35).cgColor
        ranges.strokeColor = MarkDrawing.ink.cgColor
        ranges.lineWidth = 2
        layer.addSublayer(ranges)
        overlay.fillColor = MarkDrawing.ink.cgColor
        layer.addSublayer(overlay)
        head.backgroundColor = .white
        head.layer.cornerRadius = 2
        head.layer.shadowColor = UIColor.black.cgColor
        head.layer.shadowOpacity = 0.6
        head.layer.shadowRadius = 2
        head.layer.shadowOffset = .zero
        addSubview(head)
        isMultipleTouchEnabled = false
    }

    required init?(coder: NSCoder) { fatalError() }

    override var intrinsicContentSize: CGSize { CGSize(width: UIView.noIntrinsicMetric, height: Self.stripHeight + 22) }

    func setFrames(_ images: [UIImage]) {
        guard images.count != frameCount || (images.isEmpty && strip.arrangedSubviews.isEmpty) else { return }
        frameCount = images.count
        strip.arrangedSubviews.forEach { $0.removeFromSuperview() }
        for image in images {
            let view = UIImageView(image: image)
            view.contentMode = .scaleAspectFill
            view.clipsToBounds = true
            strip.addArrangedSubview(view)
        }
    }

    private var stripFrame: CGRect { CGRect(x: 0, y: 16, width: bounds.width, height: Self.stripHeight) }

    private func x(_ seconds: Double) -> CGFloat {
        guard duration > 0 else { return 0 }
        return stripFrame.minX + CGFloat(min(max(seconds / duration, 0), 1)) * stripFrame.width
    }

    private func seconds(_ x: CGFloat) -> Double {
        guard stripFrame.width > 0 else { return 0 }
        return Double(min(max((x - stripFrame.minX) / stripFrame.width, 0), 1)) * duration
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        strip.frame = stripFrame
        head.frame = CGRect(x: x(time) - 2, y: stripFrame.minY - 4, width: 4, height: stripFrame.height + 8)
        let ticks = UIBezierPath()
        let spans = UIBezierPath()
        badges.forEach { $0.removeFromSuperview() }
        badges = []
        for marker in markers {
            let start = x(marker.start)
            if let end = marker.end {
                spans.append(UIBezierPath(roundedRect: CGRect(x: start, y: stripFrame.minY, width: max(4, x(end) - start), height: stripFrame.height), cornerRadius: 3))
            } else {
                ticks.append(UIBezierPath(roundedRect: CGRect(x: start - 1.5, y: stripFrame.minY - 2, width: 3, height: stripFrame.height + 4), cornerRadius: 1.5))
            }
            let badge = UILabel()
            badge.text = "\(marker.number)"
            badge.font = .systemFont(ofSize: 10, weight: .bold)
            badge.textAlignment = .center
            badge.textColor = .black
            badge.backgroundColor = marker.selected ? .white : MarkDrawing.ink
            badge.layer.cornerRadius = 7
            badge.clipsToBounds = true
            badge.frame = CGRect(x: start - 7, y: 0, width: 14, height: 14)
            addSubview(badge)
            badges.append(badge)
        }
        if let pendingStart {
            let start = x(pendingStart)
            let end = x(time)
            spans.append(UIBezierPath(rect: CGRect(x: min(start, end), y: stripFrame.minY, width: abs(end - start), height: stripFrame.height)))
            ticks.append(UIBezierPath(rect: CGRect(x: start - 1.5, y: stripFrame.minY - 2, width: 3, height: stripFrame.height + 4)))
        }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        overlay.path = ticks.cgPath
        ranges.path = spans.cgPath
        CATransaction.commit()
        bringSubviewToFront(head)
    }

    // Touches, not a recognizer: a touch here is the scrubber's from its
    // start, and the scroll views around it are held still until it ends.
    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard let point = touches.first?.location(in: self) else { return }
        startPoint = point
        moving = false
        dragging = true
        lockScrolling(true)
        began()
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard dragging, let point = touches.first?.location(in: self) else { return }
        if !moving, abs(point.x - startPoint.x) < 6 { return }
        moving = true
        time = seconds(point.x)
        setNeedsLayout()
        moved(time)
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard dragging else { return }
        dragging = false
        lockScrolling(false)
        let point = touches.first?.location(in: self) ?? startPoint
        if !moving, let marker = markers.min(by: { abs(x($0.start) - point.x) < abs(x($1.start) - point.x) }),
            abs(x(marker.start) - point.x) < 14
        {
            tapped(marker)
            return
        }
        time = seconds(point.x)
        setNeedsLayout()
        ended(time)
    }

    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard dragging else { return }
        dragging = false
        lockScrolling(false)
        ended(time)
    }

    /// Scroll views around it, the pager's among them, held still while scrubbing.
    private var locked: [(UIScrollView, Bool)] = []

    private func lockScrolling(_ lock: Bool) {
        if lock {
            var view = superview
            while let current = view {
                if let scroll = current as? UIScrollView, !scroll.isDragging, !scroll.isDecelerating {
                    locked.append((scroll, scroll.isScrollEnabled))
                    scroll.isScrollEnabled = false
                }
                view = current.superview
            }
        } else {
            for (scroll, enabled) in locked { scroll.isScrollEnabled = enabled }
            locked = []
        }
    }

    /// A drag that starts here scrubs: the pager and scroll views around it
    /// don't take it, as a slider keeps its thumb.
    override func gestureRecognizerShouldBegin(_ recognizer: UIGestureRecognizer) -> Bool {
        if recognizer.view !== self, recognizer is UIPanGestureRecognizer { return false }
        return super.gestureRecognizerShouldBegin(recognizer)
    }

    override func accessibilityIncrement() { ended(min(duration, time + duration / 20)) }
    override func accessibilityDecrement() { ended(max(0, time - duration / 20)) }
}

// MARK: Chat tile

/// A video in a chat: its first frame, a play glyph, and its length. One
/// alone plays in place; the expand button or a tap while stopped opens it.
struct VideoTile: View {
    @Environment(AppModel.self) private var model
    @Environment(\.staticMessages) private var staticMessages
    let blob: Blob
    /// Alone in its message, so it may play in place.
    var inline: Bool
    /// Opens it full screen at a time, playing if it was, with its player when it has one.
    var open: (Double, Bool, VideoPlayback?) -> Void
    @State private var poster: UIImage?
    @State private var playback: VideoPlayback?
    /// Muxscope said the copy is gone when asked for it.
    @State private var gone = false
    /// Its player is full screen: kept as it is while the viewer covers the tile.
    @State private var handedOff = false

    var body: some View {
        ZStack {
            // A button, so a tap and assistive technologies both reach it.
            Button(action: tap) {
                Color(uiColor: .secondarySystemBackground)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .overlay {
                        if let playback, playback.phase != .loading || playback.playing {
                            PlayerSurface(player: playback.player, fill: true)
                        } else if let poster = poster ?? Posters.cached(blob.id) {
                            Image(uiImage: poster).resizable().scaledToFill()
                        }
                    }
                    .clipped()
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Video, \(MarkFormat.duration(blob.durationMs ?? 0))")
            .accessibilityHint(inline ? "Plays here" : "Opens the video")
            .accessibilityIdentifier("video-\(blob.id)")
            overlay
        }
            .task(id: "\(blob.id) \(model.isOnline)") {
                guard !staticMessages, poster == nil, !blob.isGone, model.canRead(blob) else { return }
                poster = await Posters.poster(blob, model: model)
                if case .gone? = model.mediaGrants[blob.id] { gone = true }
            }
            .onAppear { handedOff = false }
            .onDisappear {
                // Covered by the viewer that has its player: not gone, just out of sight.
                guard !handedOff else { return }
                playback?.stop()
                playback = nil
            }
    }

    private func tap() {
        if let playback {
            playback.toggle()
        } else if inline && !staticMessages && !blob.isGone && !gone {
            let playback = VideoPlayback(blob: blob)
            self.playback = playback
            Task { await playback.start(model: model, play: true) }
        } else {
            open(0, false, nil)
        }
    }

    @ViewBuilder
    private var overlay: some View {
        if blob.isGone || gone {
            Label("No longer kept", systemImage: "video.slash").font(.caption).foregroundStyle(.secondary)
                .allowsHitTesting(false)
        } else if let playback {
            ZStack(alignment: .topTrailing) {
                if case .gone(let message) = playback.phase {
                    Label(message, systemImage: "video.slash").font(.caption).foregroundStyle(.white)
                } else if case .failed(let message) = playback.phase {
                    Label(message, systemImage: "exclamationmark.triangle").font(.caption).foregroundStyle(.white)
                } else if !playback.playing {
                    PlayGlyph()
                }
                CaptionOverlay(video: blob, time: playback.time, compact: true)
                    .padding(.horizontal, 8)
                    .padding(.bottom, 44)
                if inline, !blob.tracks.isEmpty {
                    CaptionMenu(video: blob) { on in
                        Image(systemName: on ? "captions.bubble.fill" : "captions.bubble")
                            .font(.footnote.weight(.semibold)).foregroundStyle(.white)
                            .frame(width: 32, height: 32).background(.black.opacity(0.55), in: Circle())
                            .frame(width: TileButton.target, height: TileButton.target).contentShape(Rectangle())
                    }
                    .padding(2)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                    .accessibilityIdentifier("video-cc")
                }
                VStack {
                    Spacer()
                    HStack(alignment: .bottom) {
                        TileButton(symbol: playback.muted ? "speaker.slash.fill" : "speaker.wave.2.fill", label: playback.muted ? "Unmute" : "Mute") {
                            playback.muted.toggle()
                        }
                        Spacer()
                        DurationPill(ms: max(0, playback.durationMs - playback.timeMs))
                            .padding(8)
                    }
                }
                .padding(2)
                expandButton
                VStack {
                    Spacer()
                    GeometryReader { geometry in
                        Rectangle().fill(.white.opacity(0.9))
                            .frame(width: playback.duration > 0 ? geometry.size.width * playback.time / playback.duration : 0, height: 2)
                    }
                    .frame(height: 2)
                }
                .allowsHitTesting(false)
            }
        } else {
            ZStack(alignment: .topTrailing) {
                ZStack {
                    PlayGlyph()
                    VStack {
                        Spacer()
                        HStack {
                            Spacer()
                            DurationPill(ms: blob.durationMs ?? 0)
                        }
                    }
                    .padding(8)
                }
                .allowsHitTesting(false)
                if inline && !staticMessages { expandButton }
            }
        }
    }

    /// Full screen, in the corner, its target clear of the play glyph in the middle.
    private var expandButton: some View {
        TileButton(symbol: "arrow.up.left.and.arrow.down.right", label: "Full screen") {
            // The player goes full screen as it is: same item and time, still playing.
            handedOff = playback != nil
            open(playback?.time ?? 0, playback?.playing ?? false, playback)
        }
        .padding(2)
        .accessibilityIdentifier("video-expand")
    }
}

struct PlayGlyph: View {
    var size: CGFloat = 48

    var body: some View {
        Image(systemName: "play.fill")
            .font(.system(size: size * 0.4, weight: .semibold))
            .foregroundStyle(.white)
            .offset(x: size * 0.04)
            .frame(width: size, height: size)
            .background(.black.opacity(0.45), in: Circle())
            .allowsHitTesting(false)
            .accessibilityHidden(true)
    }
}

struct DurationPill: View {
    let ms: Int

    var body: some View {
        Text(MarkFormat.duration(ms))
            .font(.caption2.weight(.semibold).monospacedDigit())
            .foregroundStyle(.white)
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(.black.opacity(0.55), in: Capsule())
            .allowsHitTesting(false)
    }
}

/// A control on a tile: a 32-point circle in a 44-point target, so it's
/// easy to hit and never mistaken for the tile's own tap.
struct TileButton: View {
    let symbol: String
    let label: String
    let action: () -> Void

    static let target: CGFloat = 44

    var body: some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.footnote.weight(.semibold))
                .foregroundStyle(.white)
                .frame(width: 32, height: 32)
                .background(.black.opacity(0.55), in: Circle())
                .frame(width: Self.target, height: Self.target)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }
}

// MARK: Viewer page

/// A video full screen: tap to show or hide its controls.
struct VideoPage: View {
    @Environment(AppModel.self) private var model
    let playback: VideoPlayback
    var start: Double = 0
    var autoplay = false
    var marks: [Mark] = []
    @Binding var controls: Bool
    @State private var frames: [UIImage] = []
    @State private var pip: AVPictureInPictureController?
    @State private var resume = false

    static let speeds: [Float] = [0.25, 0.5, 1, 1.5, 2]

    var body: some View {
        ZStack {
            Color.black.ignoresSafeArea()
            PlayerSurface(player: playback.player, marks: frameMarks, aspect: playback.blob.aspectRatio ?? 16 / 9) { pip = $0 }
                .ignoresSafeArea()
            switch playback.phase {
            case .gone(let message):
                ContentUnavailableView(message, systemImage: "video.slash")
                    .foregroundStyle(.white)
            case .failed(let message):
                VStack(spacing: 12) {
                    Label(message, systemImage: "exclamationmark.triangle").foregroundStyle(.white)
                    Button("Try Again") { Task { await playback.retry(model: model) } }
                        .buttonStyle(.bordered)
                        .tint(.white)
                }
            case .loading:
                ProgressView().tint(.white)
            case .ready:
                EmptyView()
            }
            if controls, !isGone { bar.transition(.opacity) }
            // Above the controls and clear of them, so their shade never dims a caption.
            CaptionOverlay(video: playback.blob, time: playback.time)
                .padding(.bottom, controls && !isGone ? 230 : 48)
                .padding(.horizontal, 16)
        }
        .contentShape(Rectangle())
        .onTapGesture { withAnimation(.easeInOut(duration: 0.2)) { controls.toggle() } }
        .task {
            await playback.start(model: model, at: start, play: autoplay)
            if let asset = playback.asset {
                frames = await Posters.strip(playback.blob.id, asset: asset, duration: playback.duration, count: 12)
            }
        }
        .onChange(of: playback.duration) { _, duration in
            guard frames.isEmpty, let asset = playback.asset, duration > 0 else { return }
            Task { frames = await Posters.strip(playback.blob.id, asset: asset, duration: duration, count: 12) }
        }
    }

    private var isGone: Bool {
        if case .gone = playback.phase { return true }
        return false
    }

    /// Marks on the frame shown while paused at it.
    private var frameMarks: [Mark] {
        guard !playback.playing else { return [] }
        let now = playback.timeMs
        let frame = Int(1000 / playback.fps) + 1
        return marks.filter { mark in
            guard mark.blob == playback.blob.id, mark.region != nil, let time = mark.time else { return false }
            return abs(time.frameMs - now) <= frame
        }
    }

    private var markers: [ScrubberMarker] {
        marks.filter { $0.blob == playback.blob.id }.compactMap { mark in
            switch mark.time {
            case .at(let ms): ScrubberMarker(id: mark.id, number: mark.number, start: Double(ms) / 1000)
            case .segment(let start, let end):
                ScrubberMarker(id: mark.id, number: mark.number, start: Double(start) / 1000, end: Double(end) / 1000)
            case nil: nil
            }
        }
    }

    private var bar: some View {
        VStack(spacing: 10) {
            Spacer()
            HStack {
                Text(MarkFormat.time(playback.timeMs)).accessibilityIdentifier("video-time")
                Spacer()
                Text("-" + MarkFormat.time(max(0, playback.durationMs - playback.timeMs)))
            }
            .font(.caption.monospacedDigit())
            .foregroundStyle(.white.opacity(0.85))
            Scrubber(
                duration: playback.duration, time: playback.time, frames: frames, markers: markers,
                began: {
                    resume = playback.playing
                    playback.pause()
                    playback.scrubbing = true
                },
                moved: { playback.seek(to: $0, exact: false) },
                ended: {
                    playback.scrubbing = false
                    playback.seek(to: $0, exact: true)
                    if resume { playback.play() }
                },
                tapped: { marker in
                    playback.pause()
                    playback.seek(to: marker.start, exact: true)
                    Haptics.select()
                }
            )
            .frame(height: ScrubberView.stripHeight + 22)
            HStack(spacing: 0) {
                Menu {
                    Picker("Speed", selection: Binding(get: { playback.rate }, set: { playback.setRate($0) })) {
                        ForEach(Self.speeds, id: \.self) { Text(Self.speedLabel($0)).tag($0) }
                    }
                } label: {
                    Text(Self.speedLabel(playback.rate))
                        .font(.subheadline.weight(.semibold).monospacedDigit())
                        .frame(width: 44, height: 44)
                }
                .accessibilityLabel("Speed")
                .accessibilityIdentifier("video-speed")
                Spacer()
                RepeatButton(symbol: "backward.frame.fill", label: "Previous frame") { playback.step(-1) }
                    .accessibilityIdentifier("video-back")
                Spacer()
                Button { playback.toggle() } label: {
                    Image(systemName: playback.playing ? "pause.fill" : "play.fill")
                        .font(.system(size: 30))
                        .frame(width: 56, height: 56)
                }
                .accessibilityLabel(playback.playing ? "Pause" : "Play")
                .accessibilityIdentifier("video-play")
                Spacer()
                RepeatButton(symbol: "forward.frame.fill", label: "Next frame") { playback.step(1) }
                    .accessibilityIdentifier("video-forward")
                Spacer()
                Button { playback.muted.toggle() } label: {
                    Image(systemName: playback.muted ? "speaker.slash.fill" : "speaker.wave.2.fill")
                        .frame(width: 44, height: 44)
                }
                .accessibilityLabel(playback.muted ? "Unmute" : "Mute")
                .accessibilityIdentifier("video-mute")
            }
            .foregroundStyle(.white)
            HStack(spacing: 18) {
                RoutePicker().frame(width: 32, height: 32)
                    .accessibilityLabel("AirPlay")
                if !playback.blob.tracks.isEmpty {
                    CaptionMenu(video: playback.blob) { on in
                        Image(systemName: on ? "captions.bubble.fill" : "captions.bubble").frame(width: 44, height: 44)
                    }
                    .accessibilityIdentifier("video-cc")
                }
                if let pip {
                    Button { pip.isPictureInPictureActive ? pip.stopPictureInPicture() : pip.startPictureInPicture() } label: {
                        Image(systemName: "pip.enter").frame(width: 32, height: 32)
                    }
                    .accessibilityLabel("Picture in Picture")
                }
                Spacer()
            }
            .foregroundStyle(.white.opacity(0.85))
        }
        .padding(.horizontal, 16)
        .padding(.bottom, 8)
        .background(alignment: .bottom) {
            LinearGradient(colors: [.clear, .black.opacity(0.75)], startPoint: .top, endPoint: .bottom)
                .frame(height: 260)
                .ignoresSafeArea()
                .allowsHitTesting(false)
        }
    }

    static func speedLabel(_ rate: Float) -> String {
        rate == Float(Int(rate)) ? "\(Int(rate))×" : "\(String(format: "%g", rate))×"
    }
}

/// A button that acts once when tapped and repeats while held.
/// Repeats an action while held, starting only after a hold: a tap is one.
@MainActor
final class Repeater {
    static let delay: TimeInterval = 0.4
    static let interval: TimeInterval = 0.1
    private var timer: Timer?

    func begin(delay: TimeInterval = Repeater.delay, every interval: TimeInterval = Repeater.interval, _ action: @escaping @MainActor () -> Void) {
        stop()
        timer = Timer.scheduledTimer(withTimeInterval: delay, repeats: false) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                action()
                self.timer = Timer.scheduledTimer(withTimeInterval: interval, repeats: true) { _ in
                    MainActor.assumeIsolated { action() }
                }
            }
        }
    }

    func stop() {
        timer?.invalidate()
        timer = nil
    }
}

struct RepeatButton: View {
    let symbol: String
    let label: String
    let action: () -> Void
    @State private var repeater = Repeater()

    var body: some View {
        Image(systemName: symbol)
            .font(.title3)
            .frame(width: 44, height: 44)
            .contentShape(Rectangle())
            .onTapGesture { action() }
            .onLongPressGesture(minimumDuration: Repeater.delay) {
            } onPressingChanged: { pressing in
                if pressing { repeater.begin(action) } else { repeater.stop() }
            }
            .accessibilityElement()
            .accessibilityLabel(label)
            .accessibilityAddTraits(.isButton)
            .accessibilityAction { action() }
    }
}


// MARK: Captions

/// The cues of the track the owner turned on, drawn at the play head:
/// AVPlayer doesn't take a side-loaded WebVTT for a progressive MP4.
struct CaptionOverlay: View {
    @Environment(AppModel.self) private var model
    let video: Blob
    let time: Double
    var compact = false

    var body: some View {
        let store = model.subtitles
        let track = store.chosen(video)
        VStack {
            Spacer()
            if let text = Self.text(store, video: video, time: time) {
                Text(text)
                    .font(compact ? .caption.weight(.semibold) : .body.weight(.semibold))
                    .foregroundStyle(.white)
                    .multilineTextAlignment(.center)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 4)
                    .background(.black.opacity(0.7), in: RoundedRectangle(cornerRadius: 6))
                    .accessibilityIdentifier("captions")
            }
        }
        .allowsHitTesting(false)
        .task(id: track?.id) {
            if let track { _ = await store.load(track, model: model) }
        }
    }
}

extension CaptionOverlay {
    /// What shows at `time`: the chosen track's cues there, or nothing while off.
    static func text(_ store: SubtitleStore, video: Blob, time: Double) -> String? {
        guard let track = store.chosen(video), let cues = store.cues[track.id] else { return nil }
        let showing = WebVTT.showing(cues, at: Int((time * 1000).rounded()))
        return showing.isEmpty ? nil : showing.map(\.text).joined(separator: "\n")
    }
}

/// CC: off, or one of the video's tracks; the choice stays for that video on this device.
struct CaptionMenu<Label: View>: View {
    @Environment(AppModel.self) private var model
    let video: Blob
    @ViewBuilder var label: (Bool) -> Label

    var body: some View {
        let store = model.subtitles
        let chosen = store.chosen(video)
        Menu {
            Button {
                store.choose(nil, for: video)
            } label: {
                if chosen == nil { SwiftUI.Label("Off", systemImage: "checkmark") } else { Text("Off") }
            }
            ForEach(video.tracks) { track in
                Button {
                    store.choose(track, for: video)
                } label: {
                    if chosen?.id == track.id { SwiftUI.Label(track.title, systemImage: "checkmark") } else { Text(track.title) }
                }
            }
        } label: {
            label(chosen != nil)
        }
        .accessibilityLabel(chosen.map { "Captions, \($0.title)" } ?? "Captions off")
    }
}
