@preconcurrency import AVFoundation
import FeresaLink
import SwiftUI

/// The first start: the PC shows a code, the round camera reads it, and a line joins the two stars.
struct PairPage: View {
    @Environment(Model.self) private var model
    @Environment(\.openURL) private var openURL
    @State private var stage = Stage.scanning
    @State private var camera: Bool?
    /// The camera reads a code many times a second: one that will never work is not tried again, and any other
    /// only after a pause.
    @State private var refused: String?
    @State private var pauseEnds = Date.distantPast

    enum Stage: Equatable {
        case scanning, joining, joined(String), failed(String)
    }

    private var pc: String? { if case .joined(let pc) = stage { pc } else { nil } }

    var body: some View {
        VStack(spacing: 0) {
            words.fixedSize(horizontal: false, vertical: true).frame(minHeight: 130, alignment: .top).padding(.top, 58)
            lens
            TwoStars(joined: pc != nil, pc: pc ?? "PC").padding(.top, 60)
            Spacer(minLength: 20)
            if camera == false {
                Button("Allow the camera in Settings") {
                    if let url = URL(string: UIApplication.openSettingsURLString) { openURL(url) }
                }
                .buttonStyle(PillButton(main: true))
                .padding(.horizontal, 24)
                .padding(.bottom, 12)
            }
        }
        .frame(maxWidth: .infinity)
        .background(alignment: .top) { Sky().ignoresSafeArea() }
        .background(Color.page)
        .sensoryFeedback(.success, trigger: pc)
        .task { await start() }
    }

    private var words: some View {
        VStack(spacing: 8) {
            Text(title).type(26, .semibold).tracking(-0.5)
            Text(detail).type(17).foregroundStyle(Color.text2)
        }
        .multilineTextAlignment(.center)
        .padding(.horizontal, 32)
        .contentTransition(.opacity)
        .animation(.easeOut(duration: 0.3), value: stage)
        .accessibilityElement(children: .combine)
    }

    private var title: String {
        switch stage {
        case .scanning: "Scan the code on your PC"
        case .joining: "Connecting…"
        case .joined: "Connected"
        case .failed: "That did not work"
        }
    }

    private var detail: String {
        switch stage {
        case .scanning, .joining: "In Feresa on the PC, open Phone."
        case .joined: "Your phone and PC now know each other."
        case .failed(let why): why
        }
    }

    private var lens: some View {
        ZStack {
            Circle().fill(RadialGradient(
                colors: [Color(hex: 0x3b4048), Color(hex: 0x1b1e23)], center: .center, startRadius: 0, endRadius: 150))
            if camera == true, pc == nil { Scanner(found: found).clipShape(.circle) }
            if pc != nil {
                Image(systemName: "checkmark").type(64, .medium)
                    .transition(.scale(scale: 0.82).combined(with: .opacity))
            }
        }
        .frame(width: 300, height: 300)
        .overlay(Circle().strokeBorder(Color.hair2))
        .animation(.pop, value: pc)
        .accessibilityLabel("Camera")
    }

    private func start() async {
        #if DEBUG
        if let code = UserDefaults.standard.string(forKey: "PairCode") { return found(code) }
        if DemoScreen.asked != nil { return }
        #endif
        camera = await AVCaptureDevice.requestAccess(for: .video)
    }

    private func found(_ code: String) {
        guard stage != .joining, pc == nil, code != refused, Date() > pauseEnds else { return }
        stage = .joining
        Task {
            do {
                stage = .joined(try await model.pair(code))
                try? await Task.sleep(for: .seconds(2.2))
                await model.finishPairing()
            } catch {
                switch error {
                case PhoneError.NotACode, PhoneError.CodeRefused: refused = code
                default: pauseEnds = Date().addingTimeInterval(3)
                }
                stage = .failed(error.localizedDescription)
            }
        }
    }

    #if DEBUG
    init(joined: String? = nil) {
        if let joined { _stage = State(initialValue: .joined(joined)) }
    }
    #endif
}

private struct Scanner: UIViewRepresentable {
    let found: (String) -> Void

    func makeCoordinator() -> Eye { Eye(found: found) }

    func makeUIView(context: Context) -> Preview {
        let view = Preview()
        view.picture.session = context.coordinator.session
        view.picture.videoGravity = .resizeAspectFill
        context.coordinator.open()
        return view
    }

    func updateUIView(_ view: Preview, context: Context) { context.coordinator.found = found }

    static func dismantleUIView(_ view: Preview, coordinator: Eye) { coordinator.close() }

    final class Preview: UIView {
        override class var layerClass: AnyClass { AVCaptureVideoPreviewLayer.self }
        var picture: AVCaptureVideoPreviewLayer { layer as! AVCaptureVideoPreviewLayer }
    }

    final class Eye: NSObject, AVCaptureMetadataOutputObjectsDelegate {
        var found: (String) -> Void
        nonisolated(unsafe) let session = AVCaptureSession()
        // Starting and stopping a session blocks for up to a second.
        private let queue = DispatchQueue(label: "camera")

        init(found: @escaping (String) -> Void) { self.found = found }

        func open() {
            guard let camera = AVCaptureDevice.default(for: .video), let input = try? AVCaptureDeviceInput(device: camera),
                  session.canAddInput(input) else { return }
            session.addInput(input)
            let output = AVCaptureMetadataOutput()
            guard session.canAddOutput(output) else { return }
            session.addOutput(output)
            output.setMetadataObjectsDelegate(self, queue: .main)
            output.metadataObjectTypes = [.qr]
            queue.async { [session] in session.startRunning() }
        }

        func close() { queue.async { [session] in session.stopRunning() } }

        nonisolated func metadataOutput(
            _ output: AVCaptureMetadataOutput, didOutput objects: [AVMetadataObject], from connection: AVCaptureConnection
        ) {
            guard let code = objects.lazy.compactMap({ ($0 as? AVMetadataMachineReadableCodeObject)?.stringValue }).first
            else { return }
            MainActor.assumeIsolated { found(code) }
        }
    }
}
