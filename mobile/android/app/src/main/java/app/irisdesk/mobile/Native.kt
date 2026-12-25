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
    external fun endpoint(server: ByteArray, out: ByteArray): Int
    external fun directory(roots: ByteArray, seed: ByteArray, server: ByteArray, peers: ByteArray): Long
    external fun snapshot(directory: Long, out: ByteArray): Int
    external fun signOut(directory: Long)
    external fun pair(
        roots: ByteArray,
        seed: ByteArray,
        server: ByteArray,
        invitation: ByteArray,
        hardware: Boolean,
        relay: Boolean,
    ): Long
    external fun dial(directory: Long, peer: ByteArray, hardware: Boolean, relay: Boolean): Long
    external fun status(handle: Long, out: ByteArray): Int
    external fun acquire(surface: Surface): Long
    external fun release(window: Long)
    external fun render(handle: Long, window: Long, epoch: Int): Long
    external fun presented(handle: Long, epoch: Int): Boolean
    external fun input(handle: Long, action: ByteArray, epoch: Int): Boolean
    external fun close(handle: Long)
}
