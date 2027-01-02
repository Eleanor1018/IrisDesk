package app.irisdesk.mobile

import android.view.Surface
import org.json.JSONObject
import java.net.URI

enum class Phase { IDLE, CONNECTING, APPROVAL, WAITING, STREAMING, ERROR }

data class SavedComputer(val id: String, val name: String, val online: Boolean = false)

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
    val epoch: Int = 1,
    val computers: List<SavedComputer> = emptyList(),
    val hasServer: Boolean = false,
    val directoryMessage: String = "",
    internal val pairingDamaged: Boolean = false,
) {
    val canResetPairing: Boolean
        get() = pairingDamaged && phase == Phase.IDLE && session == 0L && computers.isEmpty()

    internal fun sameCall(token: Long) = session ushr 32 == token ushr 32

    internal fun acceptsInput(token: Long) =
        session == token && phase == Phase.STREAMING && control

    internal fun withDirectory(other: DeskState) = copy(
        computers = other.computers,
        hasServer = other.hasServer,
        directoryMessage = other.directoryMessage,
        pairingDamaged = other.pairingDamaged,
    )

    internal fun update(status: JSONObject): DeskState {
        val next = when (status.getString("phase")) {
            "connecting" -> Phase.CONNECTING
            "waiting" -> if (status.optString("checkCode").isBlank()) Phase.CONNECTING else Phase.APPROVAL
            "granted" -> Phase.WAITING
            "streaming" -> Phase.STREAMING
            "ended" -> Phase.IDLE
            else -> Phase.ERROR
        }
        if (next == Phase.IDLE) return DeskState()
        val message = status.optString("message")
        if (next == Phase.ERROR) return DeskState(next, message.ifEmpty { "连接中断" })
        val round = if (status.has("epoch")) status.getInt("epoch") else epoch
        require(round >= epoch)
        val changed = round != epoch
        return copy(
            // One UI surface per transport. High bits keep the parent call ID.
            session = if (changed) (session and (-1L shl 32)) or round.toLong() else session,
            epoch = round,
            width = if (changed) 0 else width,
            height = if (changed) 0 else height,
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
    fun connect(invite: String, server: String, hardware: Boolean, relay: Boolean, name: String = "")
    fun dial(id: String, hardware: Boolean, relay: Boolean)
    fun forget(id: String)
    fun resetPairing()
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
    val name: String = "",
) {
    val lan = invite.startsWith("iris-lan-v1.")

    // The Rust core checks the encoded key, endpoint and invitation again.
    fun error(hasServer: Boolean = false): String? = inviteError(invite) ?: when {
        lan && name.isNotEmpty() -> "局域网共享码仅支持单次连接"
        name.isNotEmpty() && !validName(name) -> "请填写有效的设备名称"
        !lan && !(hasServer && server.isEmpty()) && !validServer(server) -> "请填写电脑当前使用的 WSS 服务器地址"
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

        fun validName(raw: String): Boolean =
            raw.length in 1..64 && raw == raw.trim() &&
                raw.encodeToByteArray().size <= 64 && Charsets.UTF_8.newEncoder().canEncode(raw) &&
                raw.none(Char::isISOControl) && !containsInvite(raw)

        private fun containsInvite(raw: String) = "WAN1-" in raw || "iris-lan-v1." in raw

        fun validServer(raw: String): Boolean {
            if (raw.length !in 7..250 || containsInvite(raw)) return false
            val uri = runCatching { URI(raw) }.getOrNull() ?: return false
            return uri.scheme.equals("wss", ignoreCase = true) && !uri.rawAuthority.isNullOrEmpty() &&
                uri.rawAuthority.none { it in "%@" } && !uri.rawAuthority.endsWith(':') &&
                uri.rawQuery == null && uri.rawFragment == null && '@' !in raw
        }
    }
}
