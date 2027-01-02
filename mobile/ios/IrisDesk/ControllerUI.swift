import SwiftUI
import UIKit

enum IrisPalette {
    static let accentUI = UIColor.systemIndigo
    static let accent = Color(uiColor: accentUI)
}

@main
struct IrisDeskApp: App {
    @StateObject private var session = SessionController()
    @State private var draft = ConnectionDraft()
    @State private var server = ""
    @Environment(\.scenePhase) private var scenePhase

    var body: some Scene {
        WindowGroup {
            ZStack {
                switch session.phase {
                case .idle:
                    ConnectView(session: session, server: $server, draft: $draft)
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
            .onChange(of: session.phase) { phase in
                switch phase {
                case .connecting:
                    draft = draft.retry
                case .streaming:
                    draft = ConnectionDraft()
                    server = ""
                case .idle, .presenting:
                    break
                }
            }
            .onChange(of: scenePhase) { newPhase in
                switch newPhase {
                case .active:
                    session.foreground(true)
                case .inactive:
                    session.suspendInput()
                case .background:
                    draft = draft.background
                    server = session.retainedServer(server)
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
    @Binding var server: String
    @Binding var draft: ConnectionDraft
    @State private var showSettings = false
    @State private var forgetTarget: SavedComputer?
    @FocusState private var focus: ConnectionForm.Field?

    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @State private var columns = NavigationSplitViewVisibility.all
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        GeometryReader { proxy in
            if horizontalSizeClass == .regular && proxy.size.width >= 760 {
                NavigationSplitView(columnVisibility: $columns) {
                    savedComputersSidebar
                        .navigationSplitViewColumnWidth(min: 245, ideal: 290, max: 350)
                } detail: {
                    NavigationStack {
                        connectForm(includeSavedComputers: false)
                    }
                }
                .navigationSplitViewStyle(.balanced)
            } else {
                NavigationStack {
                    connectForm(includeSavedComputers: true)
                }
            }
        }
        .sheet(isPresented: $showSettings) {
            SettingsSheet(session: session, server: $server)
        }
        .confirmationDialog(
            "移除已保存的电脑？",
            isPresented: Binding(
                get: { forgetTarget != nil },
                set: { if !$0 { forgetTarget = nil } }
            ),
            titleVisibility: .visible,
            presenting: forgetTarget
        ) { computer in
            Button("移除", role: .destructive) {
                session.forget(computer.id)
                forgetTarget = nil
            }
            Button("取消", role: .cancel) {
                forgetTarget = nil
            }
        } message: { computer in
            Text("移除“\(computer.name)”后，需要重新配对。")
        }
        .onChange(of: scenePhase) { newPhase in
            if newPhase == .background {
                focus = nil
                showSettings = false
                forgetTarget = nil
            }
        }
    }

    private func connectForm(includeSavedComputers: Bool) -> some View {
        Form {
            statusSections
            connection
            if includeSavedComputers && !session.computers.isEmpty {
                Section("已保存的电脑") {
                    ForEach(session.computers, id: \.id) { computer in
                        computerRow(computer)
                    }
                }
            }
        }
        .onChange(of: draft) { _ in session.clearAttemptError() }
        .onChange(of: server) { _ in session.clearAttemptError() }
        .scrollDismissesKeyboard(.interactively)
        .navigationTitle("IrisDesk")
        .toolbar {
            // A Section toolbar is instantiated once for each row by Form.
            ToolbarItemGroup(placement: .keyboard) {
                Spacer()
                Button("完成") { focus = nil }
            }
            ToolbarItem(placement: .navigationBarTrailing) {
                Button {
                    focus = nil
                    showSettings = true
                } label: {
                    Label("设置", systemImage: "gearshape")
                }
            }
        }
    }

    private var savedComputersSidebar: some View {
        List {
            if session.computers.isEmpty {
                Text("暂无已保存的电脑")
                    .foregroundStyle(.secondary)
            } else {
                ForEach(session.computers, id: \.id) { computer in
                    computerRow(computer)
                }
            }
        }
        .navigationTitle("电脑")
        .navigationBarTitleDisplayMode(.inline)
    }

    @ViewBuilder
    private var statusSections: some View {
        if !session.storageWarning.isEmpty {
            Section {
                Label(session.storageWarning, systemImage: "exclamationmark.triangle.fill")
                    .symbolRenderingMode(.multicolor)
            }
        }
        if !session.errorMessage.isEmpty {
            Section {
                Label(session.errorMessage, systemImage: "exclamationmark.triangle.fill")
                    .symbolRenderingMode(.multicolor)
            }
        }
        if !session.directoryMessage.isEmpty {
            Section {
                Text(session.directoryMessage)
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            }
        }
    }

    private var connection: some View {
        let needsServer = draft.remote && !session.hasServer(forDeviceID: draft.deviceMode) &&
            server.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        return ConnectionForm(draft: $draft, focus: $focus, connect: submit,
                              settings: { showSettings = true },
                              needsServer: needsServer, valid: draft.code != nil && !needsServer)
    }

    private func submit() {
        guard let code = draft.code else { return }
        let alias = draft.remote ? draft.name.trimmingCharacters(in: .whitespacesAndNewlines) : ""
        session.start(invite: code, server: server, name: alias)
        if session.phase != .idle { draft = draft.retry }
    }

    private func computerRow(_ computer: SavedComputer) -> some View {
        let label = VStack(alignment: .leading, spacing: 2) {
            Text(computer.name)
            Text(computer.online ? "在线" : "离线")
                .font(.footnote)
                .foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .contentShape(Rectangle())
        return Group {
            if computer.online {
                Button { session.dial(computer.id) } label: { label }
            } else {
                label
            }
        }
        .swipeActions(edge: .trailing, allowsFullSwipe: false) {
            Button(role: .destructive) {
                forgetTarget = computer
            } label: {
                Label("移除", systemImage: "trash")
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(computer.name)，\(computer.online ? "在线" : "离线")")
        .accessibilityHint(computer.online ? "轻点两下连接" : "当前离线，无法连接")
        .contextMenu {
            Button("移除", role: .destructive) { forgetTarget = computer }
        }
        .accessibilityAction(named: "移除") { forgetTarget = computer }
    }
}

private struct SettingsSheet: View {
    @ObservedObject var session: SessionController
    @Binding var server: String
    @Environment(\.dismiss) private var dismiss
    @State private var confirmReset = false

    var body: some View {
        NavigationStack {
            Form {
                Section("服务器") {
                    SecureField(session.hasServer ? "留空使用当前服务" : "wss://", text: $server)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .keyboardType(.URL)
                        .accessibilityLabel("WSS 服务器")
                        .submitLabel(.done)
                        .onSubmit { dismiss() }
                    if !server.isEmpty {
                        Button("清除自定义地址") { server = "" }
                    }
                }
                if session.canResetPairing {
                    Section {
                        Button("重置配对", role: .destructive) { confirmReset = true }
                    }
                }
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
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
    }
}

private struct ConnectingView: View {
    @ObservedObject var session: SessionController

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(spacing: 24) {
                    ProgressView()
                    Text(statusText)
                        .font(.headline)
                    if !session.preparingScreen && !session.checkCode.isEmpty {
                        Text(session.checkCode)
                            .font(.largeTitle.monospacedDigit().weight(.semibold))
                            .lineLimit(1)
                            .minimumScaleFactor(0.55)
                            .accessibilityLabel("核对码")
                            .accessibilityValue(session.checkCode.map(String.init).joined(separator: " "))
                    }
                }
                .frame(maxWidth: .infinity)
                .padding()
            }
            .navigationTitle("连接电脑")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("取消") { session.stop() }
                }
            }
            .onChange(of: session.preparingScreen) { preparing in
                if preparing {
                    UIAccessibility.post(notification: .announcement, argument: statusText)
                }
            }
        }
    }

    private var statusText: String {
        if session.preparingScreen { return "电脑已批准，正在准备屏幕…" }
        return session.checkCode.isEmpty ? "正在连接…" : "请核对电脑上的数字"
    }
}
