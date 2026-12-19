package app.irisdesk.mobile

import androidx.activity.compose.BackHandler
import androidx.compose.animation.*
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.*
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.*
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.input.*
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private val DarkBg = Color(0xFF141218)
private val DarkChrome = Color(0xE01D1A24)
private val DarkChip = Color(0xFF2B2635)
private val Lavender = Color(0xFFEADDFF)
private val Periwinkle = Color(0xFFE4ECFF)
private val PetalRose = Color(0xFFFFDFEB)
private val IrisPurple = Color(0xFF6750A4)
private val LightInk = Color(0xFFFEF7FF)

private class KeyCmd(val label: String, val hids: IntArray)

private val Shortcuts =
    listOf(
        KeyCmd("Esc", intArrayOf(41)),
        KeyCmd("Tab", intArrayOf(43)),
        KeyCmd("Ctrl+C", intArrayOf(224, 6)),
        KeyCmd("Ctrl+V", intArrayOf(224, 25)),
        KeyCmd("Ctrl+X", intArrayOf(224, 27)),
        KeyCmd("Ctrl+Z", intArrayOf(224, 29)),
        KeyCmd("Ctrl+A", intArrayOf(224, 4)),
        KeyCmd("Alt+Tab", intArrayOf(226, 43)),
        KeyCmd("Win", intArrayOf(227)),
        KeyCmd("退格", intArrayOf(42)),
        KeyCmd("回车", intArrayOf(40)),
    )

private fun sendChord(actions: DeskActions, hids: IntArray) {
    for (hid in hids) actions.key(hid, true)
    for (i in hids.lastIndex downTo 0) actions.key(hids[i], false)
}

@Composable
fun IrisDesk(state: DeskState, actions: DeskActions) {
    var server by rememberSaveable { mutableStateOf("") }
    var hardware by rememberSaveable { mutableStateOf(true) }
    var relay by rememberSaveable { mutableStateOf(false) }
    BackHandler(enabled = state.phase != Phase.IDLE) {
        if (state.phase == Phase.ERROR) actions.dismiss() else actions.disconnect()
    }
    IrisDeskTheme {
        val window = androidx.activity.compose.LocalActivity.current?.window
        val view = androidx.compose.ui.platform.LocalView.current
        val lightBars =
            state.phase != Phase.WAITING &&
                state.phase != Phase.STREAMING &&
                MaterialTheme.colorScheme.background.luminance() > 0.5f
        SideEffect {
            if (window == null || view.isInEditMode) return@SideEffect
            val controller = androidx.core.view.WindowCompat.getInsetsController(window, view)
            controller.isAppearanceLightStatusBars = lightBars
            controller.isAppearanceLightNavigationBars = lightBars
        }
        when (state.phase) {
            Phase.IDLE ->
                ConnectScreen(
                    server,
                    { server = it },
                    hardware,
                    { hardware = it },
                    relay,
                    { relay = it },
                    actions::connect,
                )
            Phase.CONNECTING,
            Phase.APPROVAL -> PendingScreen(state, actions)
            Phase.WAITING,
            Phase.STREAMING -> key(state.session) { SessionScreen(state, actions) }
            Phase.ERROR -> ErrorScreen(state, actions)
        }
    }
}

@Composable
private fun PendingScreen(state: DeskState, actions: DeskActions) {
    val cs = MaterialTheme.colorScheme
    val approval = state.phase == Phase.APPROVAL
    Surface(Modifier.fillMaxSize(), color = cs.background) {
        Box(
            Modifier.fillMaxSize()
                .safeDrawingPadding()
                .verticalScroll(rememberScrollState())
                .padding(24.dp),
            Alignment.Center,
        ) {
            Column(
                Modifier.widthIn(max = 440.dp).fillMaxWidth().animateContentSize(),
                Arrangement.spacedBy(16.dp),
                Alignment.CenterHorizontally,
            ) {
                IrisEmblem(Modifier.size(64.dp), onDark = cs.background.luminance() < 0.5f)
                Text(
                    if (approval) "等待桌面端确认" else "正在建立连接",
                    style = MaterialTheme.typography.headlineSmall,
                    fontWeight = FontWeight.SemiBold,
                    textAlign = TextAlign.Center,
                )
                LinearProgressIndicator(Modifier.width(168.dp).height(4.dp).clip(CircleShape))
                Text(
                    state.message.ifBlank {
                        if (approval) "请核对 6 位校验码并在桌面端同意" else "正在协商加密会话与网络路径"
                    },
                    style = MaterialTheme.typography.bodyMedium,
                    color = cs.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                )
                if (state.check.isNotBlank()) {
                    val code =
                        if (state.check.length == 6)
                            "${state.check.take(3)}  ${state.check.drop(3)}"
                        else state.check
                    Surface(
                        Modifier.fillMaxWidth(),
                        RoundedCornerShape(24.dp),
                        cs.primaryContainer.copy(alpha = 0.55f),
                        border = BorderStroke(1.dp, cs.primary.copy(alpha = 0.24f)),
                    ) {
                        Column(
                            Modifier.padding(24.dp, 20.dp),
                            Arrangement.spacedBy(6.dp),
                            Alignment.CenterHorizontally,
                        ) {
                            Text(
                                "安全校验码",
                                style = MaterialTheme.typography.labelMedium,
                                color = cs.onSurfaceVariant,
                            )
                            Text(
                                code,
                                style =
                                    MaterialTheme.typography.headlineLarge.copy(
                                        fontFamily = FontFamily.Monospace,
                                        fontWeight = FontWeight.Bold,
                                        letterSpacing = 4.sp,
                                    ),
                                color = cs.onPrimaryContainer,
                                maxLines = 1,
                            )
                            Text(
                                "确认两端一致后于桌面端允许连接",
                                style = MaterialTheme.typography.bodySmall,
                                color = cs.onSurfaceVariant,
                                textAlign = TextAlign.Center,
                            )
                        }
                    }
                }
                FilledTonalButton(
                    actions::disconnect,
                    Modifier.padding(top = 4.dp).heightIn(min = 48.dp),
                ) {
                    Icon(Icons.Rounded.Close, null, Modifier.size(18.dp))
                    Spacer(Modifier.width(8.dp))
                    Text("取消连接")
                }
            }
        }
    }
}

@Composable
private fun SessionScreen(state: DeskState, actions: DeskActions) {
    val viewport = remember { DeskViewportState() }
    val canControl = state.phase == Phase.STREAMING && state.control
    val windowFocused = LocalWindowInfo.current.isWindowFocused
    var expanded by remember { mutableStateOf(true) }
    var inputOpen by remember { mutableStateOf(false) }
    var draft by remember { mutableStateOf(TextFieldValue("")) }

    DisposableEffect(Unit) { onDispose { actions.release() } }
    LaunchedEffect(canControl) {
        if (!canControl) {
            inputOpen = false
            draft = TextFieldValue("")
            actions.release()
        }
    }
    LaunchedEffect(windowFocused) {
        if (!windowFocused) {
            draft = TextFieldValue("")
            actions.release()
        }
    }

    Column(Modifier.fillMaxSize().background(DarkBg).imePadding()) {
        Box(Modifier.weight(1f).fillMaxWidth()) {
            DeskSurface(state, actions, viewport, Modifier.fillMaxSize())
            androidx.compose.animation.AnimatedVisibility(
                state.phase == Phase.WAITING,
                Modifier.fillMaxSize(),
                fadeIn(),
                fadeOut(),
            ) {
                WaitingOverlay(state, actions)
            }
            androidx.compose.animation.AnimatedVisibility(
                state.phase == Phase.STREAMING,
                Modifier.align(Alignment.TopCenter)
                    .windowInsetsPadding(
                        WindowInsets.statusBars
                            .union(WindowInsets.displayCutout)
                            .only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal)
                    )
                    .padding(12.dp, 8.dp),
                fadeIn(),
                fadeOut(),
            ) {
                SessionToolbar(
                    state,
                    canControl,
                    expanded,
                    inputOpen,
                    { expanded = !expanded },
                    viewport::reset,
                    {
                        if (inputOpen) {
                            inputOpen = false
                            draft = TextFieldValue("")
                            actions.release()
                        } else if (canControl) inputOpen = true
                    },
                    actions::disconnect,
                )
            }
        }
        AnimatedVisibility(
            canControl && inputOpen,
            enter = fadeIn() + expandVertically(),
            exit = fadeOut() + shrinkVertically(),
        ) {
            RemoteInputBar(
                draft,
                canControl,
                { draft = it },
                onSend = { withEnter ->
                    if (!canControl || draft.composition != null || draft.text.isEmpty())
                        return@RemoteInputBar
                    val payload = draft.text
                    draft = TextFieldValue("")
                    actions.text(if (withEnter) "$payload\n" else payload)
                },
                onKeyChord = { if (canControl) sendChord(actions, it) },
                onFocusLost = {
                    draft = TextFieldValue("")
                    actions.release()
                },
                onClose = {
                    inputOpen = false
                    draft = TextFieldValue("")
                    actions.release()
                },
            )
        }
    }
}

@Composable
private fun WaitingOverlay(state: DeskState, actions: DeskActions) {
    Box(
        Modifier.fillMaxSize()
            .background(DarkBg.copy(alpha = 0.84f))
            .safeDrawingPadding()
            .verticalScroll(rememberScrollState())
            .padding(24.dp),
        Alignment.Center,
    ) {
        Surface(
            Modifier.widthIn(max = 360.dp).fillMaxWidth(),
            RoundedCornerShape(28.dp),
            DarkChrome,
            border = BorderStroke(1.dp, Lavender.copy(alpha = 0.2f)),
        ) {
            Column(
                Modifier.padding(24.dp),
                Arrangement.spacedBy(14.dp),
                Alignment.CenterHorizontally,
            ) {
                IrisEmblem(Modifier.size(52.dp), onDark = true)
                Row(
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    CircularProgressIndicator(
                        Modifier.size(18.dp),
                        color = Lavender,
                        strokeWidth = 2.dp,
                    )
                    Text("等待首帧画面", style = MaterialTheme.typography.titleMedium, color = LightInk)
                }
                val info = buildList {
                    if (state.route.isNotBlank()) add(state.route)
                    if (state.message.isNotBlank()) add(state.message)
                }
                    .joinToString(" · ")
                Text(
                    info,
                    style = MaterialTheme.typography.bodySmall,
                    color = LightInk.copy(alpha = 0.72f),
                    textAlign = TextAlign.Center,
                )
                FilledTonalButton(
                    actions::disconnect,
                    Modifier.heightIn(min = 44.dp),
                    colors = ButtonDefaults.filledTonalButtonColors(DarkChip, PetalRose),
                ) {
                    Icon(Icons.Rounded.PowerSettingsNew, null, Modifier.size(18.dp))
                    Spacer(Modifier.width(6.dp))
                    Text("断开连接")
                }
            }
        }
    }
}

@Composable
private fun SessionToolbar(
    state: DeskState,
    canControl: Boolean,
    expanded: Boolean,
    inputOpen: Boolean,
    onToggleExpand: () -> Unit,
    onResetZoom: () -> Unit,
    onToggleInput: () -> Unit,
    onDisconnect: () -> Unit,
) {
    Surface(
        Modifier.animateContentSize(),
        CircleShape,
        DarkChrome,
        border = BorderStroke(1.dp, Lavender.copy(alpha = 0.22f)),
        shadowElevation = 6.dp,
    ) {
        if (!expanded) {
            Surface(onClick = onToggleExpand, shape = CircleShape, color = Color.Transparent) {
                Row(
                    Modifier.padding(12.dp, 7.dp),
                    Arrangement.spacedBy(6.dp),
                    Alignment.CenterVertically,
                ) {
                    Box(
                        Modifier.size(7.dp)
                            .clip(CircleShape)
                            .background(if (canControl) Lavender else Periwinkle)
                    )
                    Text(
                        if (canControl) "控制" else "仅查看",
                        style = MaterialTheme.typography.labelMedium,
                        color = LightInk,
                    )
                    if (state.rtt >= 0)
                        Text(
                            "${state.rtt}ms",
                            style = MaterialTheme.typography.labelSmall,
                            color = LightInk.copy(alpha = 0.72f),
                        )
                    Icon(
                        Icons.Rounded.ExpandMore,
                        "展开工具栏",
                        Modifier.size(18.dp),
                        LightInk.copy(alpha = 0.85f),
                    )
                }
            }
        } else {
            Row(
                Modifier.horizontalScroll(rememberScrollState()).padding(8.dp, 4.dp),
                Arrangement.spacedBy(2.dp),
                Alignment.CenterVertically,
            ) {
                Surface(
                    shape = CircleShape,
                    color =
                        if (canControl) IrisPurple.copy(alpha = 0.48f)
                        else Periwinkle.copy(alpha = 0.16f),
                ) {
                    Row(
                        Modifier.padding(10.dp, 5.dp),
                        Arrangement.spacedBy(5.dp),
                        Alignment.CenterVertically,
                    ) {
                        Icon(
                            if (canControl) Icons.Rounded.TouchApp else Icons.Rounded.Visibility,
                            null,
                            Modifier.size(15.dp),
                            if (canControl) Lavender else Periwinkle,
                        )
                        Text(
                            if (canControl) "控制" else "仅查看",
                            style = MaterialTheme.typography.labelMedium,
                            color = LightInk,
                        )
                    }
                }
                val meta = buildList {
                    if (state.route.isNotBlank()) add(state.route)
                    if (state.rtt >= 0) add("${state.rtt}ms")
                }
                    .joinToString(" · ")
                if (meta.isNotEmpty())
                    Text(
                        meta,
                        Modifier.padding(horizontal = 6.dp),
                        LightInk.copy(alpha = 0.75f),
                        style = MaterialTheme.typography.labelSmall,
                    )
                IconButton(onResetZoom, Modifier.size(36.dp)) {
                    Icon(Icons.Rounded.CenterFocusStrong, "重置画面", Modifier.size(19.dp), LightInk)
                }
                if (canControl)
                    IconButton(onToggleInput, Modifier.size(36.dp)) {
                        Icon(
                            if (inputOpen) Icons.Rounded.KeyboardHide else Icons.Rounded.Keyboard,
                            if (inputOpen) "收起输入栏" else "键盘与快捷键",
                            Modifier.size(19.dp),
                            if (inputOpen) Lavender else LightInk,
                        )
                    }
                IconButton(onDisconnect, Modifier.size(36.dp)) {
                    Icon(Icons.Rounded.PowerSettingsNew, "断开连接", Modifier.size(19.dp), PetalRose)
                }
                IconButton(onToggleExpand, Modifier.size(36.dp)) {
                    Icon(
                        Icons.Rounded.ExpandLess,
                        "收起工具栏",
                        Modifier.size(19.dp),
                        LightInk.copy(alpha = 0.8f),
                    )
                }
            }
        }
    }
}

@Composable
private fun RemoteInputBar(
    draft: TextFieldValue,
    canControl: Boolean,
    onDraftChange: (TextFieldValue) -> Unit,
    onSend: (Boolean) -> Unit,
    onKeyChord: (IntArray) -> Unit,
    onFocusLost: () -> Unit,
    onClose: () -> Unit,
) {
    val focusRequester = remember { FocusRequester() }
    var hadFocus by remember { mutableStateOf(false) }
    val composing = draft.composition != null
    val canSend = canControl && !composing && draft.text.isNotEmpty()
    LaunchedEffect(Unit) { if (canControl) runCatching { focusRequester.requestFocus() } }

    Surface(
        Modifier.fillMaxWidth(),
        color = DarkChrome,
        border = BorderStroke(1.dp, Lavender.copy(alpha = 0.16f)),
    ) {
        Column(
            Modifier.fillMaxWidth()
                .navigationBarsPadding()
                .windowInsetsPadding(WindowInsets.displayCutout.only(WindowInsetsSides.Horizontal))
                .padding(10.dp, 6.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Column(Modifier.widthIn(max = 760.dp).fillMaxWidth(), Arrangement.spacedBy(6.dp)) {
                Row(
                    Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
                    Arrangement.spacedBy(6.dp),
                ) {
                    Shortcuts.forEach { cmd ->
                        Surface(
                            onClick = { onKeyChord(cmd.hids) },
                            enabled = canControl,
                            shape = RoundedCornerShape(10.dp),
                            color = DarkChip,
                            border = BorderStroke(1.dp, Lavender.copy(alpha = 0.18f)),
                        ) {
                            Text(
                                cmd.label,
                                Modifier.padding(10.dp, 6.dp),
                                LightInk,
                                style = MaterialTheme.typography.labelMedium,
                            )
                        }
                    }
                }
                Row(
                    Modifier.fillMaxWidth(),
                    Arrangement.spacedBy(6.dp),
                    Alignment.CenterVertically,
                ) {
                    Surface(
                        Modifier.weight(1f).heightIn(min = 40.dp),
                        RoundedCornerShape(14.dp),
                        DarkChip,
                        border =
                            BorderStroke(
                                1.dp,
                                if (composing) Lavender else Lavender.copy(alpha = 0.24f),
                            ),
                    ) {
                        Box(Modifier.padding(12.dp, 9.dp), Alignment.CenterStart) {
                            if (draft.text.isEmpty())
                                Text(
                                    "输入文本后发送",
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = LightInk.copy(alpha = 0.45f),
                                )
                            BasicTextField(
                                value = draft,
                                onValueChange = onDraftChange,
                                enabled = canControl,
                                singleLine = true,
                                textStyle =
                                    MaterialTheme.typography.bodyMedium.copy(color = LightInk),
                                cursorBrush = SolidColor(Lavender),
                                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
                                keyboardActions =
                                    KeyboardActions(onSend = { if (canSend) onSend(false) }),
                                modifier =
                                    Modifier.fillMaxWidth()
                                        .focusRequester(focusRequester)
                                        .onFocusChanged {
                                            if (hadFocus && !it.isFocused) onFocusLost()
                                            hadFocus = it.isFocused
                                        },
                            )
                        }
                    }
                    Button(
                        { onSend(false) },
                        Modifier.height(40.dp),
                        canSend,
                        colors =
                            ButtonDefaults.buttonColors(
                                IrisPurple,
                                LightInk,
                                DarkChip,
                                LightInk.copy(alpha = 0.35f),
                            ),
                        contentPadding = PaddingValues(horizontal = 12.dp),
                    ) {
                        Icon(Icons.AutoMirrored.Rounded.Send, null, Modifier.size(16.dp))
                        Spacer(Modifier.width(4.dp))
                        Text("发送", style = MaterialTheme.typography.labelLarge)
                    }
                    Surface(
                        onClick = { onSend(true) },
                        modifier = Modifier.size(40.dp),
                        enabled = canSend,
                        shape = CircleShape,
                        color = if (canSend) Lavender.copy(alpha = 0.22f) else DarkChip,
                    ) {
                        Box(contentAlignment = Alignment.Center) {
                            Icon(
                                Icons.AutoMirrored.Rounded.KeyboardReturn,
                                "发送并回车",
                                Modifier.size(19.dp),
                                if (canSend) Lavender else LightInk.copy(alpha = 0.32f),
                            )
                        }
                    }
                    IconButton(onClose, Modifier.size(36.dp)) {
                        Icon(
                            Icons.Rounded.Close,
                            "关闭输入栏",
                            Modifier.size(18.dp),
                            LightInk.copy(alpha = 0.72f),
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun ErrorScreen(state: DeskState, actions: DeskActions) {
    val cs = MaterialTheme.colorScheme
    Surface(Modifier.fillMaxSize(), color = cs.background) {
        Box(
            Modifier.fillMaxSize()
                .safeDrawingPadding()
                .verticalScroll(rememberScrollState())
                .padding(24.dp),
            Alignment.Center,
        ) {
            ElevatedCard(Modifier.widthIn(max = 440.dp).fillMaxWidth(), RoundedCornerShape(28.dp)) {
                Column(
                    Modifier.padding(24.dp),
                    Arrangement.spacedBy(14.dp),
                    Alignment.CenterHorizontally,
                ) {
                    Surface(shape = CircleShape, color = cs.errorContainer) {
                        Icon(
                            Icons.Rounded.ErrorOutline,
                            null,
                            Modifier.padding(14.dp).size(28.dp),
                            cs.onErrorContainer,
                        )
                    }
                    Text(
                        "连接中断",
                        style = MaterialTheme.typography.headlineSmall,
                        fontWeight = FontWeight.SemiBold,
                    )
                    Text(
                        state.message.ifBlank { "会话已结束或无法建立连接，请检查网络与邀请码后重试。" },
                        style = MaterialTheme.typography.bodyMedium,
                        color = cs.onSurfaceVariant,
                        textAlign = TextAlign.Center,
                    )
                    Button(
                        actions::dismiss,
                        Modifier.fillMaxWidth().padding(top = 4.dp).heightIn(min = 48.dp),
                    ) {
                        Text("返回首页")
                    }
                }
            }
        }
    }
}
