package app.irisdesk.mobile

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class DeskTest {
    @Test fun invitationChecksExcludeSecretsFromDiagnostics() {
        val prefix = "iris-lan-v1."
        val secret = "_".repeat(51)
        fun error(code: String, server: String = "") = Connection(code, server, false, false).error()
        assertNull(error(prefix + secret))
        assertNotNull(error(prefix + secret + "x"))
        assertFalse(error("$prefix$secret@")!!.contains(secret))
        val wan = "WAN1-123456789-ABCDEFGH." + "a".repeat(43)
        assertNotNull(error(wan))
        assertNotNull(error(wan, "ws://example.org"))
        assertNotNull(error(wan.substringBefore('.'), "wss://example.org"))
        assertNotNull(error(wan, "wss://user:pw@example.org/"))
        assertNotNull(error(wan, "wss://example.org/?token=private"))
        assertNotNull(error(wan.replace('9', 'A'), "wss://example.org"))
        assertNull(error(wan, "wss://example.org:443/signal"))
    }

    @Test fun authorizationRequiresStreamingAndExplicitControl() {
        fun status(phase: String, control: Boolean) =
            JSONObject().put("phase", phase).put("checkCode", "007381").put("control", control)
        val waiting = DeskState(session = 5).update(status("waiting", true))
        assertEquals("007381", waiting.check)
        assertEquals(Phase.APPROVAL, waiting.phase)
        assertFalse(waiting.control)
        val preparing = waiting.update(status("waiting", true).put("checkCode", ""))
        assertEquals(Phase.CONNECTING, preparing.phase)
        assertEquals("", preparing.check)
        assertFalse(preparing.control)
        val authorized = preparing.update(status("granted", true))
        assertEquals(Phase.WAITING, authorized.phase)
        assertEquals("", authorized.check)
        assertFalse(authorized.control)
        val streaming = authorized.update(status("streaming", false))
        assertFalse(streaming.control)
        val active = streaming.update(status("streaming", true))
        assertTrue(active.control)
        assertEquals(5L, active.session)
        assertEquals(DeskState(), active.update(status("ended", true)))
        val invalid = active.update(status("unknown", true))
        assertEquals(Phase.ERROR, invalid.phase)
        assertFalse(invalid.control)
        assertEquals(0L, invalid.session)
    }

    @Test fun committedTextSplitsOnUnicodeScalarBoundaries() {
        val text = "雪".repeat(85) + "雁🌼\\\"🚀".repeat(40)
        val commands = Commands.committed(text)!!
        assertEquals(Commands.RELEASE, commands.first())
        val chunks = commands.drop(1).map { JSONObject(it).getString("Text") }
        assertEquals("雪".repeat(85), chunks.first())
        assertTrue(chunks.all { it.encodeToByteArray().size in 1..255 })
        assertEquals(text, chunks.joinToString(""))
    }

    @Test fun controlKeysArePairedAndCrLfProducesOneEnter() {
        assertEquals(
            listOf(
                Commands.RELEASE, Commands.key(40, true), Commands.key(40, false),
                Commands.key(43, true), Commands.key(43, false),
                Commands.key(42, true), Commands.key(42, false),
            ),
            Commands.committed("\r\n\t\b"),
        )
    }

    @Test fun malformedOrOversizedInputCannotPartiallySend() {
        assertNull(Commands.committed("ABC\u0000"))
        for (code in listOf(1, 7, 11, 12, 27, 31, 127, 128, 159)) {
            assertNull(Commands.committed("雪" + code.toChar() + "雁"))
        }
        assertNull(Commands.committed("中文\uD83D"))
        assertNull(Commands.committed("a".repeat(16_385)))
        assertNull(Commands.committed("\t".repeat(100)))
        assertEquals(emptyList<String>(), Commands.committed(""))
    }

    @Test fun pointerIsClampedBeforeSerialization() {
        assertEquals("""{"Move":[0,65535]}""", Commands.motion(-1, 99999))
        assertEquals("""{"Button":[10,20,1,true]}""", Commands.button(10, 20, 1, true))
        assertEquals("""{"Wheel":[-32,32]}""", Commands.wheel(-99, 99))
    }
}
