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

internal class DeskModel(application: Application) : AndroidViewModel(application) {
    private val current = MutableStateFlow(DeskState())
    val state = current.asStateFlow()
    private val io = ScheduledThreadPoolExecutor(1) { job -> Thread(job, "IrisDesk session") }
        .apply { removeOnCancelPolicy = true }
    private val directory = ComputerDirectory(application, io) { peers, message, damaged ->
        current.update {
            it.copy(
                computers = peers, hasServer = peers.isNotEmpty(),
                directoryMessage = message, pairingDamaged = damaged,
            )
        }
    }
    @Volatile private var visibility: Any? = null
    private var id = 0L
    private var live: Session? = null
    private var pending: Connection? = null

    fun foreground() {
        visibility = Any()
        io.execute(directory::start)
    }

    fun background() {
        visibility = null
        current.update { it.copy(pairingDamaged = false) }
        disconnect()
        io.execute(directory::stop)
    }

    private fun replaceSession(next: DeskState) {
        current.update { next.withDirectory(it) }
    }

    private fun start(message: String) {
        // A new call gets a fresh high word. Rust advances the low word on retry.
        replaceSession(DeskState(Phase.CONNECTING, message, session = (++id shl 32) or 1L))
    }

    private fun connect(invite: String, server: String, hardware: Boolean, relay: Boolean, name: String) {
        if (current.value.phase !in setOf(Phase.IDLE, Phase.ERROR)) return
        val request = Connection(invite.trim(), server.trim(), hardware, relay, name.trim())
        request.error(current.value.hasServer)?.let {
            replaceSession(DeskState(Phase.ERROR, it))
            return
        }
        val context = getApplication<Application>()
        val ask = Build.VERSION.SDK_INT >= 37 && request.lan &&
            context.checkSelfPermission(LAN_PERMISSION) != PackageManager.PERMISSION_GRANTED
        start(if (ask) "等待本地网络权限" else "正在连接")
        if (ask) pending = request else begin { directory.open(request) }
    }

    fun permission(granted: Boolean) {
        val request = pending ?: return
        pending = null
        if (granted) begin { directory.open(request) }
        else replaceSession(DeskState(Phase.ERROR, "连接局域网电脑需要本地网络权限"))
    }

    private fun dial(id: String, hardware: Boolean, relay: Boolean) {
        val state = current.value
        if (state.phase != Phase.IDLE || state.computers.none { it.id == id && it.online }) return
        start("正在联系设备")
        begin { directory.dial(id, hardware, relay) }
    }

    private fun forget(id: String) {
        if (current.value.phase == Phase.IDLE) io.execute { directory.forget(id) }
    }

    private fun begin(open: () -> Opened) {
        val initial = current.value
        live = Session(io, directory, initial) { next ->
            current.update { old ->
                if (old.sameCall(initial.session)) next.withDirectory(old) else old
            }
        }.also { it.open(open) }
    }

    private fun disconnect() {
        pending = null
        replaceSession(DeskState())
        live?.stop()
        live = null
    }

    fun release() {
        controller(current.value.session)?.input(listOf(Commands.RELEASE))
    }

    private fun controller(token: Long) = live?.takeIf { current.value.acceptsInput(token) }

    // A delayed IME commit, gesture or dispose callback must retain the token
    // from its original screen, even if the new transport is already active.
    fun actions(token: Long, askPermission: () -> Unit) = object : DeskActions {
        override fun connect(invite: String, server: String, hardware: Boolean, relay: Boolean, name: String) {
            if (current.value.session != token || pending != null) return
            this@DeskModel.connect(invite, server, hardware, relay, name)
            if (pending != null) askPermission()
        }

        override fun dial(id: String, hardware: Boolean, relay: Boolean) = this@DeskModel.dial(id, hardware, relay)
        override fun forget(id: String) = this@DeskModel.forget(id)

        override fun resetPairing() {
            val visible = visibility ?: return
            val allowed = { visibility === visible && current.value.canResetPairing }
            if (allowed()) io.execute { directory.resetPairing(allowed) }
        }

        override fun disconnect() {
            // Unlike input, cancel applies to this call across rejoin attempts.
            if (current.value.sameCall(token)) this@DeskModel.disconnect()
        }

        override fun dismiss() {
            if (current.value.phase == Phase.ERROR) disconnect()
        }

        override fun attach(session: Long, surface: Surface?) {
            if (current.value.session == session) live?.attach(session, surface)
        }

        override fun presented(session: Long) {
            if (current.value.session == session) live?.presented(session)
        }

        override fun release() {
            controller(token)?.input(listOf(Commands.RELEASE))
        }

        override fun move(x: Int, y: Int) {
            controller(token)?.move(Commands.motion(x, y))
        }

        override fun button(x: Int, y: Int, button: Int, down: Boolean) {
            if (button in 1..3) controller(token)?.input(listOf(Commands.button(x, y, button, down)))
        }

        override fun wheel(x: Int, y: Int) {
            controller(token)?.input(listOf(Commands.wheel(x, y)))
        }

        override fun key(hid: Int, down: Boolean) {
            if (hid in 1..255) controller(token)?.input(listOf(Commands.key(hid, down)))
        }

        override fun text(text: String) {
            val link = controller(token) ?: return
            val commands = Commands.committed(text)
            if (commands != null) link.input(commands)
            else link.stop(DeskState(Phase.ERROR, "输入内容过长或格式无效，已断开连接"))
        }
    }

    override fun onCleared() {
        background()
        io.shutdown()
    }
}
