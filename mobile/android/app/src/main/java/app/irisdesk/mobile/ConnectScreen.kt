package app.irisdesk.mobile

import android.content.ClipboardManager
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ConnectScreen(state: DeskState, actions: DeskActions) {
    val dark = MaterialTheme.colorScheme.surface.luminance() < 0.5f
    val accent = if (dark) Color(0xFFC9BFEF) else Color(0xFF675896)
    val onAccent = if (dark) Color(0xFF211834) else Color.White
    val accentSoft = if (dark) Color(0xFF2B253A) else Color(0xFFF1ECF9)
    val onlineColor = if (dark) Color(0xFF6DD58C) else Color(0xFF2E8B57)

    var hardware by rememberSaveable { mutableStateOf(true) }
    var relay by rememberSaveable { mutableStateOf(false) }
    var sessionServer by remember { mutableStateOf("") }
    var invite by remember { mutableStateOf("") }
    var pairName by remember { mutableStateOf("") }
    var showConnect by remember { mutableStateOf(false) }
    var showSettings by remember { mutableStateOf(false) }
    var returnToConnect by remember { mutableStateOf(false) }
    var pendingForget by remember { mutableStateOf<SavedComputer?>(null) }

    Scaffold(
        containerColor = MaterialTheme.colorScheme.background,
        contentWindowInsets = WindowInsets.safeDrawing,
    ) { innerPadding ->
        Box(
            modifier = Modifier.fillMaxSize().padding(innerPadding),
            contentAlignment = Alignment.TopCenter,
        ) {
            LazyColumn(
                modifier = Modifier.fillMaxSize().widthIn(max = 600.dp),
                contentPadding = PaddingValues(horizontal = 20.dp, vertical = 16.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                item(key = "header") {
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(bottom = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            Box(
                                modifier = Modifier.size(34.dp).clip(RoundedCornerShape(10.dp)).background(accentSoft),
                                contentAlignment = Alignment.Center,
                            ) {
                                Icon(Icons.Rounded.Computer, contentDescription = null, tint = accent, modifier = Modifier.size(19.dp))
                            }
                            Text(
                                text = "IrisDesk",
                                style = MaterialTheme.typography.headlineSmall,
                                fontWeight = FontWeight.SemiBold,
                                letterSpacing = (-0.3).sp,
                                color = MaterialTheme.colorScheme.onBackground,
                            )
                        }
                        IconButton(onClick = { returnToConnect = false; showSettings = true }) {
                            Icon(Icons.Rounded.Settings, contentDescription = "设置", tint = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                }
                if (state.directoryMessage.isNotBlank()) {
                    item(key = "directory_message") {
                        Surface(
                            shape = RoundedCornerShape(14.dp),
                            color = MaterialTheme.colorScheme.surfaceContainerLow,
                            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.55f)),
                        ) {
                            Row(
                                modifier = Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(10.dp),
                            ) {
                                Icon(Icons.Rounded.Info, contentDescription = null, tint = accent, modifier = Modifier.size(18.dp))
                                Text(
                                    text = state.directoryMessage,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                        }
                    }
                }
                item(key = "connect_action") {
                    Button(
                        onClick = { showConnect = true },
                        modifier = Modifier.fillMaxWidth().height(54.dp),
                        shape = RoundedCornerShape(16.dp),
                        colors = ButtonDefaults.buttonColors(containerColor = accent, contentColor = onAccent),
                    ) {
                        Icon(Icons.Rounded.Link, contentDescription = null, modifier = Modifier.size(20.dp))
                        Spacer(Modifier.width(8.dp))
                        Text("共享码连接", style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.Medium)
                    }
                }
                if (state.computers.isEmpty()) {
                    item(key = "empty") {
                        Column(
                            modifier = Modifier.fillMaxWidth().padding(vertical = 56.dp),
                            horizontalAlignment = Alignment.CenterHorizontally,
                            verticalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Icon(
                                Icons.Rounded.Computer,
                                contentDescription = null,
                                tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.35f),
                                modifier = Modifier.size(34.dp),
                            )
                            Text("暂无已保存电脑", style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                } else {
                    item(key = "computers_label") {
                        Text(
                            text = "已保存电脑",
                            style = MaterialTheme.typography.labelLarge,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.padding(top = 8.dp, start = 4.dp),
                        )
                    }
                    items(state.computers, key = { it.id }) { computer ->
                        ComputerRow(
                            computer = computer,
                            accent = accent,
                            accentSoft = accentSoft,
                            onlineColor = onlineColor,
                            onDial = { actions.dial(computer.id, hardware, relay) },
                            onRequestForget = { pendingForget = computer },
                        )
                    }
                }
            }
        }
    }

    pendingForget?.let { target ->
        AlertDialog(
            onDismissRequest = { pendingForget = null },
            containerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
            title = { Text("忘记电脑") },
            text = { Text("确认移除「${target.name}」？") },
            confirmButton = {
                TextButton(onClick = { actions.forget(target.id); pendingForget = null }) {
                    Text("忘记", color = MaterialTheme.colorScheme.error)
                }
            },
            dismissButton = { TextButton(onClick = { pendingForget = null }) { Text("取消") } },
        )
    }

    if (showConnect) {
        ConnectSheet(
            invite = invite,
            onInviteChange = { invite = it },
            pairName = pairName,
            onPairNameChange = { pairName = it },
            sessionServer = sessionServer,
            hasSavedServer = state.hasServer,
            accent = accent,
            onAccent = onAccent,
            accentSoft = accentSoft,
            onDismiss = {
                invite = ""
                pairName = ""
                showConnect = false
            },
            onOpenSettings = {
                returnToConnect = true
                showConnect = false
                showSettings = true
            },
            onSubmit = { cleanInvite, cleanServer, cleanName ->
                actions.connect(cleanInvite, cleanServer, hardware, relay, cleanName)
                invite = ""
                pairName = ""
                showConnect = false
            },
        )
    }

    if (showSettings) {
        SettingsSheet(
            sessionServer = sessionServer,
            onSessionServerChange = { sessionServer = it },
            hasSavedServer = state.hasServer,
            canResetPairing = state.canResetPairing,
            onResetPairing = { actions.resetPairing() },
            hardware = hardware,
            onHardwareChange = { hardware = it },
            relay = relay,
            onRelayChange = { relay = it },
            accent = accent,
            onAccent = onAccent,
            onDismiss = {
                showSettings = false
                if (returnToConnect) {
                    returnToConnect = false
                    showConnect = true
                }
            },
        )
    }
}

@Composable
private fun ComputerRow(
    computer: SavedComputer,
    accent: Color,
    accentSoft: Color,
    onlineColor: Color,
    onDial: () -> Unit,
    onRequestForget: () -> Unit,
) {
    var menuExpanded by remember { mutableStateOf(false) }
    val statusText = if (computer.online) "在线" else "离线"
    val dotColor = if (computer.online) onlineColor else MaterialTheme.colorScheme.outline.copy(alpha = 0.5f)

    Surface(
        shape = RoundedCornerShape(16.dp),
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = if (computer.online) 0.55f else 0.35f)),
    ) {
        Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Row(
                modifier = Modifier
                    .weight(1f)
                    .clickable(enabled = computer.online, onClickLabel = "连接", onClick = onDial)
                    .semantics(mergeDescendants = true) { stateDescription = statusText }
                    .padding(start = 16.dp, top = 14.dp, bottom = 14.dp, end = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                Box(
                    modifier = Modifier
                        .size(40.dp)
                        .clip(RoundedCornerShape(12.dp))
                        .background(if (computer.online) accentSoft else MaterialTheme.colorScheme.surfaceContainerHigh),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        Icons.Rounded.Computer,
                        contentDescription = null,
                        tint = if (computer.online) accent else MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.6f),
                        modifier = Modifier.size(20.dp),
                    )
                }
                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                    Text(
                        text = computer.name,
                        style = MaterialTheme.typography.titleMedium,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        color = if (computer.online) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        Box(modifier = Modifier.size(8.dp).clip(CircleShape).background(dotColor))
                        Text(
                            text = statusText,
                            style = MaterialTheme.typography.bodySmall,
                            color = if (computer.online) onlineColor else MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
            }
            Box(modifier = Modifier.padding(end = 4.dp)) {
                IconButton(onClick = { menuExpanded = true }) {
                    Icon(Icons.Rounded.MoreVert, contentDescription = "更多选项", tint = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                DropdownMenu(
                    expanded = menuExpanded,
                    onDismissRequest = { menuExpanded = false },
                    containerColor = MaterialTheme.colorScheme.surfaceContainer,
                ) {
                    DropdownMenuItem(
                        text = { Text("忘记") },
                        leadingIcon = { Icon(Icons.Rounded.DeleteOutline, contentDescription = null) },
                        onClick = { menuExpanded = false; onRequestForget() },
                    )
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ConnectSheet(
    invite: String,
    onInviteChange: (String) -> Unit,
    pairName: String,
    onPairNameChange: (String) -> Unit,
    sessionServer: String,
    hasSavedServer: Boolean,
    accent: Color,
    onAccent: Color,
    accentSoft: Color,
    onDismiss: () -> Unit,
    onOpenSettings: () -> Unit,
    onSubmit: (invite: String, server: String, name: String) -> Unit,
) {
    val context = LocalContext.current
    var revealInvite by remember { mutableStateOf(false) }
    val trimmedInvite = invite.trim()
    val isWan = trimmedInvite.startsWith("WAN1-")
    val inviteError = if (trimmedInvite.isEmpty()) null else Connection.inviteError(trimmedInvite)
    val trimmedServer = sessionServer.trim()
    val serverInvalid = trimmedServer.isNotEmpty() && !Connection.validServer(trimmedServer)
    val wanServerReady = (trimmedServer.isNotEmpty() && !serverInvalid) || (trimmedServer.isEmpty() && hasSavedServer)
    val canConnect = trimmedInvite.isNotEmpty() && inviteError == null && (!isWan || wanServerReady)
    val fieldColors = OutlinedTextFieldDefaults.colors(focusedBorderColor = accent, focusedLabelColor = accent, cursorColor = accent)

    fun submit() {
        if (canConnect) onSubmit(trimmedInvite, if (isWan) trimmedServer else "", if (isWan) pairName.trim() else "")
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = MaterialTheme.colorScheme.surfaceContainerLow,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .navigationBarsPadding()
                .imePadding()
                .padding(horizontal = 24.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Text("共享码连接", style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.SemiBold)
            OutlinedTextField(
                value = invite,
                onValueChange = onInviteChange,
                modifier = Modifier.fillMaxWidth(),
                label = { Text("共享码") },
                singleLine = true,
                isError = inviteError != null,
                supportingText = inviteError?.let { err -> { Text(err) } },
                visualTransformation = if (revealInvite) VisualTransformation.None else PasswordVisualTransformation(),
                keyboardOptions = KeyboardOptions(
                    autoCorrectEnabled = false,
                    keyboardType = KeyboardType.Password,
                    imeAction = if (isWan) ImeAction.Next else ImeAction.Done,
                ),
                keyboardActions = KeyboardActions(onDone = { submit() }),
                colors = fieldColors,
                shape = RoundedCornerShape(14.dp),
                trailingIcon = {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        IconButton(
                            onClick = {
                                val cm = context.getSystemService(ClipboardManager::class.java)
                                val clip = cm?.primaryClip?.takeIf { it.itemCount > 0 }
                                    ?.getItemAt(0)?.coerceToText(context)?.toString()?.trim()
                                if (!clip.isNullOrEmpty()) onInviteChange(clip)
                            },
                        ) {
                            Icon(Icons.Rounded.ContentPaste, contentDescription = "粘贴")
                        }
                        IconButton(onClick = { revealInvite = !revealInvite }) {
                            Icon(
                                if (revealInvite) Icons.Rounded.VisibilityOff else Icons.Rounded.Visibility,
                                contentDescription = if (revealInvite) "隐藏" else "显示",
                            )
                        }
                    }
                },
            )
            if (isWan) {
                OutlinedTextField(
                    value = pairName,
                    onValueChange = onPairNameChange,
                    modifier = Modifier.fillMaxWidth(),
                    label = { Text("记住为（选填）") },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                    keyboardActions = KeyboardActions(onDone = { submit() }),
                    colors = fieldColors,
                    shape = RoundedCornerShape(14.dp),
                )
                if (!wanServerReady) {
                    Surface(shape = RoundedCornerShape(12.dp), color = accentSoft) {
                        Row(
                            modifier = Modifier.fillMaxWidth().padding(start = 14.dp, end = 6.dp, top = 6.dp, bottom = 6.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Text(
                                text = if (trimmedServer.isEmpty()) "未配置 WSS 服务器" else "WSS 服务器地址无效",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.weight(1f),
                            )
                            TextButton(onClick = onOpenSettings) { Text("设置", color = accent) }
                        }
                    }
                }
            }
            Button(
                onClick = { submit() },
                enabled = canConnect,
                modifier = Modifier.fillMaxWidth().height(50.dp),
                shape = RoundedCornerShape(14.dp),
                colors = ButtonDefaults.buttonColors(containerColor = accent, contentColor = onAccent),
            ) {
                Text("连接", style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.Medium)
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SettingsSheet(
    sessionServer: String,
    onSessionServerChange: (String) -> Unit,
    hasSavedServer: Boolean,
    canResetPairing: Boolean,
    onResetPairing: () -> Unit,
    hardware: Boolean,
    onHardwareChange: (Boolean) -> Unit,
    relay: Boolean,
    onRelayChange: (Boolean) -> Unit,
    accent: Color,
    onAccent: Color,
    onDismiss: () -> Unit,
) {
    var revealServer by remember { mutableStateOf(false) }
    var confirmReset by remember { mutableStateOf(false) }
    val trimmedServer = sessionServer.trim()
    val serverInvalid = trimmedServer.isNotEmpty() && !Connection.validServer(trimmedServer)
    val switchColors = SwitchDefaults.colors(checkedThumbColor = onAccent, checkedTrackColor = accent)

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = MaterialTheme.colorScheme.surfaceContainerLow,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .navigationBarsPadding()
                .imePadding()
                .padding(horizontal = 24.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text("设置", style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.SemiBold)
                TextButton(onClick = onDismiss) { Text("完成", color = accent) }
            }
            OutlinedTextField(
                value = sessionServer,
                onValueChange = onSessionServerChange,
                modifier = Modifier.fillMaxWidth(),
                label = { Text("WSS 服务器") },
                placeholder = { Text(if (hasSavedServer) "已保存（留空使用）" else "wss://") },
                singleLine = true,
                isError = serverInvalid,
                supportingText = if (serverInvalid) ({ Text("无效的 WSS 地址") }) else null,
                visualTransformation = if (revealServer) VisualTransformation.None else PasswordVisualTransformation(),
                keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Password, imeAction = ImeAction.Done),
                colors = OutlinedTextFieldDefaults.colors(focusedBorderColor = accent, focusedLabelColor = accent, cursorColor = accent),
                shape = RoundedCornerShape(14.dp),
                trailingIcon = {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        if (sessionServer.isNotEmpty()) {
                            IconButton(onClick = { onSessionServerChange("") }) {
                                Icon(Icons.Rounded.Clear, contentDescription = "清除")
                            }
                        }
                        IconButton(onClick = { revealServer = !revealServer }) {
                            Icon(
                                if (revealServer) Icons.Rounded.VisibilityOff else Icons.Rounded.Visibility,
                                contentDescription = if (revealServer) "隐藏" else "显示",
                            )
                        }
                    }
                },
            )
            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(12.dp))
                    .toggleable(value = hardware, role = Role.Switch, onValueChange = onHardwareChange)
                    .padding(horizontal = 4.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text("硬件解码", style = MaterialTheme.typography.bodyLarge)
                Switch(checked = hardware, onCheckedChange = null, colors = switchColors)
            }
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(12.dp))
                    .toggleable(value = relay, role = Role.Switch, onValueChange = onRelayChange)
                    .padding(horizontal = 4.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text("中继模式", style = MaterialTheme.typography.bodyLarge)
                Switch(checked = relay, onCheckedChange = null, colors = switchColors)
            }
            if (canResetPairing) {
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))
                TextButton(
                    onClick = { confirmReset = true },
                    colors = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.error),
                    contentPadding = PaddingValues(horizontal = 4.dp, vertical = 10.dp),
                ) {
                    Text("重置配对", style = MaterialTheme.typography.bodyMedium)
                }
            }
        }
    }
    if (confirmReset && canResetPairing) {
        AlertDialog(
            onDismissRequest = { confirmReset = false },
            containerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
            title = { Text("重置配对") },
            text = { Text("清除本机保存的所有配对？") },
            dismissButton = { TextButton(onClick = { confirmReset = false }) { Text("取消") } },
            confirmButton = {
                TextButton(onClick = { confirmReset = false; onResetPairing() }) {
                    Text("重置配对", color = MaterialTheme.colorScheme.error)
                }
            },
        )
    }
}
