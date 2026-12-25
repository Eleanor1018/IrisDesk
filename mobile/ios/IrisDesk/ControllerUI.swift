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
                        .id(session.epoch)
                }
                if scenePhase != .active {
                    Color(uiColor: .systemBackground)
                        .ignoresSafeArea()
                }
            }
            .tint(IrisPalette.accent)
            .preferredColorScheme(session.phase == .presenting || session.phase == .streaming ? .dark : nil)
            .onAppear {
                session.foreground(true)
            }
            .onChange(of: scenePhase) { newPhase in
                switch newPhase {
                case .active:
                    session.foreground(true)
                case .inactive:
                    session.suspendInput()
                case .background:
                    session.foreground(false)
                @unknown default:
                    break
                }
            }
        }
    }
}

private struct ConnectView: View {
    @ObservedObject var session: SessionController
    @Environment(\.colorScheme) private var colorScheme
    @State private var server = ""
    @State private var showConnect = false
    @State private var showSettings = false
    @State private var forgetTarget: SavedComputer?

    var body: some View {
        ZStack(alignment: .top) {
            Color(uiColor: .systemGroupedBackground).ignoresSafeArea()
            LinearGradient(
                colors: [IrisPalette.accent.opacity(colorScheme == .dark ? 0.16 : 0.09), .clear],
                startPoint: .top,
                endPoint: .bottom
            )
            .frame(height: 220)
            .ignoresSafeArea(edges: .top)

            ScrollView {
                VStack(alignment: .leading, spacing: 20) {
                    header
                    connectAction
                    notices
                    computersSection
                }
                .padding(.horizontal, 20)
                .padding(.top, 16)
                .padding(.bottom, 32)
                .frame(maxWidth: 540)
                .frame(maxWidth: .infinity)
            }
        }
        .sheet(isPresented: $showConnect) {
            ConnectSheet(session: session, server: $server)
        }
        .sheet(isPresented: $showSettings) {
            SettingsSheet(session: session, server: $server)
        }
        .confirmationDialog(
            forgetTarget.map { "移除“\($0.name)”？" } ?? "",
            isPresented: Binding(get: { forgetTarget != nil }, set: { if !$0 { forgetTarget = nil } }),
            titleVisibility: .visible
        ) {
            Button("移除", role: .destructive) {
                if let target = forgetTarget { session.forget(target.id) }
                forgetTarget = nil
            }
            Button("取消", role: .cancel) { forgetTarget = nil }
        }
    }

    private var header: some View {
        HStack(spacing: 12) {
            IrisMark(size: 48)
            Text("IrisDesk")
                .font(.title2.weight(.semibold))
                .foregroundStyle(.primary)
            Spacer()
            Button { showSettings = true } label: {
                Image(systemName: "gearshape")
                    .font(.system(size: 18, weight: .medium))
                    .foregroundStyle(.secondary)
                    .frame(width: 40, height: 40)
                    .background(Circle().fill(Color(uiColor: .secondarySystemGroupedBackground)))
                    .overlay(Circle().stroke(IrisPalette.accent.opacity(colorScheme == .dark ? 0.22 : 0.14), lineWidth: 1))
            }
            .buttonStyle(.plain)
            .accessibilityLabel("设置")
        }
    }

    private var connectAction: some View {
        Button { showConnect = true } label: {
            Label("共享码连接", systemImage: "link")
                .font(.body.weight(.semibold))
                .foregroundStyle(.white)
                .frame(maxWidth: .infinity)
                .frame(minHeight: 52)
                .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(IrisPalette.accent))
        }
        .buttonStyle(.plain)
    }

    @ViewBuilder
    private var notices: some View {
        if !session.errorMessage.isEmpty {
            HStack(spacing: 10) {
                Image(systemName: "exclamationmark.circle.fill").foregroundStyle(.red).accessibilityHidden(true)
                Text(session.errorMessage).font(.footnote).foregroundStyle(.primary)
                Spacer(minLength: 0)
            }
            .padding(12)
            .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(Color.red.opacity(colorScheme == .dark ? 0.16 : 0.1)))
        }
        if !session.directoryMessage.isEmpty {
            HStack(spacing: 10) {
                Image(systemName: "info.circle").foregroundStyle(IrisPalette.accent).accessibilityHidden(true)
                Text(session.directoryMessage).font(.footnote).foregroundStyle(.secondary)
                Spacer(minLength: 0)
            }
            .padding(12)
            .background(cardBackground(radius: 12))
        }
    }

    private var computersSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("已保存的电脑")
                .font(.subheadline.weight(.medium))
                .foregroundStyle(.secondary)
                .padding(.horizontal, 4)

            if session.computers.isEmpty {
                Text("暂无已保存的电脑")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 28)
                    .background(cardBackground(radius: 16))
            } else {
                VStack(spacing: 0) {
                    ForEach(Array(session.computers.enumerated()), id: \.element.id) { index, computer in
                        computerRow(computer)
                        if index < session.computers.count - 1 {
                            Divider().padding(.leading, 38)
                        }
                    }
                }
                .background(cardBackground(radius: 16))
            }
        }
    }

    private func computerRow(_ computer: SavedComputer) -> some View {
        let content = HStack(spacing: 12) {
            Circle()
                .fill(computer.online ? Color.green : Color(uiColor: .tertiaryLabel))
                .frame(width: 9, height: 9)
                .accessibilityHidden(true)
            Text(computer.name)
                .font(.body.weight(.medium))
                .foregroundStyle(computer.online ? .primary : .secondary)
                .lineLimit(1)
            Spacer(minLength: 8)
            Text(computer.online ? "在线" : "离线")
                .font(.footnote.weight(.medium))
                .foregroundStyle(computer.online ? Color.green : .secondary)
            if computer.online {
                Image(systemName: "chevron.right")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.tertiary)
                    .accessibilityHidden(true)
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 14)
        .contentShape(Rectangle())

        return Group {
            if computer.online {
                Button { session.dial(computer.id) } label: { content }.buttonStyle(.plain)
            } else {
                content
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel(computer.name)
        .accessibilityValue(computer.online ? "在线" : "离线")
        .accessibilityAction(named: "移除") { forgetTarget = computer }
        .contextMenu {
            Button(role: .destructive) { forgetTarget = computer } label: { Label("移除", systemImage: "trash") }
        }
    }

    private func cardBackground(radius: CGFloat) -> some View {
        RoundedRectangle(cornerRadius: radius, style: .continuous)
            .fill(Color(uiColor: .secondarySystemGroupedBackground))
            .overlay(
                RoundedRectangle(cornerRadius: radius, style: .continuous)
                    .stroke(IrisPalette.accent.opacity(colorScheme == .dark ? 0.18 : 0.1), lineWidth: 1)
            )
    }
}

private struct ConnectSheet: View {
    @ObservedObject var session: SessionController
    @Binding var server: String
    @Environment(\.dismiss) private var dismiss
    @State private var invite = ""
    @State private var pairName = ""
    @State private var showSettings = false

    private var trimmedInvite: String { invite.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var trimmedServer: String { server.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var isWAN: Bool { trimmedInvite.hasPrefix("WAN1-") }
    private var needsServer: Bool { isWAN && trimmedServer.isEmpty && !session.hasServer }
    private var canConnect: Bool { !trimmedInvite.isEmpty && !needsServer }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("共享码").font(.footnote.weight(.medium)).foregroundStyle(.secondary)
                        HStack(spacing: 8) {
                            SecureField("输入共享码", text: $invite)
                                .textInputAutocapitalization(.never)
                                .autocorrectionDisabled()
                                .submitLabel(.go)
                                .onSubmit { submit() }
                            Button {
                                if let text = UIPasteboard.general.string {
                                    invite = text.trimmingCharacters(in: .whitespacesAndNewlines)
                                }
                            } label: {
                                Label("粘贴", systemImage: "doc.on.clipboard")
                                    .font(.footnote.weight(.medium))
                                    .padding(.horizontal, 10)
                                    .padding(.vertical, 6)
                                    .background(Capsule().fill(IrisPalette.accent.opacity(0.14)))
                            }
                            .buttonStyle(.plain)
                            .foregroundStyle(IrisPalette.accent)
                        }
                        .padding(12)
                        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(Color(uiColor: .tertiarySystemFill)))
                    }

                    if isWAN {
                        VStack(alignment: .leading, spacing: 8) {
                            Text("记住为（选填）").font(.footnote.weight(.medium)).foregroundStyle(.secondary)
                            TextField("电脑名称", text: $pairName)
                                .autocorrectionDisabled()
                                .submitLabel(.go)
                                .onSubmit { submit() }
                                .padding(12)
                                .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(Color(uiColor: .tertiarySystemFill)))
                        }
                    }

                    if needsServer {
                        HStack {
                            Text("未配置服务器").font(.footnote).foregroundStyle(.secondary)
                            Spacer()
                            Button("前往设置") { showSettings = true }.font(.footnote.weight(.semibold))
                        }
                        .padding(12)
                        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(IrisPalette.accent.opacity(0.12)))
                    }

                    Button { submit() } label: {
                        Text("连接")
                            .font(.body.weight(.semibold))
                            .foregroundStyle(.white)
                            .frame(maxWidth: .infinity)
                            .frame(minHeight: 48)
                            .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(IrisPalette.accent.opacity(canConnect ? 1 : 0.4)))
                    }
                    .buttonStyle(.plain)
                    .disabled(!canConnect)
                }
                .padding(20)
            }
            .navigationTitle("共享码连接")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("取消") { dismiss() } } }
            .onDisappear {
                invite = ""
                pairName = ""
            }
            .sheet(isPresented: $showSettings) {
                SettingsSheet(session: session, server: $server)
            }
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
    }

    private func submit() {
        guard canConnect else { return }
        let code = trimmedInvite
        let name = isWAN ? pairName.trimmingCharacters(in: .whitespacesAndNewlines) : ""
        let srv = trimmedServer
        invite = ""
        pairName = ""
        dismiss()
        session.start(invite: code, server: srv, name: name)
    }
}

private struct SettingsSheet: View {
    @ObservedObject var session: SessionController
    @Binding var server: String
    @Environment(\.dismiss) private var dismiss
    @State private var confirmReset = false

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 8) {
                    Text("WSS 服务器").font(.footnote.weight(.medium)).foregroundStyle(.secondary)
                    HStack(spacing: 8) {
                        SecureField(session.hasServer ? "已保存，留空沿用" : "wss://", text: $server)
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                            .keyboardType(.URL)
                            .submitLabel(.done)
                            .onSubmit { dismiss() }
                        if !server.isEmpty {
                            Button { server = "" } label: {
                                Image(systemName: "xmark.circle.fill").foregroundStyle(.secondary)
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel("清除服务器")
                        }
                    }
                    .padding(12)
                    .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(Color(uiColor: .tertiarySystemFill)))
                    if session.canResetPairing {
                        Divider().padding(.top, 12)
                        Button(role: .destructive) {
                            confirmReset = true
                        } label: {
                            Text("重置配对")
                                .font(.subheadline.weight(.medium))
                                .foregroundStyle(.red)
                                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                    }
                }
                .padding(20)
            }
            .navigationTitle("设置")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("完成") { dismiss() } } }
            .confirmationDialog(
                "清除本机保存的所有配对？",
                isPresented: $confirmReset,
                titleVisibility: .visible
            ) {
                Button("取消", role: .cancel) {}
                Button("重置配对", role: .destructive) {
                    session.resetPairing()
                }
            }
        }
        .presentationDetents([.medium])
        .presentationDragIndicator(.visible)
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
