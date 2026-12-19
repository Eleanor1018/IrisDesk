package app.irisdesk.mobile

import android.app.Application
import android.content.pm.PackageManager
import android.os.Build
import android.view.Surface
import androidx.lifecycle.AndroidViewModel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import java.util.concurrent.ScheduledThreadPoolExecutor

internal const val LAN_PERMISSION = "android.permission.ACCESS_LOCAL_NETWORK"

internal class DeskModel(application: Application) : AndroidViewModel(application), DeskActions {
    private val current = MutableStateFlow(DeskState())
    val state = current.asStateFlow()
    private val io = ScheduledThreadPoolExecutor(1) { job -> Thread(job, "IrisDesk session") }
        .apply { removeOnCancelPolicy = true }
    private var id = 0L
    private var live: Session? = null
    private var pending: Connection? = null
    val needsPermission get() = pending != null

    override fun connect(invite: String, server: String, hardware: Boolean, relay: Boolean) {
        if (current.value.phase !in setOf(Phase.IDLE, Phase.ERROR)) return
        val request = Connection(invite.trim(), server.trim(), hardware, relay)
        request.error()?.let {
            current.value = DeskState(Phase.ERROR, it)
            return
        }
        val context = getApplication<Application>()
        val ask = Build.VERSION.SDK_INT >= 37 && request.lan &&
            context.checkSelfPermission(LAN_PERMISSION) != PackageManager.PERMISSION_GRANTED
        current.value = DeskState(
            phase = Phase.CONNECTING, session = ++id,
            message = if (ask) "等待本地网络权限" else "正在连接",
        )
        if (ask) pending = request else begin(request)
    }

    fun permission(granted: Boolean) {
        val request = pending ?: return
        pending = null
        if (granted) begin(request)
        else current.value = DeskState(Phase.ERROR, "连接局域网电脑需要本地网络权限")
    }

    private fun begin(request: Connection) {
        val initial = current.value
        live = Session(io, initial) { next ->
            // A worker may finish after the user canceled or reconnected.
            current.update { old -> if (old.session == initial.session) next else old }
        }.also { it.open(getApplication<Application>(), request) }
    }

    override fun disconnect() {
        pending = null
        current.value = DeskState()
        live?.stop()
        live = null
    }

    override fun dismiss() {
        if (current.value.phase == Phase.ERROR) disconnect()
    }

    override fun attach(session: Long, surface: Surface?) {
        if (current.value.session == session) live?.attach(surface)
    }

    override fun presented(session: Long) {
        if (current.value.session == session) live?.presented()
    }

    private fun controller() = live?.takeIf {
        val state = current.value
        state.phase == Phase.STREAMING && state.control
    }

    override fun release() {
        controller()?.input(listOf(Commands.RELEASE))
    }

    override fun move(x: Int, y: Int) {
        controller()?.move(Commands.motion(x, y))
    }

    override fun button(x: Int, y: Int, button: Int, down: Boolean) {
        if (button in 1..3) controller()?.input(listOf(Commands.button(x, y, button, down)))
    }

    override fun wheel(x: Int, y: Int) {
        controller()?.input(listOf(Commands.wheel(x, y)))
    }

    override fun key(hid: Int, down: Boolean) {
        if (hid in 1..255) controller()?.input(listOf(Commands.key(hid, down)))
    }

    override fun text(text: String) {
        val link = controller() ?: return
        val commands = Commands.committed(text)
        if (commands != null) link.input(commands)
        else link.stop(DeskState(Phase.ERROR, "输入内容过长或格式无效，已断开连接"))
    }

    override fun onCleared() {
        disconnect()
        io.shutdown()
    }
}
