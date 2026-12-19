package app.irisdesk.mobile

import androidx.compose.ui.geometry.Offset
import org.junit.Assert.assertEquals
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
}
