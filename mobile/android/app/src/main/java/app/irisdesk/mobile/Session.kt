package app.irisdesk.mobile

import android.content.Context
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
    initial: DeskState,
    private val emit: (DeskState) -> Unit,
) {
    private val stopped = AtomicBoolean()
    private val acknowledged = AtomicBoolean()
    private val generation = AtomicLong()
    private val queued = AtomicInteger()
    private val motion = AtomicReference<String?>()

    // Everything below is confined to io.
    private var snapshot = initial
    private var handle = 0L
    private var target = 0L
    private var targetGeneration = 0L
    private var posted = false
    private var nextStatus = 0L
    private val statusBytes = ByteArray(4096)
    private var task: ScheduledFuture<*>? = null

    fun open(context: Context, request: Connection) = io.execute {
        if (stopped.get()) return@execute
        val roots = try {
            exportSystemRoots(context)
        } catch (_: Exception) {
            fail("无法读取系统信任证书")
            return@execute
        }
        if (stopped.get()) return@execute
        val token = request.invite.encodeToByteArray()
        try {
            handle = Native.open(
                roots,
                (if (request.lan) "" else request.server).encodeToByteArray(),
                token, request.hardware, request.relay && !request.lan,
            )
        } catch (_: LinkageError) {
            fail("无法加载媒体组件")
            return@execute
        } finally {
            token.fill(0)
        }
        if (handle == 0L) {
            fail("无法启动连接，请检查邀请和服务器地址")
            return@execute
        }
        if (!stopped.get()) {
            task = io.scheduleWithFixedDelay(::tick, 0, 8, TimeUnit.MILLISECONDS)
        }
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
                if (next != snapshot) {
                    snapshot = next
                    emit(next)
                }
            }
            motion.getAndSet(null)?.let { command ->
                // Motion is replaceable. A full cursor lane drops this sample.
                if (snapshot.control && !stopped.get()) {
                    Native.input(handle, command.encodeToByteArray())
                }
            }
            if (target == 0L || targetGeneration != generation.get()) return
            val size = Native.render(handle, target)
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

    fun attach(surface: Surface?) {
        if (stopped.get()) return
        val sequence = generation.incrementAndGet()
        // Acquire synchronously. The caller can now release its Java reference.
        val next = if (surface == null) 0L else Native.acquire(surface)
        io.execute {
            if (stopped.get() || generation.get() != sequence) {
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

    fun presented() {
        if (acknowledged.get() || stopped.get()) return
        val sequence = generation.get()
        io.execute {
            if (stopped.get() || !posted || acknowledged.get() || target == 0L ||
                sequence != generation.get() || targetGeneration != sequence
            ) return@execute
            if (Native.presented(handle)) acknowledged.set(true)
            else fail("无法确认首帧")
        }
    }

    fun move(command: String) {
        if (!stopped.get() && acknowledged.get()) motion.set(command)
    }

    fun input(commands: List<String>) {
        if (stopped.get() || !acknowledged.get() || commands.isEmpty()) return
        motion.set(null)
        if (queued.addAndGet(commands.size) > 192) {
            stop(DeskState(Phase.ERROR, "控制通道拥堵，已断开连接"))
            return
        }
        io.execute {
            try {
                if (!snapshot.control || stopped.get()) return@execute
                for (command in commands) if (!sendReliable(command)) break
            } finally {
                queued.addAndGet(-commands.size)
            }
        }
    }

    private fun sendReliable(command: String): Boolean {
        if (stopped.get()) return false
        if (Native.input(handle, command.encodeToByteArray())) return true
        fail("远程操作已中止")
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
        motion.set(null)
        if (target != 0L) Native.release(target)
        if (handle != 0L) Native.close(handle)
        target = 0L
        handle = 0L
    }
}
