import SwiftUI

struct ConnectionForm: View {
    @Binding var draft: ConnectionDraft
    @FocusState.Binding var focus: Field?
    let connect: () -> Void
    let settings: () -> Void
    let needsServer: Bool
    let valid: Bool

    @Environment(\.dynamicTypeSize) private var typeSize
    @State private var editingExistingID = false
    @State private var rejectedName = false

    enum Field: Hashable {
        case id
        case pin
        case invite
        case name
    }

    var body: some View {
        Section {
            let mode = Picker("连接方式", selection: modeBinding) {
                Text("设备 ID").tag(true)
                Text("共享码").tag(false)
            }
            if typeSize.isAccessibilitySize {
                mode.pickerStyle(.menu)
            } else {
                mode.pickerStyle(.segmented).labelsHidden().accessibilityLabel("连接方式")
            }

            LabeledContent("连接信息") {
                PasteButton(payloadType: String.self) { items in
                    focus = nil
                    draft.paste(items.count == 1 ? items[0] : "")
                }
                .accessibilityLabel("粘贴连接信息")
            }
        }

        Section {
            if draft.deviceMode {
                LabeledContent("设备 ID") {
                    TextField("设备 ID", text: idBinding, prompt: Text("9 位数字"))
                        .keyboardType(.numberPad)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .monospacedDigit()
                        .focused($focus, equals: .id)
                        .onChange(of: focus) { field in
                            if field == .id { editingExistingID = !draft.id.isEmpty }
                        }
                        .submitLabel(.next)
                        .onSubmit {
                            if DeskEntry.validID(draft.id) {
                                focus = .pin
                            }
                        }
                        .accessibilityLabel("设备 ID")
                        .multilineTextAlignment(typeSize.isAccessibilitySize ? .leading : .trailing)
                }

                LabeledContent("验证码") {
                    SecureField("验证码", text: pinBinding, prompt: Text("10 位"))
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .focused($focus, equals: .pin)
                        .submitLabel(draft.remote ? .next : .go)
                        .onSubmit {
                            focus = .name
                        }
                        .accessibilityLabel("验证码")
                        .multilineTextAlignment(typeSize.isAccessibilitySize ? .leading : .trailing)
                }
            } else {
                LabeledContent("共享码") {
                    SecureField("共享码", text: inviteBinding, prompt: Text("粘贴共享码"))
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .focused($focus, equals: .invite)
                        .submitLabel(draft.remote ? .next : .go)
                        .onSubmit {
                            if draft.remote {
                                focus = .name
                            } else if valid {
                                focus = nil
                                connect()
                            }
                        }
                        .accessibilityLabel("共享码")
                        .multilineTextAlignment(typeSize.isAccessibilitySize ? .leading : .trailing)
                }
            }

            if draft.remote {
                LabeledContent("备注") {
                    TextField("备注", text: nameBinding, prompt: Text("选填"))
                        .focused($focus, equals: .name)
                        .submitLabel(.go)
                        .onSubmit {
                            if valid {
                                focus = nil
                                connect()
                            }
                        }
                        .accessibilityLabel("备注")
                        .multilineTextAlignment(typeSize.isAccessibilitySize ? .leading : .trailing)
                }
            }
        } footer: {
            if let error = validationMessage {
                Label(error, systemImage: "exclamationmark.circle")
                    .foregroundStyle(.primary)
            }
        }

        Section {
            Button {
                focus = nil
                connect()
            } label: {
                Text("连接").frame(maxWidth: .infinity)
            }
            .disabled(!valid)
        }

        if needsServer {
            Section {
                Button("设置连接服务器") {
                    focus = nil
                    settings()
                }
            }
        }
    }

    private var validationMessage: String? {
        if !draft.error.isEmpty { return draft.error }
        if rejectedName && draft.remote && focus == .name { return "请勿在备注中粘贴连接信息。" }
        if !draft.deviceMode {
            return draft.invite.isEmpty || draft.code != nil ? nil : "请检查共享码。"
        }
        if !draft.id.isEmpty && !DeskEntry.validID(draft.id) && (draft.id.count >= 9 || focus != .id) {
            return "设备 ID 应为 9 位数字。"
        }
        if !draft.pin.isEmpty && !DeskEntry.validPIN(draft.pin) && (draft.pin.count >= 10 || focus != .pin) {
            return "请检查 10 位验证码。"
        }
        return nil
    }

    private var modeBinding: Binding<Bool> {
        Binding(
            get: { draft.deviceMode },
            set: { device in
                guard device != draft.deviceMode else { return }
                focus = nil
                draft = ConnectionDraft(deviceMode: device)
            }
        )
    }

    private var idBinding: Binding<String> {
        Binding(
            get: { draft.id },
            set: { value in
                if isConnectionPayload(value) {
                    focus = nil
                    draft.paste(value)
                    return
                }
                guard value.utf8.count <= 32 else {
                    draft.id = ""
                    draft.error = "设备 ID 应为 9 位数字。"
                    return
                }
                let adding = value.count > draft.id.count
                draft.id = value
                draft.error = ""
                if value.isEmpty {
                    editingExistingID = false
                } else if !editingExistingID && adding && DeskEntry.validID(value) && draft.pin.isEmpty {
                    focus = .pin
                }
            }
        )
    }

    private var pinBinding: Binding<String> {
        Binding(
            get: { draft.pin },
            set: { value in
                if isConnectionPayload(value) {
                    focus = nil
                    draft.paste(value)
                    return
                }
                draft.pin = value
                draft.error = ""
            }
        )
    }

    private var inviteBinding: Binding<String> {
        Binding(
            get: { draft.invite },
            set: { value in
                if value.localizedCaseInsensitiveContains("IRIS1-") {
                    focus = nil
                    draft.paste(value)
                    return
                }
                draft.invite = value
                draft.error = ""
            }
        )
    }

    private var nameBinding: Binding<String> {
        Binding(
            get: { draft.name },
            set: { value in
                rejectedName = DeskEntry.containsCredential(value)
                guard !rejectedName else { return }
                draft.name = value
                draft.error = ""
            }
        )
    }

    private func isConnectionPayload(_ value: String) -> Bool {
        value.localizedCaseInsensitiveContains("IRIS1")
            || value.localizedCaseInsensitiveContains("iris-lan-v1.")
            || value.localizedCaseInsensitiveContains("WAN1-")
    }
}
