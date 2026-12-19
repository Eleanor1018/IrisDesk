package app.irisdesk.mobile

import android.graphics.SurfaceTexture
import android.view.Surface
import android.view.TextureView
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.systemBars
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.PointerId
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import kotlin.math.abs
import kotlin.math.roundToInt

@Stable
internal class DeskViewportState {
    var zoom by mutableFloatStateOf(1f)
        private set

    var panX by mutableFloatStateOf(0f)
        private set

    var panY by mutableFloatStateOf(0f)
        private set

    fun applyTransform(
        zoomFactor: Float,
        panDelta: Offset,
        centroid: Offset,
        viewW: Float,
        viewH: Float,
        baseW: Float,
        baseH: Float,
    ) {
        val oldZoom = zoom
        val newZoom = (oldZoom * zoomFactor).coerceIn(1f, 5f)
        val applied = newZoom / oldZoom
        val dx = centroid.x - viewW / 2f
        val dy = centroid.y - viewH / 2f
        val nextX = panX * applied + dx * (1f - applied) + panDelta.x
        val nextY = panY * applied + dy * (1f - applied) + panDelta.y
        zoom = newZoom
        clampTo(nextX, nextY, viewW, viewH, baseW, baseH)
    }

    fun clamp(viewW: Float, viewH: Float, baseW: Float, baseH: Float) {
        clampTo(panX, panY, viewW, viewH, baseW, baseH)
    }

    fun reset() {
        zoom = 1f
        panX = 0f
        panY = 0f
    }

    private fun clampTo(
        x: Float,
        y: Float,
        viewW: Float,
        viewH: Float,
        baseW: Float,
        baseH: Float,
    ) {
        val maxX = ((baseW * zoom - viewW) / 2f).coerceAtLeast(0f)
        val maxY = ((baseH * zoom - viewH) / 2f).coerceAtLeast(0f)
        panX = x.coerceIn(-maxX, maxX)
        panY = y.coerceIn(-maxY, maxY)
    }
}

private data class VideoGeometry(
    val viewW: Float,
    val viewH: Float,
    val baseW: Float,
    val baseH: Float,
) {
    fun toRemote(pos: Offset, viewport: DeskViewportState, clamp: Boolean): Pair<Int, Int>? {
        val scaledW = baseW * viewport.zoom
        val scaledH = baseH * viewport.zoom
        if (scaledW <= 0f || scaledH <= 0f) return null
        val left = viewW / 2f + viewport.panX - scaledW / 2f
        val top = viewH / 2f + viewport.panY - scaledH / 2f
        val u = (pos.x - left) / scaledW
        val v = (pos.y - top) / scaledH
        if (!clamp && (u !in 0f..1f || v !in 0f..1f)) return null
        val nx = (u.coerceIn(0f, 1f) * 65535f).roundToInt().coerceIn(0, 65535)
        val ny = (v.coerceIn(0f, 1f) * 65535f).roundToInt().coerceIn(0, 65535)
        return nx to ny
    }
}

private class SurfaceBridge(
    private val session: Long,
    private val getActions: () -> DeskActions,
) : TextureView.SurfaceTextureListener {
    private var ownedSurface: Surface? = null

    override fun onSurfaceTextureAvailable(texture: SurfaceTexture, width: Int, height: Int) {
        detach()
        val surface = Surface(texture)
        ownedSurface = surface
        getActions().attach(session, surface)
    }

    override fun onSurfaceTextureSizeChanged(texture: SurfaceTexture, width: Int, height: Int) =
        Unit

    override fun onSurfaceTextureDestroyed(texture: SurfaceTexture): Boolean {
        detach()
        return true
    }

    override fun onSurfaceTextureUpdated(texture: SurfaceTexture) {
        getActions().presented(session)
    }

    fun detach() {
        val surface = ownedSurface ?: return
        ownedSurface = null
        getActions().attach(session, null)
        surface.release()
    }
}

private enum class GestureMode {
    SINGLE_PENDING,
    SINGLE_DRAG,
    LOCAL_PAN,
    TWO_FINGER,
    SINGLE_DONE,
}

private enum class TwoFingerMode {
    UNDECIDED,
    PINCH_PAN,
    REMOTE_WHEEL,
}

@Composable
internal fun DeskSurface(
    state: DeskState,
    actions: DeskActions,
    viewport: DeskViewportState,
    modifier: Modifier = Modifier,
) {
    val canControl = state.phase == Phase.STREAMING && state.control
    val latestActions by rememberUpdatedState(actions)
    val latestCanControl by rememberUpdatedState(canControl)
    val haptic = LocalHapticFeedback.current
    val scrollStepPx = with(LocalDensity.current) { 24.dp.toPx() }
    val bridge = remember(state.session) { SurfaceBridge(state.session) { latestActions } }

    val windowFocused = LocalWindowInfo.current.isWindowFocused
    LaunchedEffect(windowFocused) { if (!windowFocused) latestActions.release() }
    LaunchedEffect(canControl) { if (!canControl) latestActions.release() }
    LifecycleEventEffect(Lifecycle.Event.ON_PAUSE) { latestActions.release() }
    DisposableEffect(state.session) {
        onDispose {
            latestActions.release()
            bridge.detach()
        }
    }

    Box(modifier = modifier.fillMaxSize().background(IrisColors.DarkSurface)) {
        BoxWithConstraints(
            modifier =
                Modifier.fillMaxSize()
                    .windowInsetsPadding(WindowInsets.systemBars.union(WindowInsets.displayCutout))
                    .clipToBounds()
        ) {
            val viewW = constraints.maxWidth.toFloat().coerceAtLeast(1f)
            val viewH = constraints.maxHeight.toFloat().coerceAtLeast(1f)
            val aspect =
                if (state.width > 0 && state.height > 0) {
                    state.width.toFloat() / state.height.toFloat()
                } else {
                    16f / 9f
                }
            val viewAspect = viewW / viewH
            val baseW = if (aspect > viewAspect) viewW else (viewH * aspect).coerceAtLeast(1f)
            val baseH = if (aspect > viewAspect) (viewW / aspect).coerceAtLeast(1f) else viewH
            val geometry = VideoGeometry(viewW, viewH, baseW, baseH)
            val latestGeo by rememberUpdatedState(geometry)

            var initializedOrientation by remember { mutableStateOf(false) }
            val landscape = viewW > viewH
            LaunchedEffect(landscape) {
                if (initializedOrientation) latestActions.release()
                else initializedOrientation = true
            }
            LaunchedEffect(viewW, viewH, baseW, baseH) {
                viewport.clamp(viewW, viewH, baseW, baseH)
            }

            val targetW = baseW.roundToInt().coerceAtLeast(1)
            val targetH = baseH.roundToInt().coerceAtLeast(1)

            AndroidView(
                factory = { ctx ->
                    TextureView(ctx).apply {
                        isOpaque = true
                        surfaceTextureListener = bridge
                    }
                },
                onRelease = { view ->
                    view.surfaceTextureListener = null
                    bridge.detach()
                },
                modifier =
                    Modifier.align(Alignment.Center)
                        .layout { measurable, _ ->
                            val p = measurable.measure(Constraints.fixed(targetW, targetH))
                            layout(p.width, p.height) { p.place(0, 0) }
                        }
                        .graphicsLayer {
                            scaleX = viewport.zoom
                            scaleY = viewport.zoom
                            translationX = viewport.panX
                            translationY = viewport.panY
                        },
            )

            Box(
                modifier =
                    Modifier.fillMaxSize().pointerInput(state.session) {
                        awaitEachGesture {
                            val down = awaitFirstDown(requireUnconsumed = false)
                            val downPos = down.position
                            val downId = down.id
                            val slop = viewConfiguration.touchSlop
                            var remainingLongPress = viewConfiguration.longPressTimeoutMillis
                            var lastEventTime = down.uptimeMillis
                            val startRemote =
                                if (latestCanControl)
                                    latestGeo.toRemote(downPos, viewport, clamp = false)
                                else null

                            var mode = GestureMode.SINGLE_PENDING
                            var dragging = false
                            var longPressFired = false
                            var lastRemote = startRemote
                            var singlePrev = downPos

                            var twoMode = TwoFingerMode.UNDECIDED
                            var id0: PointerId? = null
                            var id1: PointerId? = null
                            var startP0 = Offset.Zero
                            var startP1 = Offset.Zero
                            var startSpan = 0f
                            var startCentroid = Offset.Zero
                            var prevCentroid = Offset.Zero
                            var prevSpan = 0f
                            var scrollAccumX = 0f
                            var scrollAccumY = 0f

                            try {
                                while (true) {
                                    val waitLongPress =
                                        mode == GestureMode.SINGLE_PENDING &&
                                            latestCanControl &&
                                            startRemote != null
                                    val event =
                                        if (waitLongPress) {
                                            if (remainingLongPress <= 0L) null
                                            else
                                                withTimeoutOrNull(remainingLongPress) {
                                                    awaitPointerEvent()
                                                }
                                        } else {
                                            awaitPointerEvent()
                                        }
                                    if (event == null) {
                                        if (latestCanControl && startRemote != null) {
                                            longPressFired = true
                                            mode = GestureMode.SINGLE_DONE
                                            haptic.performHapticFeedback(
                                                HapticFeedbackType.LongPress
                                            )
                                            latestActions.button(
                                                startRemote.first,
                                                startRemote.second,
                                                2,
                                                true,
                                            )
                                            latestActions.button(
                                                startRemote.first,
                                                startRemote.second,
                                                2,
                                                false,
                                            )
                                        }
                                        continue
                                    }

                                    val now =
                                        event.changes.firstOrNull()?.uptimeMillis ?: lastEventTime
                                    if (waitLongPress)
                                        remainingLongPress -=
                                            (now - lastEventTime).coerceAtLeast(0L)
                                    lastEventTime = now

                                    val pressed = event.changes.filter { it.pressed }
                                    if (pressed.isEmpty()) {
                                        if (dragging) {
                                            val upPos =
                                                event.changes
                                                    .firstOrNull { it.id == downId }
                                                    ?.position
                                            val endRemote =
                                                upPos?.let {
                                                    latestGeo.toRemote(it, viewport, clamp = true)
                                                } ?: lastRemote
                                            if (endRemote != null && latestCanControl) {
                                                latestActions.button(
                                                    endRemote.first,
                                                    endRemote.second,
                                                    1,
                                                    false,
                                                )
                                            } else {
                                                latestActions.release()
                                            }
                                            dragging = false
                                        } else if (
                                            mode == GestureMode.SINGLE_PENDING &&
                                                latestCanControl &&
                                                startRemote != null &&
                                                !longPressFired
                                        ) {
                                            val up = event.changes.firstOrNull { it.id == downId }
                                            if (
                                                up != null &&
                                                    !up.isConsumed &&
                                                    (up.position - downPos).getDistance() < slop
                                            ) {
                                                val tap =
                                                    latestGeo.toRemote(
                                                        up.position,
                                                        viewport,
                                                        clamp = false,
                                                    ) ?: startRemote
                                                latestActions.button(tap.first, tap.second, 1, true)
                                                latestActions.button(
                                                    tap.first,
                                                    tap.second,
                                                    1,
                                                    false,
                                                )
                                            }
                                        }
                                        break
                                    }

                                    if (pressed.size >= 2) {
                                        if (dragging) {
                                            val end = lastRemote
                                            if (end != null && latestCanControl) {
                                                latestActions.button(
                                                    end.first,
                                                    end.second,
                                                    1,
                                                    false,
                                                )
                                            } else {
                                                latestActions.release()
                                            }
                                            dragging = false
                                        }
                                        if (mode != GestureMode.TWO_FINGER) {
                                            mode = GestureMode.TWO_FINGER
                                            id0 = pressed[0].id
                                            id1 = pressed[1].id
                                            startP0 = pressed[0].position
                                            startP1 = pressed[1].position
                                            startSpan = (startP0 - startP1).getDistance()
                                            startCentroid = (startP0 + startP1) / 2f
                                            prevCentroid = startCentroid
                                            prevSpan = startSpan
                                            scrollAccumX = 0f
                                            scrollAccumY = 0f
                                            twoMode =
                                                if (latestCanControl) TwoFingerMode.UNDECIDED
                                                else TwoFingerMode.PINCH_PAN
                                        } else {
                                            val c0 = pressed.firstOrNull { it.id == id0 }
                                            val c1 = pressed.firstOrNull { it.id == id1 }
                                            if (c0 == null || c1 == null) {
                                                id0 = pressed[0].id
                                                id1 = pressed[1].id
                                                val p0 = pressed[0].position
                                                val p1 = pressed[1].position
                                                prevCentroid = (p0 + p1) / 2f
                                                prevSpan = (p0 - p1).getDistance()
                                            } else {
                                                val p0 = c0.position
                                                val p1 = c1.position
                                                val curSpan = (p0 - p1).getDistance()
                                                val curCentroid = (p0 + p1) / 2f
                                                val panDelta = curCentroid - prevCentroid
                                                val zoomFactor =
                                                    if (prevSpan > 1f && curSpan > 1f)
                                                        curSpan / prevSpan
                                                    else 1f

                                                if (twoMode == TwoFingerMode.UNDECIDED) {
                                                    val d0 = p0 - startP0
                                                    val d1 = p1 - startP1
                                                    val spanDelta = abs(curSpan - startSpan)
                                                    val moveDist =
                                                        (curCentroid - startCentroid).getDistance()
                                                    if (
                                                        spanDelta >= slop * 0.75f ||
                                                            moveDist >= slop
                                                    ) {
                                                        val l0 = d0.getDistance()
                                                        val l1 = d1.getDistance()
                                                        val dot = d0.x * d1.x + d0.y * d1.y
                                                        val parallel =
                                                            l0 > slop * 0.4f &&
                                                                l1 > slop * 0.4f &&
                                                                dot / (l0 * l1) > 0.5f
                                                        if (
                                                            latestCanControl &&
                                                                parallel &&
                                                                spanDelta < moveDist * 0.45f
                                                        ) {
                                                            twoMode = TwoFingerMode.REMOTE_WHEEL
                                                            latestGeo
                                                                .toRemote(
                                                                    curCentroid,
                                                                    viewport,
                                                                    clamp = false,
                                                                )
                                                                ?.let {
                                                                    latestActions.move(
                                                                        it.first,
                                                                        it.second,
                                                                    )
                                                                }
                                                            prevCentroid = curCentroid
                                                        } else {
                                                            twoMode = TwoFingerMode.PINCH_PAN
                                                        }
                                                    }
                                                }

                                                if (twoMode == TwoFingerMode.PINCH_PAN) {
                                                    val g = latestGeo
                                                    viewport.applyTransform(
                                                        zoomFactor,
                                                        panDelta,
                                                        curCentroid,
                                                        g.viewW,
                                                        g.viewH,
                                                        g.baseW,
                                                        g.baseH,
                                                    )
                                                } else if (
                                                    twoMode == TwoFingerMode.REMOTE_WHEEL &&
                                                        latestCanControl
                                                ) {
                                                    scrollAccumX -= panDelta.x
                                                    scrollAccumY -= panDelta.y
                                                    val sx = (scrollAccumX / scrollStepPx).toInt()
                                                    val sy = (scrollAccumY / scrollStepPx).toInt()
                                                    if (sx != 0 || sy != 0) {
                                                        scrollAccumX -= sx * scrollStepPx
                                                        scrollAccumY -= sy * scrollStepPx
                                                        latestActions.wheel(sx, sy)
                                                    }
                                                }
                                                prevCentroid = curCentroid
                                                prevSpan = curSpan
                                            }
                                        }
                                        pressed.forEach { it.consume() }
                                    } else {
                                        val p = pressed[0]
                                        when (mode) {
                                            GestureMode.TWO_FINGER -> {
                                                mode = GestureMode.SINGLE_DONE
                                                p.consume()
                                            }
                                            GestureMode.SINGLE_DONE -> p.consume()
                                            GestureMode.SINGLE_PENDING -> {
                                                if (p.id != downId) {
                                                    mode = GestureMode.SINGLE_DONE
                                                    p.consume()
                                                } else if (
                                                    (p.position - downPos).getDistance() >= slop
                                                ) {
                                                    if (latestCanControl && startRemote != null) {
                                                        mode = GestureMode.SINGLE_DRAG
                                                        dragging = true
                                                        latestActions.button(
                                                            startRemote.first,
                                                            startRemote.second,
                                                            1,
                                                            true,
                                                        )
                                                        val cur =
                                                            latestGeo.toRemote(
                                                                p.position,
                                                                viewport,
                                                                clamp = true,
                                                            ) ?: startRemote
                                                        lastRemote = cur
                                                        latestActions.move(cur.first, cur.second)
                                                        p.consume()
                                                    } else if (
                                                        !latestCanControl && viewport.zoom > 1.01f
                                                    ) {
                                                        mode = GestureMode.LOCAL_PAN
                                                        singlePrev = p.position
                                                        p.consume()
                                                    } else {
                                                        mode = GestureMode.SINGLE_DONE
                                                    }
                                                }
                                            }
                                            GestureMode.SINGLE_DRAG -> {
                                                if (!latestCanControl) {
                                                    latestActions.release()
                                                    dragging = false
                                                    mode = GestureMode.SINGLE_DONE
                                                } else {
                                                    val cur =
                                                        latestGeo.toRemote(
                                                            p.position,
                                                            viewport,
                                                            clamp = true,
                                                        )
                                                    if (cur != null && cur != lastRemote) {
                                                        lastRemote = cur
                                                        latestActions.move(cur.first, cur.second)
                                                    }
                                                }
                                                p.consume()
                                            }
                                            GestureMode.LOCAL_PAN -> {
                                                val delta = p.position - singlePrev
                                                singlePrev = p.position
                                                val g = latestGeo
                                                viewport.applyTransform(
                                                    1f,
                                                    delta,
                                                    p.position,
                                                    g.viewW,
                                                    g.viewH,
                                                    g.baseW,
                                                    g.baseH,
                                                )
                                                p.consume()
                                            }
                                        }
                                    }
                                }
                            } finally {
                                if (dragging) {
                                    dragging = false
                                    latestActions.release()
                                }
                            }
                        }
                    }
            )
        }
    }
}
