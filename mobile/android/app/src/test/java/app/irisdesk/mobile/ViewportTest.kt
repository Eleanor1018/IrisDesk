package app.irisdesk.mobile

import androidx.compose.ui.geometry.Offset
import androidx.lifecycle.Lifecycle
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ViewportTest {
    @Test
    fun aRotatedViewportCannotPanBeyondVisibleVideo() {
        val view = DeskViewportState()
        view.applyTransform(12f, Offset(5000f, -5000f), Offset(200f, 400f), 400f, 800f, 400f, 200f)
        assertEquals(5f, view.zoom, 0.001f)
        assertEquals(800f, view.panX, 0.001f)
        assertEquals(-100f, view.panY, 0.001f)
        view.clamp(800f, 400f, 400f, 400f)
        assertEquals(600f, view.panX, 0.001f)
        view.reset()
        assertEquals(1f, view.zoom, 0.001f)
        assertEquals(0f, view.panX, 0.001f)
        assertEquals(0f, view.panY, 0.001f)
    }

    @Test
    fun centeredZoomDoesNotExposeBlackBordersAsPannableArea() {
        val view = DeskViewportState()
        view.applyTransform(2f, Offset(0f, -150f), Offset(200f, 400f), 400f, 800f, 400f, 200f)
        assertEquals(0f, view.panX, 0.001f)
        assertEquals(0f, view.panY, 0.001f)
        view.applyTransform(0.25f, Offset(100f, 150f), Offset.Zero, 400f, 800f, 400f, 200f)
        assertEquals(1f, view.zoom, 0.001f)
        assertEquals(0f, view.panX, 0.001f)
        assertEquals(0f, view.panY, 0.001f)
    }

    @Test
    fun remoteTouchRequiresAnActiveFocusedControlSession() {
        val session = DeskState(phase = Phase.STREAMING, control = true)
        assertTrue(session.allowsTouch(true, Lifecycle.State.RESUMED))
        assertFalse(session.allowsTouch(false, Lifecycle.State.RESUMED))
        assertFalse(session.allowsTouch(true, Lifecycle.State.STARTED))
        assertFalse(session.copy(control = false).allowsTouch(true, Lifecycle.State.RESUMED))
        assertFalse(session.copy(phase = Phase.WAITING).allowsTouch(true, Lifecycle.State.RESUMED))
    }

    @Test
    fun touchingMarginsCannotClickButDraggingOutClampsToTheClosestEdge() {
        val geometry = VideoGeometry(400f, 800f, 400f, 200f)
        val view = DeskViewportState()
        assertNull(geometry.toRemote(Offset(100f, 299f), view, false))
        assertNull(geometry.toRemote(Offset(Float.NaN, 300f), view, true))
        assertEquals(0 to 0, geometry.toRemote(Offset(0f, 300f), view, false))
        assertEquals(65535 to 65535, geometry.toRemote(Offset(400f, 500f), view, false))
        assertEquals(32768 to 65535, geometry.toRemote(Offset(200f, 700f), view, true))
    }

    @Test
    fun pinchKeepsTheOriginalDesktopPixelUnderTheMovingCentroid() {
        val geometry = VideoGeometry(400f, 400f, 400f, 400f)
        val view = DeskViewportState()
        val before = geometry.toRemote(Offset(100f, 200f), view, false)
        val gesture =
            TwoFingerGesture(
                Offset(50f, 200f),
                Offset(150f, 200f),
                geometry,
                view,
                8f,
                24f,
                true,
                { _, _ -> error("Unexpected move") },
                { _, _ -> error("Unexpected wheel") },
            )
        gesture.update(Offset(48f, 200f), Offset(153f, 200f))
        gesture.update(Offset(30f, 240f), Offset(230f, 240f))
        assertEquals(2f, view.zoom, 0.001f)
        assertEquals(before, geometry.toRemote(Offset(130f, 240f), view, false))
    }

    @Test
    fun parallelMotionScrollsOnlyInsideAnUnzoomedControllableDesktop() {
        val view = DeskViewportState()
        val geometry = VideoGeometry(400f, 800f, 400f, 200f)
        val moves = mutableListOf<Pair<Int, Int>>()
        val wheels = mutableListOf<Pair<Int, Int>>()
        fun pan(y: Float, control: Boolean) {
            val gesture =
                TwoFingerGesture(
                    Offset(100f, y),
                    Offset(300f, y),
                    geometry,
                    view,
                    8f,
                    24f,
                    control,
                    { x, y -> moves.add(x to y) },
                    { x, y -> wheels.add(x to y) },
                )
            for (delta in listOf(5f, 18f, 36f, 48f)) {
                gesture.update(Offset(100f + delta, y), Offset(300f + delta, y))
            }
        }
        pan(200f, true)
        pan(400f, false)
        assertTrue(moves.isEmpty() && wheels.isEmpty())
        pan(400f, true)
        assertEquals(listOf(32768 to 32768), moves)
        assertEquals(listOf(-1 to 0, -1 to 0), wheels)
        view.applyTransform(2f, Offset.Zero, Offset(200f, 400f), 400f, 800f, 400f, 200f)
        pan(400f, true)
        assertEquals(48f, view.panX, 0.001f)
        assertEquals(1, moves.size)
        assertEquals(2, wheels.size)
    }
}
