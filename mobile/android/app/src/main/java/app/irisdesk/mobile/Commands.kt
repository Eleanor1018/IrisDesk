package app.irisdesk.mobile

import org.json.JSONObject

/** Matches iris_protocol::Action. Each text payload is measured before JSON escaping. */
internal object Commands {
    const val RELEASE = "\"Release\""

    private fun Int.coord() = coerceIn(0, 65535)
    fun motion(x: Int, y: Int) = """{"Move":[${x.coord()},${y.coord()}]}"""
    fun button(x: Int, y: Int, button: Int, down: Boolean) =
        """{"Button":[${x.coord()},${y.coord()},$button,$down]}"""
    fun wheel(x: Int, y: Int) =
        """{"Wheel":[${x.coerceIn(-32, 32)},${y.coerceIn(-32, 32)}]}"""
    fun key(hid: Int, down: Boolean) = """{"Key":[$hid,$down]}"""

    /** Returns null before enqueueing anything if the text would overload one batch. */
    fun committed(text: String): List<String>? {
        if (text.isEmpty()) return emptyList()
        if (text.length > 16_384) return null
        val commands = mutableListOf(RELEASE)
        val chunk = StringBuilder()
        var size = 0
        fun flush() {
            if (size > 0) {
                commands += """{"Text":${JSONObject.quote(chunk.toString())}}"""
                chunk.clear()
                size = 0
            }
        }

        var index = 0
        while (index < text.length) {
            val code = text.codePointAt(index)
            index += Character.charCount(code)
            val hid = when (code) {
                13 -> {
                    if (text.getOrNull(index) == '\n') index++
                    40
                }
                10 -> 40
                8 -> 42
                9 -> 43
                else -> 0
            }
            if (hid != 0) {
                flush()
                commands += key(hid, true)
                commands += key(hid, false)
            } else {
                if (Character.isISOControl(code) || code in 0xd800..0xdfff) return null
                val bytes = when {
                    code < 0x80 -> 1
                    code < 0x800 -> 2
                    code < 0x10000 -> 3
                    else -> 4
                }
                if (size + bytes > 255) flush()
                chunk.appendCodePoint(code)
                size += bytes
            }
            if (commands.size > 128) return null
        }
        flush()
        return commands
    }
}
