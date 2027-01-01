package dev.cranpose.gradle

import java.io.ByteArrayOutputStream
import java.io.File
import java.io.OutputStream

/**
 * The tables a stack is unwound with, in one build of a release library.
 *
 * A library whose panics abort links without them, the prebuilt standard
 * library's included, which a codegen flag on the final crate cannot reach.
 * C++ code that an exception passes reads them, and names
 * [PERSONALITY]: a library with such code keeps them.
 */
internal class UnwindTables(
    private val discardScript: File,
    /** Exists once a build found C++ code that needs the tables. */
    private val needed: File,
    private val abortsOnPanic: Boolean,
) {
    /** Whether the next link leaves the tables out. */
    val discarded: Boolean
        get() = abortsOnPanic && !needed.exists()

    /** What the next link gets for its tables. */
    fun linkArguments(): List<String> {
        if (!discarded) {
            return emptyList()
        }
        discardScript.writeText(DISCARD)
        return listOf("-Wl,--no-eh-frame-hdr", "-T${discardScript.absolutePath}")
    }

    /**
     * Whether a link without the tables has to run again with them: the linker
     * refused it, as it does for a static C++ runtime, or one of [libraries]
     * imports the C++ runtime's reader of the tables.
     */
    fun wereNeeded(linkerOutput: String, libraries: List<File>): Boolean {
        val found = linkerOutput.contains(REFUSAL) ||
            libraries.any { it.readText(Charsets.ISO_8859_1).contains(PERSONALITY) }
        if (found) {
            needed.createNewFile()
        }
        return found
    }

    private companion object {
        const val PERSONALITY = "__gxx_personality_v0"
        const val REFUSAL = "C++ code of this library needs its unwind tables"

        /** `INSERT` keeps the linker's default layout. */
        const val DISCARD = """SECTIONS {
  /DISCARD/ : {
    *(.eh_frame) *(.gcc_except_table .gcc_except_table.*)
    *(.ARM.exidx .ARM.exidx.*) *(.ARM.extab .ARM.extab.*)
  }
} INSERT AFTER .text;
ASSERT(!DEFINED($PERSONALITY), "$REFUSAL")
"""
    }
}

/**
 * Whether a panic in Cargo's [profile] ends the process. [settings] are the
 * texts that may say so, the one Cargo prefers first: its configuration files,
 * then the workspace's manifest. A panic unwinds where none does.
 */
internal fun panicAborts(profile: String, settings: List<String>, environment: (String) -> String?): Boolean {
    val values = settings.map(::tomlStrings)
    var name: String? = profile
    while (name != null) {
        val variable = "CARGO_PROFILE_${name.uppercase().replace('-', '_')}_PANIC"
        val panic = environment(variable) ?: values.firstNotNullOfOrNull { it["profile.$name.panic"] }
        if (panic != null) {
            return panic == "abort"
        }
        name = values.firstNotNullOfOrNull { it["profile.$name.inherits"] }?.takeIf { it != name }
    }
    return false
}

/** The string values of a TOML file's tables by their dotted names. */
private fun tomlStrings(text: String): Map<String, String> {
    val values = HashMap<String, String>()
    var table = ""
    for (line in text.lineSequence()) {
        val header = TABLE.matchEntire(line)
        val entry = ENTRY.matchEntire(line)
        if (header != null) {
            table = header.groupValues[1].filterNot { it.isWhitespace() || it in "\"'" } + "."
        } else if (entry != null) {
            val key = entry.groupValues[1].filterNot { it.isWhitespace() || it in "\"'" }
            values[table + key] = entry.groupValues[2]
        }
    }
    return values
}

private val TABLE = Regex("""\s*\[([^\[\]]+)]\s*(?:#.*)?""")
private val ENTRY = Regex("""\s*([\w.\-"' ]+?)\s*=\s*["']([^"']*)["']\s*(?:#.*)?""")

/** Keeps what it passes on. */
internal class Overheard(private val onward: OutputStream) : OutputStream() {
    private val heard = ByteArrayOutputStream()

    override fun write(byte: Int) {
        heard.write(byte)
        onward.write(byte)
    }

    override fun write(bytes: ByteArray, offset: Int, length: Int) {
        heard.write(bytes, offset, length)
        onward.write(bytes, offset, length)
    }

    override fun flush() = onward.flush()

    override fun toString(): String = heard.toString(Charsets.UTF_8)
}
