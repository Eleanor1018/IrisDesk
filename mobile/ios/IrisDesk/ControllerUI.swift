import SwiftUI
import UIKit

enum IrisPalette {
    static let accentUI = UIColor { trait in
        trait.userInterfaceStyle == .dark
            ? UIColor(red: 0.50, green: 0.41, blue: 0.98, alpha: 1)
            : UIColor(red: 0.39, green: 0.28, blue: 0.89, alpha: 1)
    }
    static let accent = Color(uiColor: accentUI)
    static let gradient = LinearGradient(
        colors: [Color(red: 0.37, green: 0.44, blue: 0.97), Color(red: 0.57, green: 0.33, blue: 0.95)],
        startPoint: .topLeading,
        endPoint: .bottomTrailing
    )
}

private struct IrisMark: View {
    let size: CGFloat

    var body: some View {
        ZStack {
            ForEach(0..<6, id: \.self) { index in
                Capsule()
                    .fill(IrisPalette.gradient.opacity(0.84))
                    .frame(width: size * 0.26, height: size * 0.50)
                    .offset(y: -size * 0.22)
                    .rotationEffect(.degrees(Double(index) * 60))
            }
            Circle()
                .fill(Color(uiColor: .systemGroupedBackground))
                .frame(width: size * 0.30, height: size * 0.30)
            Circle()
                .fill(IrisPalette.accent)
                .frame(width: size * 0.12, height: size * 0.12)
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}

@main
struct IrisDeskApp: App {
    @StateObject private var session = SessionController()
    @Environment(\.scenePhase) private var scenePhase

    var body: some Scene {
        WindowGroup {
            ZStack {
                switch session.phase {
                case .idle:
                    ConnectView(session: session)
                case .connecting:
                    ConnectingView(session: session)
                case .presenting, .streaming:
                    SessionView(session: session)
                }
                if scenePhase != .active {
                    Color(uiColor: .systemBackground)
                        .ignoresSafeArea()
                }
            }
            .tint(IrisPalette.accent)
            .preferredColorScheme(session.phase == .presenting || session.phase == .streaming ? .dark : nil)
            .onChange(of: scenePhase) { newPhase in
                if newPhase == .inactive {
                    session.suspendInput()
                } else if newPhase == .background {
                    session.stop()
                }
            }
        }
    }
}

private struct ConnectView: View {
    @ObservedObject var session: SessionController
    @State private var invite = ""
    @State private var server = ""
    @FocusState private var focusedField: Field?

    private enum Field: Hashable { case invite, server }

    private var trimmedInvite: String {
        invite.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    var body: some View {
        GeometryReader { proxy in
            ScrollView {
                VStack(spacing: 24) {
                    Spacer(minLength: 12)
                    VStack(spacing: 12) {
                        IrisMark(size: 56)
                        Text("IrisDesk")
                            .font(.title2.weight(.semibold))
                            .accessibilityAddTraits(.isHeader)
                    }

                    VStack(spacing: 0) {
                        HStack(spacing: 12) {
                            Image(systemName: "key.fill")
                                .foregroundStyle(IrisPalette.accent)
                                .frame(width: 22)
                                .accessibilityHidden(true)
                            SecureField("一次性邀请码", text: $invite)
                                .focused($focusedField, equals: .invite)
                                .textInputAutocapitalization(.never)
                                .autocorrectionDisabled(true)
                                .submitLabel(.go)
                                .onSubmit(connect)
                                .accessibilityLabel("一次性邀请码")
                            pasteButton(label: "粘贴邀请码") { invite = $0 }
                        }
                        .padding(.horizontal, 14)
                        .padding(.vertical, 10)

                        Divider().padding(.leading, 48)

                        HStack(spacing: 12) {
                            Image(systemName: "network")
                                .foregroundStyle(.secondary)
                                .frame(width: 22)
                                .accessibilityHidden(true)
                            TextField("信令服务器（可选）", text: $server)
                                .focused($focusedField, equals: .server)
                                .keyboardType(.URL)
                                .textInputAutocapitalization(.never)
                                .autocorrectionDisabled(true)
                                .submitLabel(.go)
                                .onSubmit(connect)
                                .accessibilityLabel("信令服务器地址")
                                .accessibilityHint("可选，留空表示局域网连接")
                            pasteButton(label: "粘贴服务器地址") { server = $0 }
                        }
                        .padding(.horizontal, 14)
                        .padding(.vertical, 10)
                    }
                    .background(Color(uiColor: .secondarySystemGroupedBackground))
                    .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 16, style: .continuous)
                            .strokeBorder(Color(uiColor: .separator).opacity(0.35), lineWidth: 0.5)
                    )

                    if !session.errorMessage.isEmpty {
                        HStack(alignment: .top, spacing: 10) {
                            Image(systemName: "exclamationmark.circle.fill")
                                .foregroundStyle(Color.red)
                                .accessibilityHidden(true)
                            Text(session.errorMessage)
                                .font(.footnote)
                                .foregroundStyle(Color.red)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .padding(12)
                        .background(Color.red.opacity(0.10))
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                        .accessibilityElement(children: .combine)
                    }

                    Button(action: connect) {
                        Text("连接")
                            .font(.body.weight(.semibold))
                            .frame(maxWidth: .infinity)
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.large)
                    .buttonBorderShape(.roundedRectangle(radius: 14))
                    .disabled(trimmedInvite.isEmpty)

                    Spacer(minLength: 16)
                }
                .frame(maxWidth: 420)
                .padding(.horizontal, 20)
                .frame(maxWidth: .infinity, minHeight: proxy.size.height)
            }
            .scrollDismissesKeyboard(.interactively)
        }
        .background(Color(uiColor: .systemGroupedBackground).ignoresSafeArea())
    }

    private func pasteButton(label: String, assign: @escaping (String) -> Void) -> some View {
        Button {
            if let text = UIPasteboard.general.string {
                assign(text.trimmingCharacters(in: .whitespacesAndNewlines))
            }
        } label: {
            Image(systemName: "doc.on.clipboard")
                .font(.callout)
                .foregroundStyle(.secondary)
                .frame(width: 34, height: 34)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }

    private func connect() {
        let code = trimmedInvite
        guard !code.isEmpty else { return }
        let target = server.trimmingCharacters(in: .whitespacesAndNewlines)
        focusedField = nil
        session.start(invite: code, server: target)
        invite = ""
    }
}

private struct ConnectingView: View {
    @ObservedObject var session: SessionController

    private var codeChars: [Character] { Array(session.checkCode) }

    var body: some View {
        GeometryReader { proxy in
            ScrollView {
                VStack(spacing: 28) {
                    Spacer(minLength: 16)
                    IrisMark(size: 48)
                    VStack(spacing: 14) {
                        HStack(spacing: 10) {
                            ProgressView().tint(IrisPalette.accent)
                            Text(codeChars.isEmpty ? "正在连接…" : "等待核对确认")
                                .font(.headline)
                        }
                        if !codeChars.isEmpty {
                            HStack(spacing: 8) {
                                ForEach(Array(codeChars.enumerated()), id: \.offset) { idx, ch in
                                    Text(String(ch))
                                        .font(.system(size: 30, weight: .semibold, design: .monospaced))
                                        .minimumScaleFactor(0.6)
                                        .frame(maxWidth: 48, minHeight: 58)
                                        .background(Color(uiColor: .secondarySystemGroupedBackground))
                                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                                        .overlay(
                                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                                .strokeBorder(Color(uiColor: .separator).opacity(0.35), lineWidth: 0.5)
                                        )
                                        .padding(.trailing, codeChars.count == 6 && idx == 2 ? 6 : 0)
                                }
                            }
                            .accessibilityElement(children: .ignore)
                            .accessibilityLabel("核对码")
                            .accessibilityValue(codeChars.map(String.init).joined(separator: " "))
                        }
                    }

                    Button(role: .cancel) {
                        session.stop()
                    } label: {
                        Text("取消")
                            .font(.body.weight(.medium))
                            .frame(maxWidth: .infinity)
                    }
                    .buttonStyle(.bordered)
                    .tint(Color.primary)
                    .controlSize(.large)
                    .buttonBorderShape(.roundedRectangle(radius: 14))
                    .frame(maxWidth: 260)

                    Spacer(minLength: 16)
                }
                .frame(maxWidth: 420)
                .padding(.horizontal, 20)
                .frame(maxWidth: .infinity, minHeight: proxy.size.height)
            }
        }
        .background(Color(uiColor: .systemGroupedBackground).ignoresSafeArea())
    }
}
