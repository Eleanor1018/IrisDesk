package app.irisdesk.mobile

import android.content.Context
import org.json.JSONObject
import java.security.SecureRandom
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.ScheduledThreadPoolExecutor
import java.util.concurrent.TimeUnit

internal class ConnectionFailure(message: String) : Exception(message)

/** The seed stays provisional until Rust has verified the peer and the first
 * frame has actually appeared. Each failed or cancelled attempt erases it. */
internal class Pairing(val seed: ByteArray, val server: String, val name: String) {
    fun verified(previous: Account?, status: JSONObject): Account {
        require(status.getString("phase") == "streaming")
        require(previous == null || previous.server == server && seed.contentEquals(previous.seed))
        val peer = SavedComputer(status.getString("peerId"), name)
        val peers = previous?.peers.orEmpty().filterNot { it.id == peer.id } + peer
        return Account(seed.copyOf(), server, peers)
    }
}

internal class Opened(val handle: Long, val pairing: Pairing? = null)

/** The foreground registration, sign-out and all session handles share one
 * ordered executor. Keystore and disk access never run on the UI thread. */
internal class ComputerDirectory(
    private val context: Context,
    private val io: ScheduledThreadPoolExecutor,
    private val onChange: (List<SavedComputer>, String, Boolean) -> Unit,
) {
    private val store = DeviceStore(context)
    private val bytes = ByteArray(16_384)
    private var account: Account? = null
    private var handle = 0L
    private var poll: ScheduledFuture<*>? = null
    private var loaded = false
    private var warning = ""

    private var damaged = false
    private fun publish(peers: List<SavedComputer>, message: String) = onChange(peers, message, damaged)

    fun start() {
        if (!loaded) load()
    }

    fun resetPairing(confirmed: () -> Boolean) {
        if (damaged && !loaded && confirmed()) load(confirmed)
    }

    private fun load(confirmed: (() -> Boolean)? = null) {
        damaged = false
        try {
            account = store.read(confirmed)
            loaded = true
        } catch (_: PairingDamaged) {
            damaged = true
            publish(emptyList(), "配对数据损坏或设备密钥已失效")
            return
        } catch (_: Exception) {
            publish(emptyList(), "暂时无法读取配对信息，请解锁后重新打开应用")
            return
        }
        register()
    }

    private fun register() {
        signOut()
        val saved = account ?: return publish(emptyList(), "")
        publish(saved.peers, "")
        try {
            val peers = saved.peers.joinToString(",") { it.id }.encodeToByteArray()
            handle = Native.directory(exportSystemRoots(context), saved.seed, saved.server.encodeToByteArray(), peers)
            if (handle != 0L) {
                poll = io.scheduleWithFixedDelay(::refresh, 0, 1, TimeUnit.SECONDS)
                return
            }
        } catch (_: Exception) {
            // Retain the saved account if the local trust store is unavailable.
        } catch (_: LinkageError) {
            // A missing native library must not terminate the app.
        }
        publish(saved.peers, "无法启动在线设备列表")
    }

    private fun refresh() {
        val saved = account ?: return
        try {
            val n = Native.snapshot(handle, bytes)
            check(n in 1..bytes.size)
            val json = JSONObject(bytes.decodeToString(0, n))
            val connected = json.getBoolean("connected")
            val ids = json.getJSONArray("online")
            val online = buildSet { if (connected) for (i in 0 until ids.length()) add(ids.getString(i)) }
            val peers = saved.peers.map { if (it.id in online) it.copy(online = true) else it }
            publish(peers, warning.ifBlank { if (connected) "" else "正在连接服务器" })
        } catch (_: Exception) {
            publish(saved.peers, "无法读取设备状态")
        }
    }

    private fun signOut() {
        poll?.cancel(false)
        poll = null
        if (handle != 0L) Native.signOut(handle)
        handle = 0L
    }

    fun stop() {
        signOut()
        account?.seed?.fill(0)
        account = null
        loaded = false
        damaged = false
        warning = ""
        publish(emptyList(), "")
    }

    private fun endpoint(request: Connection): String {
        if (request.lan) return ""
        if (request.server.isEmpty()) return account?.server ?: throw ConnectionFailure("请先设置服务器")
        val normalized = ByteArray(256)
        val n = Native.endpoint(request.server.encodeToByteArray(), normalized)
        if (n <= 0) throw ConnectionFailure("请检查服务器地址")
        return normalized.decodeToString(0, n)
    }

    fun open(request: Connection): Opened {
        val server = endpoint(request)
        val saved = account
        val pairing = request.name.isNotEmpty() && !request.lan
        if (pairing && !loaded) throw ConnectionFailure("无法读取已配对设备")
        if (pairing && saved != null && saved.server != server) {
            throw ConnectionFailure("请先移除原服务器的设备，或使用单次连接")
        }
        val roots = exportSystemRoots(context)
        val address = server.encodeToByteArray()
        val invite = request.invite.encodeToByteArray()
        try {
            if (!pairing) {
                return Opened(Native.open(roots, address, invite, request.hardware, !request.lan && request.relay))
            }
            val seed = saved?.seed?.copyOf() ?: ByteArray(32).also(SecureRandom()::nextBytes)
            try {
                val session = Native.pair(roots, seed, address, invite, request.hardware, request.relay)
                return Opened(session, Pairing(seed, server, request.name))
            } catch (error: Throwable) {
                seed.fill(0)
                throw error
            }
        } finally {
            invite.fill(0)
            address.fill(0)
        }
    }

    fun dial(id: String, hardware: Boolean, relay: Boolean): Opened {
        if (handle == 0L || account?.peers?.none { it.id == id } != false) {
            throw ConnectionFailure("设备不可用")
        }
        val session = Native.dial(handle, id.encodeToByteArray(), hardware, relay)
        if (session == 0L) throw ConnectionFailure("设备已离线，请稍后重试")
        return Opened(session)
    }

    private fun replace(next: Account?) {
        try {
            store.save(next)
        } catch (e: Exception) {
            next?.seed?.fill(0)
            throw e
        }
        warning = ""
        account?.seed?.fill(0)
        account = next
        register()
    }

    fun remember(pairing: Pairing, status: JSONObject) {
        try {
            replace(pairing.verified(account, status))
        } catch (_: Exception) {
            warning = "未能保存设备，请检查设备身份和本机存储"
            publish(account?.peers.orEmpty(), warning)
        } finally {
            pairing.seed.fill(0)
        }
    }

    fun forget(id: String) {
        val saved = account ?: return
        val peers = saved.peers.filterNot { it.id == id }
        if (peers.size == saved.peers.size) return
        try {
            replace(if (peers.isEmpty()) null else Account(saved.seed.copyOf(), saved.server, peers))
        } catch (_: Exception) {
            warning = "无法移除设备"
            publish(saved.peers, warning)
        }
    }
}
