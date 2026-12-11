// Native PencilKit Red-Pen markup overlay for Skiff's in-app WKWebView surface.
//
// Freezes the active WKWebView viewport into a Retina snapshot underneath a transparent
// pencil-only PKCanvasView (0 ms 120 Hz ProMotion ink), provides a one-tap Red Pen / Vector
// Eraser toggle in the action pill, and composites a crisp lossless PNG (< 16 MiB) delivered
// directly to the active desktop window.
import PencilKit
import SwiftUI
import UIKit

/// Active drawing tool in Red-Pen Markup mode.
enum SurfaceMarkupTool: Equatable, Sendable {
    case redPen
    case vectorEraser

    var toastLabel: String {
        switch self {
        case .redPen: "Red Pen"
        case .vectorEraser: "Vector Eraser"
        }
    }

    mutating func toggle() {
        self = (self == .redPen) ? .vectorEraser : .redPen
    }

    @MainActor
    func makePKTool() -> any PKTool {
        switch self {
        case .redPen:
            PKInkingTool(.pen, color: .systemRed, width: 4)
        case .vectorEraser:
            PKEraserTool(.vector)
        }
    }
}

/// Lossless PNG compositor guaranteeing output stays strictly below the 16 MiB wire ceiling.
enum SurfaceMarkupCompositor {
    /// Strict ceiling below 16 MiB (leaving headroom for protocol framing).
    static let maxPNGBytes = 16 * 1024 * 1024 - 4096

    /// Composites `snapshot` and `drawing` into a single lossless PNG strictly under 16 MiB.
    static func renderPNG(
        snapshot: UIImage,
        drawing: PKDrawing,
        canvasSize: CGSize
    ) -> Data? {
        let baseSize = snapshot.size
        guard baseSize.width > 0, baseSize.height > 0 else { return nil }

        let normalizedDrawing = normalize(
            drawing: drawing,
            from: canvasSize,
            to: baseSize)
        let nativeScale = max(1, snapshot.scale)

        // Try native Retina scale first, stepping down gracefully only if a noisy page
        // pushes lossless PNG above the 16 MiB wire ceiling.
        let candidateScales: [CGFloat] = [
            nativeScale,
            max(1, nativeScale * 0.75),
            max(1, nativeScale * 0.5),
            1.0,
            0.75,
            0.5,
        ]
        var tried = Set<Int>()

        for scale in candidateScales {
            let key = Int((scale * 100).rounded())
            guard tried.insert(key).inserted else { continue }
            guard
                let png = compositeOnce(
                    snapshot: snapshot,
                    drawing: normalizedDrawing,
                    size: baseSize,
                    scale: scale)
            else { continue }
            if png.count <= maxPNGBytes {
                return png
            }
        }
        return nil
    }

    private static func normalize(
        drawing: PKDrawing,
        from canvasSize: CGSize,
        to targetSize: CGSize
    ) -> PKDrawing {
        guard !drawing.strokes.isEmpty else { return drawing }
        guard canvasSize.width > 0, canvasSize.height > 0 else { return drawing }
        let dx = abs(canvasSize.width - targetSize.width)
        let dy = abs(canvasSize.height - targetSize.height)
        guard dx > 0.5 || dy > 0.5 else { return drawing }
        let transform = CGAffineTransform(
            scaleX: targetSize.width / canvasSize.width,
            y: targetSize.height / canvasSize.height)
        return drawing.transformed(using: transform)
    }

    private static func compositeOnce(
        snapshot: UIImage,
        drawing: PKDrawing,
        size: CGSize,
        scale: CGFloat
    ) -> Data? {
        let rect = CGRect(origin: .zero, size: size)
        let format = UIGraphicsImageRendererFormat()
        format.scale = scale
        format.opaque = true
        let renderer = UIGraphicsImageRenderer(size: size, format: format)
        let image = renderer.image { _ in
            snapshot.draw(in: rect)
            if !drawing.strokes.isEmpty {
                let ink = drawing.image(from: rect, scale: scale)
                ink.draw(in: rect)
            }
        }
        return image.pngData()
    }
}

/// Observable state for one active Red-Pen Markup session over a frozen `WKWebView` snapshot.
@MainActor
@Observable
final class SurfaceMarkupSession {
    private static let maxUndoSteps = 50

    let snapshot: UIImage
    private(set) var tool: SurfaceMarkupTool = .redPen
    private(set) var drawing: PKDrawing = PKDrawing()
    private(set) var canUndo: Bool = false
    private(set) var isExporting: Bool = false
    private(set) var drawingRevision: UInt64 = 0

    @ObservationIgnored private var undoStack: [PKDrawing] = []
    @ObservationIgnored var canvasPointSize: CGSize

    init(snapshot: UIImage) {
        self.snapshot = snapshot
        self.canvasPointSize = snapshot.size
    }

    var hasInk: Bool {
        !drawing.strokes.isEmpty
    }

    @discardableResult
    func toggleTool() -> SurfaceMarkupTool {
        tool.toggle()
        return tool
    }

    func recordUserDrawing(_ updated: PKDrawing) {
        if updated.strokes.count == drawing.strokes.count,
            updated.dataRepresentation() == drawing.dataRepresentation()
        {
            return
        }
        pushUndoSnapshot(drawing)
        drawing = updated
    }

    func undo() {
        guard let previous = undoStack.popLast() else { return }
        canUndo = !undoStack.isEmpty
        drawing = previous
        drawingRevision &+= 1
    }

    func clear() {
        guard !drawing.strokes.isEmpty else { return }
        pushUndoSnapshot(drawing)
        drawing = PKDrawing()
        drawingRevision &+= 1
    }

    func exportPNG() async -> Data? {
        guard !isExporting else { return nil }
        isExporting = true
        defer { isExporting = false }

        let snapshot = self.snapshot
        let drawing = self.drawing
        let canvasSize = self.canvasPointSize
        return await Task.detached(priority: .userInitiated) {
            SurfaceMarkupCompositor.renderPNG(
                snapshot: snapshot,
                drawing: drawing,
                canvasSize: canvasSize)
        }.value
    }

    private func pushUndoSnapshot(_ prior: PKDrawing) {
        undoStack.append(prior)
        if undoStack.count > Self.maxUndoSteps {
            undoStack.removeFirst(undoStack.count - Self.maxUndoSteps)
        }
        canUndo = !undoStack.isEmpty
    }
}

// MARK: - PencilKit UIKit Canvas Host

/// Hosts the frozen `WKWebView` snapshot beneath a transparent `PKCanvasView` locked to the
/// snapshot's exact aspect ratio.
@MainActor
private final class SurfaceMarkupCanvasView: UIView, PKCanvasViewDelegate {
    private let imageView = UIImageView()
    private let canvasView = PKCanvasView()

    private var appliedTool: SurfaceMarkupTool?
    private var appliedRevision: UInt64 = 0
    private var isApplyingProgrammaticDrawing = false

    var onDrawingChanged: (@MainActor (PKDrawing) -> Void)?
    var onCanvasSizeChanged: (@MainActor (CGSize) -> Void)?

    init(snapshot: UIImage) {
        super.init(frame: .zero)
        backgroundColor = UIColor(white: 0.08, alpha: 1)

        imageView.image = snapshot
        imageView.contentMode = .scaleToFill
        imageView.isUserInteractionEnabled = false
        addSubview(imageView)

        canvasView.backgroundColor = .clear
        canvasView.isOpaque = false
        canvasView.drawingPolicy = .pencilOnly
        canvasView.isScrollEnabled = false
        canvasView.bounces = false
        canvasView.minimumZoomScale = 1
        canvasView.maximumZoomScale = 1
        canvasView.contentInsetAdjustmentBehavior = .never
        canvasView.showsHorizontalScrollIndicator = false
        canvasView.showsVerticalScrollIndicator = false
        canvasView.delegate = self
        addSubview(canvasView)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("SurfaceMarkupCanvasView is constructed programmatically")
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        let stageFrame = fittedStageFrame(for: imageView.image?.size ?? bounds.size, in: bounds)
        imageView.frame = stageFrame
        canvasView.frame = stageFrame
        canvasView.contentSize = stageFrame.size
        if stageFrame.size.width > 0, stageFrame.size.height > 0 {
            onCanvasSizeChanged?(stageFrame.size)
        }
    }

    func apply(tool: SurfaceMarkupTool, drawing: PKDrawing, revision: UInt64) {
        if appliedTool != tool {
            appliedTool = tool
            canvasView.tool = tool.makePKTool()
        }
        if appliedRevision != revision {
            appliedRevision = revision
            isApplyingProgrammaticDrawing = true
            canvasView.drawing = drawing
            isApplyingProgrammaticDrawing = false
        }
    }

    private func fittedStageFrame(for imageSize: CGSize, in container: CGRect) -> CGRect {
        guard imageSize.width > 0, imageSize.height > 0,
            container.width > 0, container.height > 0
        else {
            return container
        }
        // Match the frozen WKWebView 1:1 whenever container size matches snapshot size.
        if abs(container.width - imageSize.width) <= 1,
            abs(container.height - imageSize.height) <= 1
        {
            return container
        }
        let scale = min(container.width / imageSize.width, container.height / imageSize.height)
        let width = floor(imageSize.width * scale)
        let height = floor(imageSize.height * scale)
        return CGRect(
            x: container.minX + floor((container.width - width) / 2),
            y: container.minY + floor((container.height - height) / 2),
            width: width,
            height: height)
    }

    // MARK: PKCanvasViewDelegate

    func canvasViewDrawingDidChange(_ canvasView: PKCanvasView) {
        guard !isApplyingProgrammaticDrawing else { return }
        onDrawingChanged?(canvasView.drawing)
    }
}

private struct SurfaceMarkupCanvasRepresentable: UIViewRepresentable {
    let session: SurfaceMarkupSession

    func makeUIView(context: Context) -> SurfaceMarkupCanvasView {
        let view = SurfaceMarkupCanvasView(snapshot: session.snapshot)
        view.onDrawingChanged = { [weak session] drawing in
            session?.recordUserDrawing(drawing)
        }
        view.onCanvasSizeChanged = { [weak session] size in
            session?.canvasPointSize = size
        }
        view.apply(
            tool: session.tool,
            drawing: session.drawing,
            revision: session.drawingRevision)
        return view
    }

    func updateUIView(_ view: SurfaceMarkupCanvasView, context: Context) {
        view.apply(
            tool: session.tool,
            drawing: session.drawing,
            revision: session.drawingRevision)
    }
}

// MARK: - SwiftUI Overlay & Floating Action Pill

/// Full-viewport Red-Pen Markup canvas paired with a top mode banner and minimal bottom pill.
struct SurfaceMarkupOverlay: View {
    let session: SurfaceMarkupSession
    let bottomInset: CGFloat
    var onToggleTool: (() -> Void)? = nil
    let onCancel: () -> Void
    let onSendImage: () -> Void

    var body: some View {
        SurfaceMarkupCanvasRepresentable(session: session)
            .overlay(alignment: .top) {
                modeBanner
                    .padding(.top, 12)
            }
            .overlay(alignment: .bottom) {
                actionPill
                    .padding(.bottom, max(bottomInset, 14) + 6)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var modeBanner: some View {
        HStack(spacing: 8) {
            HStack(spacing: 6) {
                Circle()
                    .fill(Color.red)
                    .frame(width: 8, height: 8)
                Text("Red-Pen Markup")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.primary)
                Text("· Scroll locked")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }

            Rectangle()
                .fill(Color.white.opacity(0.2))
                .frame(width: 0.5, height: 14)

            Button("Cancel", action: onCancel)
                .font(.caption.weight(.semibold))
                .foregroundStyle(.red)
                .buttonStyle(.plain)
                .disabled(session.isExporting)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
        .glassEffect(.regular.tint(Color.red.opacity(0.24)), in: .capsule)
        .overlay {
            Capsule()
                .strokeBorder(Color.red.opacity(0.45), lineWidth: 0.75)
                .allowsHitTesting(false)
        }
        .transition(.opacity.combined(with: .move(edge: .top)))
    }

    private var actionPill: some View {
        GlassEffectContainer(spacing: 8) {
            HStack(spacing: 6) {
                toolToggleButton

                iconButton(
                    systemName: "arrow.uturn.backward",
                    label: "Undo",
                    disabled: !session.canUndo || session.isExporting,
                    action: { session.undo() })

                iconButton(
                    systemName: "trash",
                    label: "Clear",
                    disabled: !session.hasInk || session.isExporting,
                    action: { session.clear() })

                Rectangle()
                    .fill(Color.white.opacity(0.18))
                    .frame(width: 0.5, height: 18)
                    .padding(.horizontal, 2)

                Button("Cancel", action: onCancel)
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 7)
                    .contentShape(.capsule)
                    .buttonStyle(.plain)
                    .disabled(session.isExporting)

                Button(action: onSendImage) {
                    HStack(spacing: 5) {
                        if session.isExporting {
                            ProgressView()
                                .controlSize(.small)
                        } else {
                            Image(systemName: "arrow.up.circle.fill")
                                .font(.subheadline.weight(.semibold))
                        }
                        Text("Send Image")
                            .font(.subheadline.weight(.semibold))
                    }
                    .padding(.horizontal, 13)
                    .padding(.vertical, 7)
                    .contentShape(.capsule)
                }
                .buttonStyle(.glassProminent)
                .disabled(session.isExporting)
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .glassEffect(.regular, in: .capsule)
        }
        .transition(.opacity.combined(with: .move(edge: .bottom)))
    }

    private var toolToggleButton: some View {
        let isEraser = session.tool == .vectorEraser
        let disabled = session.isExporting
        return Button {
            if let onToggleTool {
                onToggleTool()
            } else {
                _ = session.toggleTool()
            }
        } label: {
            Image(systemName: isEraser ? "eraser" : "pencil.tip")
                .font(.subheadline.weight(isEraser ? .semibold : .medium))
                .frame(width: 32, height: 32)
                .background(
                    isEraser ? Color.white.opacity(0.22) : Color.clear,
                    in: .circle)
                .contentShape(.circle)
        }
        .buttonStyle(.plain)
        .foregroundStyle(
            disabled
                ? AnyShapeStyle(.tertiary)
                : (isEraser ? AnyShapeStyle(.primary) : AnyShapeStyle(Color.red)))
        .disabled(disabled)
        .accessibilityLabel(isEraser ? "Vector Eraser" : "Red Pen")
        .accessibilityHint(isEraser ? "Switch to Red Pen" : "Switch to Vector Eraser")
    }

    @ViewBuilder
    private func iconButton(
        systemName: String,
        label: String,
        disabled: Bool,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Image(systemName: systemName)
                .font(.subheadline.weight(.medium))
                .frame(width: 32, height: 32)
                .contentShape(.circle)
        }
        .buttonStyle(.plain)
        .foregroundStyle(disabled ? .tertiary : .primary)
        .disabled(disabled)
        .accessibilityLabel(label)
    }
}
