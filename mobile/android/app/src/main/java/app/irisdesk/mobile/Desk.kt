package app.irisdesk.mobile

import android.view.Surface
import org.json.JSONObject
import java.net.URI

enum class Phase { IDLE, CONNECTING, APPROVAL, WAITING, STREAMING, ERROR }

data class DeskState(
    val phase: Phase = Phase.IDLE,
    val message: String = "",
    val check: String = "",
    val control: Boolean = false,
    val width: Int = 0,
    val height: Int = 0,
    val route: String = "",
    val rtt: Int = -1,
    val session: Long = 0,
) {
    internal fun update(status: JSONObject): DeskState {
        val next = when (status.getString("phase")) {
            "connecting" -> Phase.CONNECTING
            "waiting" -> Phase.APPROVAL
            "granted" -> Phase.WAITING
            "streaming" -> Phase.STREAMING
            "ended" -> Phase.IDLE
            else -> Phase.ERROR
        }
        if (next == Phase.IDLE) return DeskState()
        val message = status.optString("message")
        if (next == Phase.ERROR) return DeskState(next, message.ifEmpty { "连接中断" })
        return copy(
            phase = next,
            message = message,
            check = if (next == Phase.APPROVAL) status.optString("checkCode") else "",
            control = next == Phase.STREAMING && status.optBoolean("control"),
            route = status.optString("route"),
            rtt = status.optInt("rtt", -1),
        )
    }
}

interface DeskActions {
    fun connect(invite: String, server: String, hardware: Boolean, relay: Boolean)
    fun disconnect()
    fun dismiss()
    fun attach(session: Long, surface: Surface?)
    fun presented(session: Long)
    fun release()
    fun move(x: Int, y: Int)
    fun button(x: Int, y: Int, button: Int, down: Boolean)
    fun wheel(x: Int, y: Int)
    fun key(hid: Int, down: Boolean)
    fun text(text: String)
}

// A plain class keeps the capability out of generated toString() and equals().
internal class Connection(
    val invite: String,
    val server: String,
    val hardware: Boolean,
    val relay: Boolean,
) {
    val lan = invite.startsWith("iris-lan-v1.")

    // The Rust core checks the encoded key, endpoint and invitation again.
    fun error(): String? = inviteError(invite) ?: when {
        !lan && !validServer(server) -> "请填写电脑当前使用的 WSS 服务器地址"
        else -> null
    }

    companion object {
        private val LAN = Regex("""iris-lan-v1[.][a-zA-Z0-9_-]{51}""")
        private val WAN = Regex("""WAN1-[0-9]{9}-[23456789ABCDEFGHJKLMNPQRSTUVWXYZ]{8}[.][a-zA-Z0-9_-]{43}""")

        fun inviteError(input: String): String? = when {
            LAN.matches(input) || WAN.matches(input) -> null
            input.startsWith("iris-lan-v1.") -> "请完整粘贴局域网邀请"
            input.startsWith("WAN1-") -> "请完整粘贴外网邀请"
            else -> "请粘贴完整邀请，仅输入 IP 或短码无效"
        }

        fun validServer(raw: String): Boolean {
            if (raw.length !in 7..250) return false
            val uri = runCatching { URI(raw) }.getOrNull() ?: return false
            return uri.scheme.equals("wss", ignoreCase = true) && !uri.rawAuthority.isNullOrEmpty() &&
                uri.rawAuthority.none { it in "%@" } && !uri.rawAuthority.endsWith(':') &&
                uri.rawQuery == null && uri.rawFragment == null && '@' !in raw
        }
    }
}
