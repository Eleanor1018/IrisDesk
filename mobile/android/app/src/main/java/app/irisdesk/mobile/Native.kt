package app.irisdesk.mobile

import android.view.Surface

internal object Native {
    init { System.loadLibrary("iris_android") }

    external fun open(
        roots: ByteArray,
        server: ByteArray,
        invitation: ByteArray,
        hardware: Boolean,
        relay: Boolean,
    ): Long
    external fun status(handle: Long, out: ByteArray): Int
    external fun acquire(surface: Surface): Long
    external fun release(window: Long)
    external fun render(handle: Long, window: Long): Long
    external fun presented(handle: Long): Boolean
    external fun input(handle: Long, action: ByteArray): Boolean
    external fun close(handle: Long)
}
