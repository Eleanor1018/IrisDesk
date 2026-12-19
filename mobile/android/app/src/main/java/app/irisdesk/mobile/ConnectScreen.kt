package app.irisdesk.mobile

import android.content.ClipboardManager
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ContentPaste
import androidx.compose.material.icons.rounded.Public
import androidx.compose.material.icons.rounded.Visibility
import androidx.compose.material.icons.rounded.VisibilityOff
import androidx.compose.material.icons.rounded.Wifi
import androidx.compose.material3.Button
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp

internal enum class InviteMode {
    UNKNOWN,
    LAN,
    WAN,
}

internal fun inferInviteMode(raw: String): InviteMode {
    val trimmed = raw.trim()
    return when {
        trimmed.startsWith("iris-lan-v1.") -> InviteMode.LAN
        trimmed.startsWith("WAN1-") -> InviteMode.WAN
        else -> InviteMode.UNKNOWN
    }
}

@Composable
internal fun ConnectScreen(
    server: String,
    onServerChange: (String) -> Unit,
    hardware: Boolean,
    onHardwareChange: (Boolean) -> Unit,
    relay: Boolean,
    onRelayChange: (Boolean) -> Unit,
    onConnect: (invite: String, server: String, hardware: Boolean, relay: Boolean) -> Unit,
) {
    // Invite is kept strictly in volatile memory and never persisted via rememberSaveable.
    var invite by remember { mutableStateOf("") }
    var revealInvite by remember { mutableStateOf(false) }

    val trimmedInvite = invite.trim()
    val mode = inferInviteMode(trimmedInvite)
    val trimmedServer = server.trim()
    val serverValid =
        mode != InviteMode.WAN || trimmedServer.isBlank() || Connection.validServer(trimmedServer)
    val canSubmit =
        Connection.inviteError(trimmedInvite) == null &&
            (mode == InviteMode.LAN ||
                (trimmedServer.isNotBlank() && Connection.validServer(trimmedServer)))
    val focusManager = LocalFocusManager.current
    val context = LocalContext.current

    fun submit() {
        if (!canSubmit) return
        focusManager.clearFocus()
        val targetServer = if (mode == InviteMode.WAN) trimmedServer else ""
        val forceRelay = mode == InviteMode.WAN && relay
        onConnect(trimmedInvite, targetServer, hardware, forceRelay)
    }

    val colors = MaterialTheme.colorScheme
    val backdrop =
        Brush.verticalGradient(
            listOf(
                colors.primaryContainer.copy(alpha = 0.28f),
                colors.background,
                colors.secondaryContainer.copy(alpha = 0.22f),
            )
        )

    BoxWithConstraints(
        modifier = Modifier.fillMaxSize().background(backdrop).safeDrawingPadding()
    ) {
        val wide = maxWidth >= 680.dp || (maxWidth > maxHeight && maxWidth >= 560.dp)
        val scroll = rememberScrollState()
        if (wide) {
            Row(
                modifier =
                    Modifier.fillMaxSize()
                        .verticalScroll(scroll)
                        .padding(horizontal = 32.dp, vertical = 24.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(32.dp, Alignment.CenterHorizontally),
            ) {
                BrandBlock(mode = mode, modifier = Modifier.widthIn(max = 260.dp))
                ConnectCard(
                    invite = invite,
                    onInviteChange = { invite = it },
                    revealInvite = revealInvite,
                    onToggleReveal = { revealInvite = !revealInvite },
                    onPasteInvite = {
                        val cm = context.getSystemService(ClipboardManager::class.java)
                        val clip = cm?.primaryClip
                        if (clip != null && clip.itemCount > 0) {
                            val pasted =
                                clip.getItemAt(0).text?.take(257)?.toString()?.trim().orEmpty()
                            if (pasted.isNotEmpty()) invite = pasted
                        }
                    },
                    mode = mode,
                    server = server,
                    onServerChange = onServerChange,
                    serverValid = serverValid,
                    hardware = hardware,
                    onHardwareChange = onHardwareChange,
                    relay = relay,
                    onRelayChange = onRelayChange,
                    canSubmit = canSubmit,
                    onSubmit = ::submit,
                    modifier = Modifier.widthIn(max = 460.dp).fillMaxWidth(),
                )
            }
        } else {
            Column(
                modifier =
                    Modifier.fillMaxSize()
                        .verticalScroll(scroll)
                        .padding(horizontal = 20.dp, vertical = 24.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.Center,
            ) {
                BrandBlock(mode = mode)
                Spacer(Modifier.height(24.dp))
                ConnectCard(
                    invite = invite,
                    onInviteChange = { invite = it },
                    revealInvite = revealInvite,
                    onToggleReveal = { revealInvite = !revealInvite },
                    onPasteInvite = {
                        val cm = context.getSystemService(ClipboardManager::class.java)
                        val clip = cm?.primaryClip
                        if (clip != null && clip.itemCount > 0) {
                            val pasted =
                                clip.getItemAt(0).text?.take(257)?.toString()?.trim().orEmpty()
                            if (pasted.isNotEmpty()) invite = pasted
                        }
                    },
                    mode = mode,
                    server = server,
                    onServerChange = onServerChange,
                    serverValid = serverValid,
                    hardware = hardware,
                    onHardwareChange = onHardwareChange,
                    relay = relay,
                    onRelayChange = onRelayChange,
                    canSubmit = canSubmit,
                    onSubmit = ::submit,
                    modifier = Modifier.widthIn(max = 460.dp).fillMaxWidth(),
                )
            }
        }
    }
}

@Composable
private fun BrandBlock(mode: InviteMode, modifier: Modifier = Modifier) {
    Column(
        modifier = modifier,
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Surface(
            shape = RoundedCornerShape(24.dp),
            color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.72f),
            border =
                BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f)),
        ) {
            IrisEmblem(modifier = Modifier.padding(14.dp).size(48.dp))
        }
        Text(
            text = "IrisDesk",
            style = MaterialTheme.typography.headlineMedium,
            color = MaterialTheme.colorScheme.onBackground,
        )
        AnimatedVisibility(
            visible = mode != InviteMode.UNKNOWN,
            enter = fadeIn() + expandVertically(),
            exit = fadeOut() + shrinkVertically(),
        ) {
            val isLan = mode == InviteMode.LAN
            Surface(
                shape = RoundedCornerShape(999.dp),
                color =
                    if (isLan) MaterialTheme.colorScheme.secondaryContainer
                    else MaterialTheme.colorScheme.tertiaryContainer,
            ) {
                Row(
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Icon(
                        imageVector = if (isLan) Icons.Rounded.Wifi else Icons.Rounded.Public,
                        contentDescription = null,
                        modifier = Modifier.size(16.dp),
                        tint =
                            if (isLan) MaterialTheme.colorScheme.onSecondaryContainer
                            else MaterialTheme.colorScheme.onTertiaryContainer,
                    )
                    Text(
                        text = if (isLan) "局域网直连" else "公网连接",
                        style = MaterialTheme.typography.labelMedium,
                        color =
                            if (isLan) MaterialTheme.colorScheme.onSecondaryContainer
                            else MaterialTheme.colorScheme.onTertiaryContainer,
                    )
                }
            }
        }
    }
}

@Composable
private fun ConnectCard(
    invite: String,
    onInviteChange: (String) -> Unit,
    revealInvite: Boolean,
    onToggleReveal: () -> Unit,
    onPasteInvite: () -> Unit,
    mode: InviteMode,
    server: String,
    onServerChange: (String) -> Unit,
    serverValid: Boolean,
    hardware: Boolean,
    onHardwareChange: (Boolean) -> Unit,
    relay: Boolean,
    onRelayChange: (Boolean) -> Unit,
    canSubmit: Boolean,
    onSubmit: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val showInviteHint = invite.isNotBlank() && Connection.inviteError(invite.trim()) != null
    Surface(
        modifier = modifier,
        shape = RoundedCornerShape(28.dp),
        color = MaterialTheme.colorScheme.surfaceContainerLowest,
        tonalElevation = 2.dp,
        shadowElevation = 2.dp,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.55f)),
    ) {
        Column(
            modifier = Modifier.padding(22.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            OutlinedTextField(
                value = invite,
                onValueChange = { onInviteChange(it.take(257)) },
                modifier = Modifier.fillMaxWidth(),
                label = { Text("邀请码") },
                singleLine = true,
                isError = showInviteHint,
                supportingText =
                    if (showInviteHint) {
                        { Text(Connection.inviteError(invite.trim()) ?: "请粘贴完整邀请") }
                    } else null,
                visualTransformation =
                    if (revealInvite) VisualTransformation.None else PasswordVisualTransformation(),
                keyboardOptions =
                    KeyboardOptions(
                        autoCorrectEnabled = false,
                        keyboardType = KeyboardType.Password,
                        imeAction = if (mode == InviteMode.WAN) ImeAction.Next else ImeAction.Done,
                    ),
                keyboardActions = KeyboardActions(onDone = { onSubmit() }),
                trailingIcon = {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        IconButton(onClick = onPasteInvite) {
                            Icon(Icons.Rounded.ContentPaste, contentDescription = "粘贴邀请码")
                        }
                        IconButton(onClick = onToggleReveal) {
                            Icon(
                                imageVector =
                                    if (revealInvite) Icons.Rounded.VisibilityOff
                                    else Icons.Rounded.Visibility,
                                contentDescription = if (revealInvite) "隐藏邀请码" else "显示邀请码",
                            )
                        }
                    }
                },
                shape = RoundedCornerShape(16.dp),
            )

            AnimatedVisibility(
                visible = mode == InviteMode.WAN,
                enter = fadeIn() + expandVertically(),
                exit = fadeOut() + shrinkVertically(),
            ) {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    OutlinedTextField(
                        value = server,
                        onValueChange = onServerChange,
                        modifier = Modifier.fillMaxWidth(),
                        label = { Text("信令服务器地址") },
                        placeholder = { Text("wss://") },
                        singleLine = true,
                        isError = !serverValid,
                        supportingText =
                            if (!serverValid) {
                                { Text("地址需以 wss:// 开头") }
                            } else null,
                        keyboardOptions =
                            KeyboardOptions(
                                autoCorrectEnabled = false,
                                keyboardType = KeyboardType.Uri,
                                imeAction = ImeAction.Done,
                            ),
                        keyboardActions = KeyboardActions(onDone = { onSubmit() }),
                        shape = RoundedCornerShape(16.dp),
                    )
                    OptionSwitchRow(
                        title = "强制 TURN 中继",
                        subtitle = if (relay) "仅使用中继通道" else "自动选择最佳路径",
                        checked = relay,
                        onCheckedChange = onRelayChange,
                    )
                }
            }

            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))

            OptionSwitchRow(
                title = "硬件解码",
                subtitle = if (hardware) "优先使用设备硬解" else "使用软件解码",
                checked = hardware,
                onCheckedChange = onHardwareChange,
            )

            Button(
                onClick = onSubmit,
                enabled = canSubmit,
                modifier = Modifier.fillMaxWidth().height(50.dp),
                shape = RoundedCornerShape(16.dp),
            ) {
                Text("连接", style = MaterialTheme.typography.titleMedium)
            }
        }
    }
}

@Composable
private fun OptionSwitchRow(
    title: String,
    subtitle: String,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Column(modifier = Modifier.weight(1f).padding(end = 12.dp)) {
            Text(
                title,
                style = MaterialTheme.typography.bodyLarge,
                color = MaterialTheme.colorScheme.onSurface,
            )
            Text(
                subtitle,
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Switch(checked = checked, onCheckedChange = onCheckedChange)
    }
}
