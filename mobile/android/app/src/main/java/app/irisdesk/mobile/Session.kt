package app.irisdesk.mobile

import android.os.SystemClock
import android.view.Surface
import org.json.JSONObject
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.ScheduledThreadPoolExecutor
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference

/** One ordered worker owns the native handle, outstanding windows and close. */
internal class Session(
    private val io: ScheduledThreadPoolExecutor,
    private val directory: ComputerDirectory,
    initial: DeskState,
    private val emit: (DeskState) -> Unit,
) {
    private val stopped = AtomicBoolean()
    private val acknowledgedEpoch = AtomicInteger()
    private val generation = AtomicLong()
    private val queued = AtomicInteger()
    private class Motion(val epoch: Int, val command: String)
    private val motion = AtomicReference<Motion?>()

    // Everything below is confined to io.
    private var snapshot = initial
    private var handle = 0L
    private var pairing: Pairing? = null
    private var target = 0L
    private var targetGeneration = 0L
    private var posted = false
    private var nextStatus = 0L
    private val statusBytes = ByteArray(4096)
    private var task: ScheduledFuture<*>? = null

    fun open(start: () -> Opened) = io.execute {
        if (stopped.get()) return@execute
        try {
            val opened = start()
            handle = opened.handle
            pairing = opened.pairing
            if (handle == 0L) {
                fail("无法启动连接，请检查共享码和服务器地址")
                return@execute
            }
            if (!stopped.get()) {
                task = io.scheduleWithFixedDelay(::tick, 0, 8, TimeUnit.MILLISECONDS)
            }
        } catch (error: ConnectionFailure) {
            fail(error.message ?: "无法启动连接")
        } catch (_: Exception) {
            fail("无法读取系统信任证书或启动连接")
        } catch (_: LinkageError) {
            fail("无法加载媒体组件")
        }
    }

    private fun detach() {
        acknowledgedEpoch.set(0)
        motion.set(null)
        generation.incrementAndGet()
        if (target != 0L) Native.release(target)
        target = 0L
        posted = false
    }

    private fun tick() {
        if (stopped.get()) return
        try {
            val now = SystemClock.elapsedRealtime()
            if (now >= nextStatus) {
                nextStatus = now + 100
                val n = Native.status(handle, statusBytes)
                if (n <= 0) return fail("无法读取远端状态")
                val status = JSONObject(statusBytes.decodeToString(0, n))
                val next = snapshot.update(status)
                if (next.phase == Phase.ERROR || next.phase == Phase.IDLE) return finish(next)
                if (next.epoch != snapshot.epoch) detach()
                if (next.phase == Phase.STREAMING && !stopped.get()) {
                    pairing?.let { directory.remember(it, status) }
                    pairing = null
                }
                if (next != snapshot) {
                    snapshot = next
                    emit(next)
                }
            }
            motion.getAndSet(null)?.let(::sendMotion)
            if (target == 0L || targetGeneration != generation.get()) return
            val size = Native.render(handle, target, snapshot.epoch)
            if (size == 0L || targetGeneration != generation.get()) return
            if (size < 0L) return fail("显示画面失败，请重新连接")
            posted = true
            val w = (size ushr 32).toInt()
            val h = size.toInt()
            if (snapshot.width != w || snapshot.height != h) {
                snapshot = snapshot.copy(width = w, height = h)
                emit(snapshot)
            }
        } catch (_: Exception) {
            fail("无法处理会话数据")
        }
    }

    fun attach(session: Long, surface: Surface?) {
        if (stopped.get()) return
        val sequence = generation.incrementAndGet()
        // Acquire synchronously. The caller can now release its Java reference.
        val next = if (surface == null) 0L else Native.acquire(surface)
        io.execute {
            if (stopped.get() || generation.get() != sequence || snapshot.session != session) {
                if (next != 0L) Native.release(next)
                return@execute
            }
            if (target != 0L) Native.release(target)
            target = next
            targetGeneration = sequence
            posted = false
            if (surface != null && next == 0L) fail("无法创建画面")
        }
    }

    fun presented(session: Long) {
        if (acknowledgedEpoch.get() != 0 || stopped.get()) return
        val sequence = generation.get()
        io.execute {
            if (stopped.get() || !posted || acknowledgedEpoch.get() != 0 || target == 0L ||
                snapshot.session != session ||
                sequence != generation.get() || targetGeneration != sequence
            ) return@execute
            if (accepted(Native.presented(handle, snapshot.epoch), "无法确认首帧")) {
                acknowledgedEpoch.set(snapshot.epoch)
            }
        }
    }

    fun move(command: String) {
        val epoch = acknowledgedEpoch.get()
        if (!stopped.get() && epoch != 0) motion.set(Motion(epoch, command))
    }

    private fun sendMotion(sample: Motion) {
        if (sample.epoch == snapshot.epoch && snapshot.control && !stopped.get()) {
            Native.input(handle, sample.command.encodeToByteArray(), sample.epoch)
        }
    }

    fun input(commands: List<String>) {
        val epoch = acknowledgedEpoch.get()
        if (stopped.get() || epoch == 0 || commands.isEmpty()) return
        val before = motion.getAndSet(null)
        if (queued.addAndGet(commands.size) > 192) {
            stop(DeskState(Phase.ERROR, "控制通道拥堵，已断开连接"))
            return
        }
        io.execute {
            try {
                if (!snapshot.control || stopped.get() || epoch != snapshot.epoch) return@execute
                before?.let(::sendMotion)
                for (command in commands) if (!sendReliable(command, epoch)) break
            } finally {
                queued.addAndGet(-commands.size)
            }
        }
    }

    private fun sendReliable(command: String, epoch: Int): Boolean {
        if (stopped.get()) return false
        return accepted(Native.input(handle, command.encodeToByteArray(), epoch), "远程操作已中止")
    }

    private fun accepted(result: Int, fallback: String): Boolean {
        if (result == 0) return true
        acknowledgedEpoch.set(0)
        motion.set(null)
        nextStatus = 0
        // Rust may have already advanced while a Surface callback was queued.
        if (result != -2) {
            val reason = runCatching {
                val n = Native.status(handle, statusBytes)
                val status = JSONObject(statusBytes.decodeToString(0, n))
                status.optString("message").takeIf { status.optString("phase") == "error" && it.isNotBlank() }
            }.getOrNull()
            fail(reason ?: fallback)
        }
        return false
    }

    fun stop(final: DeskState = DeskState()) {
        if (stopped.compareAndSet(false, true)) {
            emit(final)
            io.execute { close() }
        }
    }

    private fun fail(message: String) = finish(DeskState(Phase.ERROR, message))

    private fun finish(final: DeskState) {
        if (stopped.compareAndSet(false, true)) {
            emit(final)
            close()
        }
    }

    private fun close() {
        task?.cancel(false)
        detach()
        pairing?.seed?.fill(0)
        pairing = null
        if (handle != 0L) Native.close(handle)
        handle = 0L
    }
}
