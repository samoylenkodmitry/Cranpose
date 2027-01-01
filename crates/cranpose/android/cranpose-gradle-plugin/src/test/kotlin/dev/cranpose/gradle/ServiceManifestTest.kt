package dev.cranpose.gradle

import org.gradle.testfixtures.ProjectBuilder
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.w3c.dom.Document
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory
import javax.xml.xpath.XPathFactory

class ServiceManifestTest {
    @get:Rule
    val files = TemporaryFolder()

    private fun assemble(services: List<String>, queries: String = ""): Document {
        val project = ProjectBuilder.builder().withProjectDir(files.root).build()
        val task = project.tasks.create("checkManifest", CranposeManifestCheck::class.java)
        val merged = files.newFile("merged.xml")
        merged.writeText(
            """<manifest xmlns:android="http://schemas.android.com/apk/res/android">
               $queries<application/>
            </manifest>"""
        )
        val rust = files.newFile("capabilities.json")
        val entries = services.joinToString(",") { """{"name":"$it"}""" }
        rust.writeText("""{"services":[$entries]}""")
        val output = File(files.root, "packaged.xml")
        task.mergedManifest.set(merged)
        task.updatedManifest.set(output)
        task.declaration.from(rust)
        task.serviceManifests.set(
            mapOf(
                "speech-recognition" to File("../manifests/speech-recognition.xml").absolutePath,
                "call-ui" to File("../manifests/call-ui.xml").absolutePath,
            )
        )
        task.run()
        return DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(output)
    }

    private fun Document.count(path: String): Int =
        XPathFactory.newInstance().newXPath().evaluate("count($path)", this).toInt()

    @Test
    fun speechAndCallingContributeBothVisibilityAndComponents() {
        val manifest = assemble(listOf("speech-recognition", "call-ui"))
        assertEquals(1, manifest.count("/manifest/queries/intent/action[@*='android.speech.RecognitionService']"))
        assertEquals(1, manifest.count("/manifest/application/service[@*='dev.cranpose.android.CranposeCallConnectionService']"))
        assertEquals(0, manifest.count("/manifest/application/queries"))
    }

    @Test
    fun existingEntriesSurviveAndEquivalentIntentsAppearOnce() {
        val manifest = assemble(
            listOf("speech-recognition"),
            """<queries>
                 <package android:name="org.example.viewer"/>
                 <intent><action android:name="android.speech.RecognitionService"/></intent>
               </queries>"""
        )
        assertEquals(1, manifest.count("/manifest/queries"))
        assertEquals(1, manifest.count("/manifest/queries/intent"))
        assertEquals(1, manifest.count("/manifest/queries/package[@*='org.example.viewer']"))
    }

    @Test
    fun aRestrictedIntentDoesNotReplaceTheServiceQuery() {
        val manifest = assemble(
            listOf("speech-recognition"),
            """<queries><intent>
                 <action android:name="android.speech.RecognitionService"/>
                 <category android:name="org.example.category"/>
               </intent></queries>"""
        )
        assertEquals(1, manifest.count("/manifest/queries"))
        assertEquals(1, manifest.count("/manifest/queries/intent[not(category)]/action"))
        assertEquals(1, manifest.count("/manifest/queries/intent/category"))
    }

    @Test
    fun omittingSpeechDoesNotExpandPackageVisibility() {
        assertEquals(0, assemble(listOf("call-ui")).count("/manifest/queries"))
    }
}
