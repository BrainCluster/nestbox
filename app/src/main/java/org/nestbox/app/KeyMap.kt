package org.nestbox.app

/**
 * The phone's key codes as the guest's keyboard keys (card X3,
 * docs/specs/clipboard-keyboard.md): Android key codes to the Linux key
 * codes that the guest's `Generic.kl` maps back to the same Android key
 * codes. Going through the Android key code, not the phone's scan code,
 * works for every source: USB and Bluetooth keyboards, `input keyevent`,
 * and the phone's own buttons. Pure: unit-tested on the build machine.
 * The Rust twin of [forChar] is `nb_abi::devipc::input::key_for_char`.
 */
object KeyMap {
    const val KEY_LEFTSHIFT = 42

    private val keys: Map<Int, Int> = buildMap {
        // KEYCODE_A (29) to KEYCODE_Z (54).
        val letters = intArrayOf(
            30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22,
            47, 17, 45, 21, 44,
        )
        for (i in letters.indices) put(29 + i, letters[i])
        // KEYCODE_0 (7) to KEYCODE_9 (16).
        val digits = intArrayOf(11, 2, 3, 4, 5, 6, 7, 8, 9, 10)
        for (i in digits.indices) put(7 + i, digits[i])
        // KEYCODE_F1 (131) to KEYCODE_F10 (140), F11, F12.
        for (i in 0 until 10) put(131 + i, 59 + i)
        put(141, 87)
        put(142, 88)
        putAll(
            mapOf(
                4 to 158, // BACK
                3 to 172, // HOME
                187 to 580, // APP_SWITCH
                82 to 139, // MENU
                24 to 115, // VOLUME_UP
                25 to 114, // VOLUME_DOWN
                19 to 103, // DPAD_UP
                20 to 108, // DPAD_DOWN
                21 to 105, // DPAD_LEFT
                22 to 106, // DPAD_RIGHT
                23 to 28, // DPAD_CENTER: Enter
                55 to 51, // COMMA
                56 to 52, // PERIOD
                57 to 56, // ALT_LEFT
                58 to 100, // ALT_RIGHT
                59 to 42, // SHIFT_LEFT
                60 to 54, // SHIFT_RIGHT
                61 to 15, // TAB
                62 to 57, // SPACE
                66 to 28, // ENTER
                67 to 14, // DEL (Backspace)
                68 to 41, // GRAVE
                69 to 12, // MINUS
                70 to 13, // EQUALS
                71 to 26, // LEFT_BRACKET
                72 to 27, // RIGHT_BRACKET
                73 to 43, // BACKSLASH
                74 to 39, // SEMICOLON
                75 to 40, // APOSTROPHE
                76 to 53, // SLASH
                92 to 104, // PAGE_UP
                93 to 109, // PAGE_DOWN
                111 to 1, // ESCAPE
                112 to 111, // FORWARD_DEL
                113 to 29, // CTRL_LEFT
                114 to 97, // CTRL_RIGHT
                115 to 58, // CAPS_LOCK
                116 to 70, // SCROLL_LOCK
                117 to 125, // META_LEFT
                118 to 126, // META_RIGHT
                120 to 99, // SYSRQ
                122 to 102, // MOVE_HOME
                123 to 107, // MOVE_END
                124 to 110, // INSERT
                143 to 69, // NUM_LOCK
            ),
        )
    }

    /** The Linux key for an Android key code, or null if the guest has none. */
    fun forKeyCode(keyCode: Int): Int? = keys[keyCode]

    /**
     * The Linux key and whether Shift is needed to type [c] on a US
     * keyboard, for characters that come without a key of their own (`@`
     * from a virtual keyboard, text from an IME), or null.
     */
    fun forChar(c: Char): Pair<Int, Boolean>? {
        if (c in 'a'..'z') return keys[29 + (c - 'a')]!! to false
        if (c in 'A'..'Z') return keys[29 + (c - 'A')]!! to true
        if (c in '0'..'9') return keys[7 + (c - '0')]!! to false
        return when (c) {
            ' ' -> 57 to false
            '\n' -> 28 to false
            '\t' -> 15 to false
            '-' -> 12 to false
            '_' -> 12 to true
            '=' -> 13 to false
            '+' -> 13 to true
            '[' -> 26 to false
            '{' -> 26 to true
            ']' -> 27 to false
            '}' -> 27 to true
            ';' -> 39 to false
            ':' -> 39 to true
            '\'' -> 40 to false
            '"' -> 40 to true
            '`' -> 41 to false
            '~' -> 41 to true
            '\\' -> 43 to false
            '|' -> 43 to true
            ',' -> 51 to false
            '<' -> 51 to true
            '.' -> 52 to false
            '>' -> 52 to true
            '/' -> 53 to false
            '?' -> 53 to true
            '!' -> 2 to true
            '@' -> 3 to true
            '#' -> 4 to true
            '$' -> 5 to true
            '%' -> 6 to true
            '^' -> 7 to true
            '&' -> 8 to true
            '*' -> 9 to true
            '(' -> 10 to true
            ')' -> 11 to true
            else -> null
        }
    }
}
