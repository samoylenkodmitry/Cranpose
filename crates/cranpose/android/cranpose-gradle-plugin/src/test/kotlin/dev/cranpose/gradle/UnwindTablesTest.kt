package dev.cranpose.gradle

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File

class UnwindTablesTest {
    @get:Rule
    val files = TemporaryFolder()

    private fun aborts(
        profile: String,
        vararg settings: String,
        environment: Map<String, String> = emptyMap(),
    ) = panicAborts(profile, settings.toList(), environment::get)

    @Test
    fun aPanicUnwindsUnlessTheProfileSaysOtherwise() {
        assertFalse(aborts("release", "[package]\nname = \"app\"\n"))
        assertFalse(aborts("release", "[profile.dev]\npanic = \"abort\"\n"))
        assertFalse(aborts("release", "[profile.release]\n# panic = \"abort\"\nopt-level = 3\n"))
        assertTrue(aborts("release", "[profile.release] # shipped\nopt-level = 3\npanic = 'abort' # small\n"))
        assertTrue(aborts("release", "[profile]\nrelease.panic = \"abort\"\n"))
    }

    @Test
    fun aProfileTakesThePanicOfTheOneItInherits() {
        val manifest = """
            [profile.release]
            panic = "abort"
            [profile."small"]
            inherits = "release"
            [profile.caught]
            inherits = "release"
            panic = "unwind"
        """
        assertTrue(aborts("small", manifest))
        assertFalse(aborts("caught", manifest))
    }

    @Test
    fun cargoPrefersTheEnvironmentAndItsConfigurationToTheManifest() {
        val manifest = "[profile.release]\npanic = \"abort\"\n"
        val configuration = "[profile.release]\npanic = \"unwind\"\n"
        assertFalse(aborts("release", configuration, manifest))
        assertFalse(
            aborts("release", manifest, environment = mapOf("CARGO_PROFILE_RELEASE_PANIC" to "unwind"))
        )
    }

    @Test
    fun aLibraryWithCppExceptionsGetsItsTablesBackInEveryLaterBuild() {
        val marker = File(files.root, "needed")
        fun tables() = UnwindTables(File(files.root, "discard.ld"), marker, abortsOnPanic = true)
        val library = files.newFile("libapp.so")
        library.writeBytes(byteArrayOf(0x7f, -1, 0) + "memcpy".toByteArray())
        assertFalse(tables().wereNeeded("warning: unused variable", listOf(library)))
        assertTrue(tables().linkArguments().isNotEmpty())
        library.appendBytes(byteArrayOf(0) + "__gxx_personality_v0".toByteArray() + 0)
        assertTrue(tables().wereNeeded("", listOf(library)))
        assertEquals(emptyList<String>(), tables().linkArguments())
    }
}
