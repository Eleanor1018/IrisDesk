package app.irisdesk.mobile

import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.IOException
import java.security.InvalidKeyException
import javax.crypto.AEADBadTagException

class PairingTest {
    private val server = "wss://one.test:443/private"
    private val seed = ByteArray(32) { it.toByte() }
    private val peer = "a".repeat(64)
    private val code = "WAN1-123456789-ABCDEFGH." + "b".repeat(43)
    private val lan = "iris-lan-v1." + "_".repeat(51)

    private fun status(phase: String, id: String = peer) = JSONObject()
        .put("phase", phase).put("peerId", id).put("control", true)

    @Test fun namedPairingIsOnlyAvailableForWanAndDoesNotAcceptSecretsAsNames() {
        assertNull(Connection(lan, "", true, false).error())
        assertNotNull(Connection(lan, "", true, false, "Mac").error())
        val named = Connection(code, "", true, false, "Mac")
        assertNotNull(named.error())
        assertNull(named.error(hasServer = true))
        assertFalse(Connection.validName("Mac $code"))
        assertFalse(Connection.validName(lan))
        assertFalse(Connection.validServer("$server/$code"))
        assertFalse(Connection.validName("Mac\n电脑"))
        assertFalse(Connection.validName("Mac\uD83D"))
        assertTrue(Connection.validName("雪".repeat(21) + "A"))
        assertFalse(Connection.validName("雪".repeat(22)))
    }

    @Test fun onlyAVerifiedStreamingPeerCanBeAddedToTheBoundAccount() {
        val pairing = Pairing(seed, server, "Mac")
        for (phase in listOf("waiting", "granted", "error", "ended")) {
            assertThrows(IllegalArgumentException::class.java) {
                pairing.verified(null, status(phase))
            }
        }
        for (invalid in listOf("", peer.drop(1), peer.uppercase(), peer + "," + peer)) {
            assertThrows(IllegalArgumentException::class.java) {
                pairing.verified(null, status("streaming", invalid))
            }
        }
        val active = status("streaming")
        val account = pairing.verified(null, active)
        assertThrows(IllegalArgumentException::class.java) {
            Pairing(seed, "wss://other.test:443", "Mac").verified(account, active)
        }
        assertThrows(IllegalArgumentException::class.java) {
            Pairing(ByteArray(32), server, "Mac").verified(account, active)
        }
        val renamed = Pairing(seed, server, "工作站").verified(account, active)
        assertEquals(listOf(SavedComputer(peer, "工作站")), renamed.peers)
    }

    @Test fun savedRosterDoesNotPersistConnectionStateAndEnforcesDirectoryLimit() {
        val online = Account(seed, server, listOf(SavedComputer(peer, "书房", true)))
        val bytes = online.encode()
        val restored = Account.decode(bytes)
        bytes.fill(0)
        assertArrayEquals(seed, restored.seed)
        assertEquals(server, restored.server)
        assertEquals(listOf(SavedComputer(peer, "书房")), restored.peers)
        val full = Account(seed, server, List(128) {
            SavedComputer(it.toString(16).padStart(64, '0'), "桌面 $it")
        })
        val pair = Pairing(seed, server, "Mac")
        assertThrows(IllegalArgumentException::class.java) {
            pair.verified(full, status("streaming"))
        }
        assertEquals(128, pair.verified(full, status("streaming", full.peers[0].id)).peers.size)
    }

    @Test fun rosterSnapshotsNeverRestoreSessionAuthority() {
        val connected = DeskState(
            phase = Phase.STREAMING, session = (42L shl 32) or 1L, control = true,
            computers = listOf(SavedComputer(peer, "家", true)), hasServer = true,
        )
        val idle = DeskState().withDirectory(connected)
        assertEquals(connected.computers, idle.computers)
        assertTrue(idle.hasServer)
        assertEquals(Phase.IDLE, idle.phase)
        assertFalse(idle.control)
        assertFalse(idle.sameCall(connected.session))
        assertFalse(idle.acceptsInput(connected.session))
    }

    @Test fun aNewRoundDropsTheOldSurfaceAndWaitsForFreshPermission() {
        val active = DeskState(Phase.STREAMING, session = (42L shl 32) or 1L, width = 800, height = 600, control = true)
        val retry = active.update(status("connecting").put("epoch", 2))
        assertEquals(42L, retry.session ushr 32)
        assertFalse(retry.session == active.session)
        assertTrue(retry.sameCall(active.session))
        assertFalse(retry.sameCall((43L shl 32) or 1L))
        assertEquals(0, retry.width)
        assertEquals(0, retry.height)
        assertFalse(retry.control)
        assertThrows(IllegalArgumentException::class.java) {
            retry.update(status("streaming").put("epoch", 1))
        }
        assertFalse(retry.update(status("granted").put("epoch", 2)).control)
        val restored = retry.update(status("streaming").put("epoch", 2))
        assertTrue(restored.acceptsInput(restored.session))
        assertFalse(restored.acceptsInput(active.session))
        assertFalse(restored.copy(control = false).acceptsInput(restored.session))
        assertFalse(restored.copy(phase = Phase.WAITING).acceptsInput(restored.session))
    }

    @Test fun temporaryFailuresNeverOfferResetOrDeleteData() {
        var deleted = false
        for (error in listOf(IOException(), InvalidKeyException(), IllegalStateException())) {
            assertFalse(permanentFailure(error))
            assertThrows(error.javaClass) {
                loadPairing({ throw error }, { deleted = true }) { true }
            }
        }
        assertFalse(deleted)
        assertFalse(DeskState(directoryMessage = "暂时无法读取").canResetPairing)
    }

    @Test fun verifiedDamageStillRequiresFreshConfirmationWhileIdle() {
        val home = DeskState(pairingDamaged = true)
        assertTrue(home.canResetPairing)
        assertFalse(home.copy(computers = listOf(SavedComputer(peer, "电脑"))).canResetPairing)
        Phase.entries.filterNot { it == Phase.IDLE }.forEach {
            assertFalse(DeskState(phase = it).withDirectory(home).canResetPairing)
        }
        var deleted = false
        val erase = { deleted = true }
        val corrupt = { throw AEADBadTagException() }
        assertThrows(PairingDamaged::class.java) { loadPairing(corrupt, erase) }
        var visible = true
        assertThrows(PairingDamaged::class.java) {
            loadPairing({ visible = false; corrupt() }, erase) { visible && home.canResetPairing }
        }
        assertFalse(deleted)
        assertNull(loadPairing(corrupt, erase) { true })
        assertTrue(deleted)
    }

    @Test fun resetRechecksBeforeErasingAndNeverClaimsAFailedDeleteSucceeded() {
        val restored = Account(seed, server, listOf(SavedComputer(peer, "电脑")))
        assertEquals(restored, loadPairing({ restored }, { error("must keep recovered profile") }) { true })
        assertNull(loadPairing({ null }, { error("already removed") }) { true })
        assertThrows(IOException::class.java) {
            loadPairing({ throw PairingDamaged() }, { throw IOException() }) { true }
        }
        assertTrue(permanentFailure(InvalidKeyException(AEADBadTagException())))
    }
}
