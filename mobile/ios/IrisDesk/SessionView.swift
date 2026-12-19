import SwiftUI
import UIKit

private struct ShortcutItem: Identifiable {
    let id: String
    let title: String
    let label: String
    let code: UInt16
    let command: Bool

    static let all: [ShortcutItem] = [
        ShortcutItem(id: "c", title: "⌘C", label: "复制", code: 0x06, command: true),
        ShortcutItem(id: "v", title: "⌘V", label: "粘贴", code: 0x19, command: true),
        ShortcutItem(id: "z", title: "⌘Z", label: "撤销", code: 0x1D, command: true),
        ShortcutItem(id: "esc", title: "Esc", label: "退出键", code: 0x29, command: false),
        ShortcutItem(id: "ret", title: "回车", label: "回车", code: 0x28, command: false),
        ShortcutItem(id: "tab", title: "Tab", label: "制表键", code: 0x2B, command: false),
        ShortcutItem(id: "del", title: "删除", label: "删除", code: 0x2A, command: false),
        ShortcutItem(id: "l", title: "←", label: "左方向键", code: 0x50, command: false),
        ShortcutItem(id: "u", title: "↑", label: "上方向键", code: 0x52, command: false),
        ShortcutItem(id: "d", title: "↓", label: "下方向键", code: 0x51, command: false),
        ShortcutItem(id: "r", title: "→", label: "右方向键", code: 0x4F, command: false)
    ]
}

struct SessionView: View {
    @ObservedObject var session: SessionController
    @Environment(\.scenePhase) private var scenePhase
    @StateObject private var inputBridge = InputBarBridge()
    @State private var showInputBar = false
    @State private var zoomScale: CGFloat = 1.0
    @State private var zoomResetToken = 0
    @State private var inputResetToken = 0
    @State private var lastWindowSize: CGSize = .zero

    var body: some View {
        ZStack {
            Color.black.ignoresSafeArea()
            GeometryReader { windowProxy in
                Color.clear
                    .onAppear { lastWindowSize = windowProxy.size }
                    .onChange(of: windowProxy.size) { newSize in
                        if lastWindowSize != .zero, newSize != lastWindowSize {
                            if newSize.width != lastWindowSize.width {
                                inputBridge.discard()
                            }
                            inputResetToken &+= 1
                            session.suspendInput()
                        }
                        lastWindowSize = newSize
                    }
            }
            .ignoresSafeArea()

            VStack(spacing: 0) {
                topBar
                RemoteVideoSurfaceView(
                    session: session,
                    canControl: session.canControl,
                    zoomResetToken: zoomResetToken,
                    inputResetToken: inputResetToken,
                    onZoomScaleChange: { zoomScale = $0 }
                )
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .overlay(alignment: .bottom) {
                    if session.phase == .presenting {
                        HStack(spacing: 8) {
                            ProgressView().controlSize(.small).tint(Color.white)
                            Text("等待首帧")
                                .font(.footnote.weight(.medium))
                                .foregroundStyle(Color.white.opacity(0.92))
                        }
                        .padding(.horizontal, 14)
                        .padding(.vertical, 8)
                        .background(.ultraThinMaterial)
                        .clipShape(Capsule())
                        .padding(.bottom, 20)
                        .allowsHitTesting(false)
                    }
                }

                if showInputBar && session.canControl {
                    inputBar
                }
            }
        }
        .onChange(of: session.canControl) { controllable in
            if !controllable {
                inputBridge.discard()
                showInputBar = false
                inputResetToken &+= 1
                session.suspendInput()
            }
        }
        .onChange(of: scenePhase) { newPhase in
            if newPhase != .active {
                inputBridge.discard()
                inputResetToken &+= 1
            }
        }
        .onDisappear {
            inputBridge.discard()
            session.suspendInput()
        }
    }

    private var topBar: some View {
        HStack(spacing: 10) {
            Button {
                inputBridge.discard()
                session.stop()
            } label: {
                HStack(spacing: 5) {
                    Image(systemName: "xmark").font(.caption.weight(.bold))
                    Text("断开").font(.subheadline.weight(.semibold))
                }
                .lineLimit(1)
                .fixedSize(horizontal: true, vertical: false)
                .foregroundStyle(Color(red: 1.0, green: 0.45, blue: 0.45))
                .padding(.horizontal, 12)
                .frame(minHeight: 34)
                .background(Color.red.opacity(0.22))
                .clipShape(Capsule())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("断开连接")

            HStack(spacing: 6) {
                Circle()
                    .fill(session.canControl ? IrisPalette.accent : Color.secondary)
                    .frame(width: 7, height: 7)
                Text(session.canControl ? "可控制" : "仅观看")
                    .font(.caption.weight(.medium))
                    .foregroundStyle(session.canControl ? Color.white : Color.secondary)
            }
            .lineLimit(1)
            .fixedSize(horizontal: true, vertical: false)
            .padding(.horizontal, 10)
            .frame(minHeight: 30)
            .background(Color.white.opacity(0.08))
            .clipShape(Capsule())
            .accessibilityElement(children: .combine)

            Spacer(minLength: 4)

            if zoomScale > 1.01 {
                Button {
                    zoomResetToken &+= 1
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: "arrow.down.right.and.arrow.up.left").font(.caption2.weight(.semibold))
                        Text(String(format: "%.1f×", zoomScale)).font(.caption.weight(.semibold)).monospacedDigit()
                    }
                    .foregroundStyle(Color.white)
                    .padding(.horizontal, 10)
                    .frame(minHeight: 34)
                    .background(Color.white.opacity(0.12))
                    .clipShape(Capsule())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("重置缩放")
                .accessibilityValue(String(format: "%.1f倍", zoomScale))
            }

            Button {
                if showInputBar { inputBridge.discard() }
                showInputBar.toggle()
            } label: {
                Image(systemName: showInputBar ? "keyboard.chevron.compact.down" : "keyboard")
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(Color.white)
                    .frame(width: 40, height: 34)
                    .background(showInputBar && session.canControl ? IrisPalette.accent : Color.white.opacity(0.12))
                    .clipShape(Capsule())
            }
            .buttonStyle(.plain)
            .disabled(!session.canControl)
            .opacity(session.canControl ? 1 : 0.35)
            .accessibilityLabel(showInputBar ? "隐藏输入栏" : "显示输入栏")
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
        .background(Color(white: 0.08))
        .overlay(alignment: .bottom) {
            Rectangle().fill(Color.white.opacity(0.09)).frame(height: 0.5)
        }
    }

    private var inputBar: some View {
        VStack(spacing: 8) {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    ForEach(ShortcutItem.all) { item in
                        Button {
                            guard session.canControl else { return }
                            session.shortcut(item.code, command: item.command)
                        } label: {
                            Text(item.title)
                                .font(.caption.weight(.medium))
                                .foregroundStyle(Color.white)
                                .padding(.horizontal, 11)
                                .frame(minWidth: 36, minHeight: 32)
                                .background(Color(white: 0.18))
                                .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                        }
                        .buttonStyle(.plain)
                        .disabled(!session.canControl)
                        .accessibilityLabel(item.label)
                    }
                }
                .padding(.horizontal, 12)
            }

            HStack(spacing: 8) {
                CommitTextField(bridge: inputBridge, canControl: session.canControl) { text in
                    session.sendText(text)
                }
                .frame(height: 36)
                .padding(.horizontal, 10)
                .background(Color(white: 0.16))
                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))

                Button {
                    inputBridge.submit(canControl: session.canControl) { text in
                        session.sendText(text)
                    }
                } label: {
                    Text("发送")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(Color.white)
                        .padding(.horizontal, 14)
                        .frame(height: 36)
                        .background(IrisPalette.accent.opacity(inputBridge.canSend && session.canControl ? 1 : 0.35))
                        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                }
                .buttonStyle(.plain)
                .disabled(!session.canControl || !inputBridge.canSend)
                .accessibilityLabel("发送文本")
            }
            .padding(.horizontal, 12)
        }
        .padding(.vertical, 8)
        .background(Color(white: 0.09))
        .overlay(alignment: .top) {
            Rectangle().fill(Color.white.opacity(0.10)).frame(height: 0.5)
        }
    }
}

@MainActor
private final class InputBarBridge: ObservableObject {
    @Published private(set) var canSend = false
    weak var textField: UITextField?
    private var generation = 0

    func syncState(canControl: Bool) {
        let ready = canControl && textField?.markedTextRange == nil && !(textField?.text ?? "").isEmpty
        guard ready != canSend else { return }
        generation &+= 1
        let expected = generation
        Task { @MainActor [weak self] in
            guard let self, self.generation == expected else { return }
            self.canSend = ready
        }
    }

    func clearSendState() {
        generation &+= 1
        guard canSend else { return }
        let expected = generation
        Task { @MainActor [weak self] in
            guard let self, self.generation == expected else { return }
            self.canSend = false
        }
    }

    func submit(canControl: Bool, send: (String) -> Void) {
        guard canControl, let field = textField, field.markedTextRange == nil,
              let text = field.text, !text.isEmpty else { return }
        generation &+= 1
        field.text = ""
        canSend = false
        send(text)
    }

    func discard() {
        generation &+= 1
        if let field = textField {
            field.unmarkText()
            field.text = ""
            if field.isFirstResponder { field.resignFirstResponder() }
        }
        if canSend { canSend = false }
    }
}

private struct CommitTextField: UIViewRepresentable {
    let bridge: InputBarBridge
    let canControl: Bool
    let onSubmit: (String) -> Void

    func makeCoordinator() -> Coordinator {
        Coordinator(bridge: bridge, canControl: canControl, onSubmit: onSubmit)
    }

    func makeUIView(context: Context) -> UITextField {
        let field = UITextField(frame: .zero)
        field.delegate = context.coordinator
        field.attributedPlaceholder = NSAttributedString(
            string: "输入文本后发送",
            attributes: [.foregroundColor: UIColor(white: 1, alpha: 0.45)]
        )
        field.textColor = .white
        field.tintColor = IrisPalette.accentUI
        field.font = .preferredFont(forTextStyle: .callout)
        field.adjustsFontForContentSizeCategory = true
        field.autocorrectionType = .no
        field.spellCheckingType = .no
        field.smartQuotesType = .no
        field.smartDashesType = .no
        field.smartInsertDeleteType = .no
        field.autocapitalizationType = .none
        field.returnKeyType = .send
        field.enablesReturnKeyAutomatically = true
        field.keyboardAppearance = .dark
        field.overrideUserInterfaceStyle = .dark
        field.setContentHuggingPriority(.defaultLow, for: .horizontal)
        field.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        field.setContentHuggingPriority(.required, for: .vertical)
        field.addTarget(context.coordinator, action: #selector(Coordinator.handleEditingChanged(_:)), for: .editingChanged)
        field.accessibilityLabel = "远程文本输入"
        bridge.textField = field
        return field
    }

    func updateUIView(_ uiView: UITextField, context: Context) {
        context.coordinator.canControl = canControl
        context.coordinator.onSubmit = onSubmit
        bridge.textField = uiView
        uiView.isEnabled = canControl
        if !canControl {
            uiView.unmarkText()
            if !(uiView.text ?? "").isEmpty { uiView.text = "" }
            if uiView.isFirstResponder { uiView.resignFirstResponder() }
            bridge.clearSendState()
        }
    }

    static func dismantleUIView(_ uiView: UITextField, coordinator: Coordinator) {
        uiView.unmarkText()
        uiView.text = ""
        if uiView.isFirstResponder { uiView.resignFirstResponder() }
        if coordinator.bridge.textField === uiView { coordinator.bridge.textField = nil }
        coordinator.bridge.clearSendState()
    }

    @MainActor
    final class Coordinator: NSObject, UITextFieldDelegate {
        let bridge: InputBarBridge
        var canControl: Bool
        var onSubmit: (String) -> Void

        init(bridge: InputBarBridge, canControl: Bool, onSubmit: @escaping (String) -> Void) {
            self.bridge = bridge
            self.canControl = canControl
            self.onSubmit = onSubmit
        }

        @objc func handleEditingChanged(_ textField: UITextField) {
            bridge.syncState(canControl: canControl)
        }

        func textFieldDidChangeSelection(_ textField: UITextField) {
            bridge.syncState(canControl: canControl)
        }

        func textFieldShouldReturn(_ textField: UITextField) -> Bool {
            bridge.submit(canControl: canControl, send: onSubmit)
            return false
        }

        func textFieldDidEndEditing(_ textField: UITextField) {
            textField.unmarkText()
            if !(textField.text ?? "").isEmpty { textField.text = "" }
            bridge.clearSendState()
        }
    }
}
