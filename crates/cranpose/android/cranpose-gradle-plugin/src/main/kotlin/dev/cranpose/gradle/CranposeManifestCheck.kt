package dev.cranpose.gradle

import groovy.json.JsonSlurper
import org.gradle.api.DefaultTask
import org.gradle.api.GradleException
import org.gradle.api.file.ConfigurableFileCollection
import org.gradle.api.file.RegularFileProperty
import org.gradle.api.provider.MapProperty
import org.gradle.api.provider.SetProperty
import org.gradle.api.tasks.Input
import org.gradle.api.tasks.InputFile
import org.gradle.api.tasks.InputFiles
import org.gradle.api.tasks.OutputFile
import org.gradle.api.tasks.TaskAction
import org.w3c.dom.Element
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory
import javax.xml.transform.OutputKeys
import javax.xml.transform.TransformerFactory
import javax.xml.transform.dom.DOMSource
import javax.xml.transform.stream.StreamResult

private const val ANDROID_NAMESPACE = "http://schemas.android.com/apk/res/android"

/**
 * The hardware features Android's packaging tools demand on behalf of a
 * permission, unless the manifest names the feature itself.
 *
 * A permission here costs the application every device without that hardware:
 * `android.permission.CAMERA` alone takes it off every machine with no camera,
 * Play reports the loss only when the release is already prepared, and users
 * on those devices stop getting updates. Naming the feature with
 * `android:required="false"` is what stops it, which is what
 * [CranposeManifestCheck] writes for each one.
 */
internal val FEATURES_BEHIND_PERMISSIONS: Map<String, List<String>> = mapOf(
    "android.permission.CAMERA" to listOf("android.hardware.camera"),
    "android.permission.RECORD_AUDIO" to listOf("android.hardware.microphone"),
    "android.permission.NFC" to listOf("android.hardware.nfc"),
    "android.permission.BLUETOOTH" to listOf("android.hardware.bluetooth"),
    "android.permission.BLUETOOTH_ADMIN" to listOf("android.hardware.bluetooth"),
    "android.permission.ACCESS_FINE_LOCATION" to
        listOf("android.hardware.location.gps", "android.hardware.location"),
    "android.permission.ACCESS_COARSE_LOCATION" to
        listOf("android.hardware.location.network", "android.hardware.location"),
    "android.permission.ACCESS_LOCATION_EXTRA_COMMANDS" to listOf("android.hardware.location"),
    "android.permission.INSTALL_LOCATION_PROVIDER" to listOf("android.hardware.location"),
    "android.permission.ACCESS_WIFI_STATE" to listOf("android.hardware.wifi"),
    "android.permission.CHANGE_WIFI_STATE" to listOf("android.hardware.wifi"),
    "android.permission.CHANGE_WIFI_MULTICAST_STATE" to listOf("android.hardware.wifi"),
    "android.permission.CALL_PHONE" to listOf("android.hardware.telephony"),
    "android.permission.CALL_PRIVILEGED" to listOf("android.hardware.telephony"),
    "android.permission.MODIFY_PHONE_STATE" to listOf("android.hardware.telephony"),
    "android.permission.PROCESS_OUTGOING_CALLS" to listOf("android.hardware.telephony"),
    "android.permission.READ_SMS" to listOf("android.hardware.telephony"),
    "android.permission.RECEIVE_SMS" to listOf("android.hardware.telephony"),
    "android.permission.RECEIVE_MMS" to listOf("android.hardware.telephony"),
    "android.permission.RECEIVE_WAP_PUSH" to listOf("android.hardware.telephony"),
    "android.permission.SEND_SMS" to listOf("android.hardware.telephony"),
    "android.permission.WRITE_APN_SETTINGS" to listOf("android.hardware.telephony"),
    "android.permission.WRITE_SMS" to listOf("android.hardware.telephony"),
)

/**
 * One feature declaration as the merged manifest holds it.
 */
internal data class FeatureLine(val name: String, val required: Boolean)

/**
 * What an application's build script declared in Rust: its services, the
 * permissions they need, and the hardware it cannot run without.
 */
internal data class RustDeclaration(
    val services: List<String>,
    val permissions: List<String>,
    val demands: List<String>,
    /** Features the declared services name, which the manifest carries as not required. */
    val features: List<String> = emptyList(),
    val opens: List<String>,
    /** The URL schemes of the links that open the application. */
    val links: List<String> = emptyList(),
    /**
     * Permissions a newer Android release replaced, each with the last API
     * level that still needs it: written with `android:maxSdkVersion`, so a
     * newer device is never asked for them.
     */
    val permissionsUpTo: List<Pair<String, Int>> = emptyList(),
)

/**
 * What the application declared in Rust, or nothing when it has not.
 */
internal fun readRustDeclaration(declaration: ConfigurableFileCollection): RustDeclaration {
    val declarations = declaration.files.filter { it.isFile }.sortedBy { it.name }.map { file ->
        JsonSlurper().parse(file) as? Map<*, *>
            ?: throw GradleException("${file.path} is not the declaration cranpose wrote")
    }
    return RustDeclaration(
        services = declarations.flatMap { parsed ->
            (parsed["services"] as? List<*>).orEmpty().mapNotNull { entry ->
                (entry as? Map<*, *>)?.get("name")?.toString()
            }
        }.distinct(),
        permissions = declarations.flatMap { names(it["permissions"]) }.distinct(),
        demands = declarations.flatMap { names(it["demands"]) }.distinct(),
        features = declarations.flatMap { names(it["features"]) }.distinct(),
        opens = declarations.flatMap { names(it["opens"]) }.distinct(),
        links = declarations.flatMap { names(it["links"]) }.distinct(),
        permissionsUpTo = declarations.flatMap { parsed ->
            (parsed["permissionsUpTo"] as? List<*>).orEmpty().mapNotNull { entry ->
                val fields = entry as? Map<*, *> ?: return@mapNotNull null
                val name = fields["name"]?.toString() ?: return@mapNotNull null
                val level = (fields["maxSdk"] as? Number)?.toInt() ?: return@mapNotNull null
                name to level
            }
        }.distinctBy { it.first },
    )
}

private fun names(value: Any?): List<String> =
    (value as? List<*>).orEmpty().map { entry -> entry.toString() }

/** The activity every Cranpose application runs in, as the base manifest declares it. */
private const val CRANPOSE_ACTIVITY = "dev.cranpose.android.CranposeActivity"

/**
 * What the merged manifest says about features, and what should be done to it.
 *
 * [missing] are the features nothing declares yet: the ones a permission
 * carries, each written as `required="false"` unless the application asked for
 * it, and the hardware the application's own declaration demands, written as
 * `required="true"`.
 * [unwanted] are the features that stay required although the application
 * never named them, which is the regression this task refuses to ship.
 */
internal data class FeaturePlan(
    val missing: List<FeatureLine>,
    val unwanted: List<String>,
    val reasons: Map<String, String>,
)

/**
 * Works out which feature declarations the merged manifest needs.
 *
 * Kept apart from the file reads and writes so the rules can be read, and
 * tested, on their own.
 */
internal fun planFeatures(
    permissions: List<String>,
    declared: List<FeatureLine>,
    wanted: Set<String>,
    demanded: Set<String> = emptySet(),
    optional: Set<String> = emptySet(),
): FeaturePlan {
    val reasons = mutableMapOf<String, String>()
    for (permission in permissions) {
        for (feature in FEATURES_BEHIND_PERMISSIONS[permission].orEmpty()) {
            reasons.putIfAbsent(feature, permission)
        }
    }

    val names = declared.map(FeatureLine::name).toSet()
    val missing = (reasons.keys + demanded + optional)
        .filterNot(names::contains)
        .sorted()
        .map { name -> FeatureLine(name, wanted.contains(name)) }

    val unwanted = declared
        .filter { line -> line.required && !wanted.contains(line.name) }
        .map(FeatureLine::name)
        .sorted()

    return FeaturePlan(missing = missing, unwanted = unwanted, reasons = reasons)
}

/**
 * The message a build fails with when a service's permission is not declared.
 *
 * [missing] maps each permission to the service that needs it.
 */
internal fun missingPermissionText(missing: Map<String, String>): String {
    val named = missing.keys.sorted()
    val lines = named.joinToString("\n") { permission ->
        "  $permission (the ${missing.getValue(permission)} service)"
    }
    val manifest = named.joinToString("\n") { permission ->
        "  <uses-permission android:name=\"$permission\" />"
    }
    return "Services this application uses need permissions it does not declare:\n" +
        lines +
        "\n\nCranpose declares no permission of its own: a permission is a line in the " +
        "store listing and a question to the person holding the phone, so it belongs " +
        "in this application's own AndroidManifest.xml.\n\n" +
        manifest +
        "\n\nOr drop the service from cranpose { services } if the application does not " +
        "use it."
}

/**
 * The message a build fails with when a feature nobody asked for is required.
 */
internal fun refusalText(unwanted: List<String>, reasons: Map<String, String>): String {
    val lines = unwanted.joinToString("\n") { name ->
        val permission = reasons[name]
        if (permission == null) {
            "  $name (declared android:required=\"true\" in a manifest)"
        } else {
            "  $name (comes with $permission)"
        }
    }
    return "This build requires hardware features the application never asked for:\n" +
        lines +
        "\n\nEvery such feature takes the application off every device without that " +
        "hardware, and off Play for users who already have it installed. Name the ones " +
        "that are genuinely needed:\n\n" +
        "cranpose {\n" +
        unwanted.joinToString("\n") { name -> "    requiredFeatures.add(\"$name\")" } +
        "\n}\n\n" +
        "or declare them android:required=\"false\" in the manifest that asks for them."
}

/**
 * Refuses a build whose manifest does not say what the application does.
 *
 * Two rules. A service the application uses needs its permissions declared in
 * the application's own manifest, because Cranpose declares none. A hardware
 * feature a permission carries stays optional unless
 * `cranpose { requiredFeatures }` names it, and the missing declarations are
 * written here.
 *
 * The task transforms the merged manifest, so it sees everything: the
 * framework's contributions, the application's own manifest, and any library's.
 */
abstract class CranposeManifestCheck : DefaultTask() {

    /** The merged manifest AGP produced. */
    @get:InputFile
    abstract val mergedManifest: RegularFileProperty

    /** The merged manifest with the feature declarations added. */
    @get:OutputFile
    abstract val updatedManifest: RegularFileProperty

    /** The features named by `cranpose { requiredFeatures }`. */
    @get:Input
    abstract val requiredFeatures: SetProperty<String>

    /** Each permission the application's services need, and the service that needs it. */
    @get:Input
    abstract val servicePermissions: MapProperty<String, String>

    /**
     * What the application's build script declared, as
     * `cranpose_capabilities::Declaration::emit` wrote it.
     *
     * Empty until an application declares its capabilities in Rust; the build
     * then reads its services and hardware from there instead of from the
     * Gradle block, and writes the permissions into the manifest itself.
     */
    @get:InputFiles
    abstract val declaration: ConfigurableFileCollection

    /** The manifest each declared service's components come from, by service name. */
    @get:Input
    abstract val serviceManifests: MapProperty<String, String>

    /** The contents of those manifests. */
    @get:InputFiles
    abstract val serviceManifestFiles: ConfigurableFileCollection

    private fun namedPermissions(document: org.w3c.dom.Document): List<String> =
        document.getElementsByTagName("uses-permission")
            .let { nodes -> (0 until nodes.length).mapNotNull { at -> nodes.item(at) as? Element } }
            .mapNotNull { element ->
                element.getAttributeNS(ANDROID_NAMESPACE, "name").takeIf(String::isNotEmpty)
            }

    /**
     * Offers the application for the files it opens: one filter for a share
     * sent to it and one for "Open with", each naming every declared type,
     * so the platform lists the application for those files and the activity
     * receives them.
     */
    private fun offerOpening(document: org.w3c.dom.Document, opens: List<String>) {
        if (opens.isEmpty()) {
            return
        }
        val activity = cranposeActivity(document, opens)
        val filters = listOf(
            listOf("android.intent.action.SEND", "android.intent.action.SEND_MULTIPLE"),
            listOf("android.intent.action.VIEW"),
        )
        for (actions in filters) {
            val filter = document.createElement("intent-filter")
            for (action in actions) {
                filter.appendChild(document.createElement("action").apply {
                    setAttributeNS(ANDROID_NAMESPACE, "android:name", action)
                })
            }
            filter.appendChild(document.createElement("category").apply {
                setAttributeNS(ANDROID_NAMESPACE, "android:name", "android.intent.category.DEFAULT")
            })
            for (type in opens) {
                filter.appendChild(document.createElement("data").apply {
                    setAttributeNS(ANDROID_NAMESPACE, "android:mimeType", type)
                })
            }
            activity.appendChild(filter)
        }
        logger.lifecycle(
            "cranpose: offered for ${opens.joinToString(", ")} from this application's own declaration"
        )
    }

    /**
     * Opens the application for links in its URL schemes, from a browser too:
     * one VIEW filter naming every declared scheme.
     */
    private fun offerLinks(document: org.w3c.dom.Document, links: List<String>) {
        if (links.isEmpty()) {
            return
        }
        val filter = document.createElement("intent-filter")
        filter.appendChild(document.createElement("action").apply {
            setAttributeNS(ANDROID_NAMESPACE, "android:name", "android.intent.action.VIEW")
        })
        for (category in listOf("DEFAULT", "BROWSABLE")) {
            filter.appendChild(document.createElement("category").apply {
                setAttributeNS(ANDROID_NAMESPACE, "android:name", "android.intent.category.$category")
            })
        }
        for (scheme in links) {
            filter.appendChild(document.createElement("data").apply {
                setAttributeNS(ANDROID_NAMESPACE, "android:scheme", scheme)
            })
        }
        cranposeActivity(document, links).appendChild(filter)
        logger.lifecycle(
            "cranpose: opened for links in ${links.joinToString(", ")} from this application's own declaration"
        )
    }

    /** The activity of the merged manifest that the `offered` filters go to. */
    private fun cranposeActivity(document: org.w3c.dom.Document, offered: List<String>): Element =
        document.getElementsByTagName("activity")
            .let { nodes -> (0 until nodes.length).mapNotNull { at -> nodes.item(at) as? Element } }
            .firstOrNull { element ->
                element.getAttributeNS(ANDROID_NAMESPACE, "name") == CRANPOSE_ACTIVITY
            }
            ?: throw GradleException(
                "the merged manifest has no $CRANPOSE_ACTIVITY to offer for ${offered.joinToString()}"
            )

    private fun declarePictureInPicture(document: org.w3c.dom.Document, services: List<String>) {
        if ("picture-in-picture" !in services) {
            return
        }
        cranposeActivity(document, listOf("picture-in-picture")).apply {
            setAttributeNS(ANDROID_NAMESPACE, "android:supportsPictureInPicture", "true")
            setAttributeNS(ANDROID_NAMESPACE, "android:resizeableActivity", "true")
        }
        logger.lifecycle(
            "cranpose: Picture-in-Picture enabled on $CRANPOSE_ACTIVITY from this " +
                "application's own declaration"
        )
    }

    private fun declareReceivers(document: org.w3c.dom.Document, services: List<String>) {
        val receivers = services.flatMap { service ->
            DECLARED_SERVICES[service]?.receivers.orEmpty()
        }
        if (receivers.isEmpty()) {
            return
        }
        val application = document.getElementsByTagName("application").item(0) as? Element
            ?: throw GradleException(
                "the merged manifest has no application to declare ${receivers.joinToString()} in"
            )
        for (name in receivers) {
            application.appendChild(document.createElement("receiver").apply {
                setAttributeNS(ANDROID_NAMESPACE, "android:name", name)
                setAttributeNS(ANDROID_NAMESPACE, "android:exported", "false")
            })
        }
        logger.lifecycle(
            "cranpose: ${receivers.joinToString(", ")} declared, not exported, from this " +
                "application's own declaration"
        )
    }

    /**
     * Adds package visibility queries and components, such as the
     * foreground service `Use::background()` needs, unless the merged manifest
     * has them already.
     */
    private fun declareServices(document: org.w3c.dom.Document, services: List<String>) {
        val manifests = serviceManifests.get()
        val fragments = services.mapNotNull { service -> manifests[service]?.let(::File) }
        if (fragments.isEmpty()) {
            return
        }
        val application = document.getElementsByTagName("application").item(0) as? Element
            ?: throw GradleException("the merged manifest has no application to declare services in")
        val present = (0 until application.childNodes.length)
            .mapNotNull { at -> application.childNodes.item(at) as? Element }
            .map { element -> element.tagName to element.getAttributeNS(ANDROID_NAMESPACE, "name") }
            .toSet()
        val builder = DocumentBuilderFactory.newInstance()
            .apply { isNamespaceAware = true }
            .newDocumentBuilder()
        val added = mutableListOf<String>()
        for (fragment in fragments) {
            val contribution = builder.parse(fragment)
            document.mergeServiceQueries(contribution)
            val source = contribution.getElementsByTagName("application").item(0) as? Element
                ?: continue
            for (at in 0 until source.childNodes.length) {
                val component = source.childNodes.item(at) as? Element ?: continue
                val name = component.getAttributeNS(ANDROID_NAMESPACE, "name")
                if ((component.tagName to name) !in present) {
                    application.appendChild(document.importNode(component, true))
                    added += name
                }
            }
        }
        if (added.isNotEmpty()) {
            logger.lifecycle(
                "cranpose: ${added.joinToString(", ")} declared from this application's own declaration"
            )
        }
    }

    @TaskAction
    fun run() {
        val builder = DocumentBuilderFactory.newInstance()
            .apply { isNamespaceAware = true }
            .newDocumentBuilder()
        val document = builder.parse(mergedManifest.get().asFile)
        val manifest = document.documentElement

        val rust = readRustDeclaration(declaration)
        val already = namedPermissions(document)
        val added = rust.permissions.filterNot(already::contains)
        for (permission in added) {
            val element = document.createElement("uses-permission")
            element.setAttributeNS(ANDROID_NAMESPACE, "android:name", permission)
            manifest.appendChild(element)
        }
        if (added.isNotEmpty()) {
            logger.lifecycle(
                "cranpose: ${added.joinToString(", ")} written from this application's " +
                    "own declaration"
            )
        }
        val capped = rust.permissionsUpTo.filterNot { (name, _) -> already.contains(name) }
        for ((permission, level) in capped) {
            val element = document.createElement("uses-permission")
            element.setAttributeNS(ANDROID_NAMESPACE, "android:name", permission)
            element.setAttributeNS(ANDROID_NAMESPACE, "android:maxSdkVersion", level.toString())
            manifest.appendChild(element)
        }
        if (capped.isNotEmpty()) {
            logger.lifecycle(
                "cranpose: ${capped.joinToString(", ") { (name, level) -> "$name up to API $level" }} " +
                    "written from this application's own declaration"
            )
        }

        val permissions = already + added + capped.map { it.first }

        val featureElements = document.getElementsByTagName("uses-feature")
            .let { nodes -> (0 until nodes.length).mapNotNull { at -> nodes.item(at) as? Element } }
        val declared = featureElements.mapNotNull { element ->
            val name = element.getAttributeNS(ANDROID_NAMESPACE, "name")
            if (name.isEmpty()) {
                null
            } else {
                val required = element.getAttributeNS(ANDROID_NAMESPACE, "required")
                FeatureLine(name, required.isEmpty() || required.toBoolean())
            }
        }

        val missing = servicePermissions.get().filterKeys { name -> !permissions.contains(name) }
        if (missing.isNotEmpty()) {
            throw GradleException(missingPermissionText(missing))
        }

        val plan = planFeatures(
            permissions,
            declared,
            requiredFeatures.get() + rust.demands,
            rust.demands.toSet(),
            rust.features.toSet(),
        )
        if (plan.unwanted.isNotEmpty()) {
            throw GradleException(refusalText(plan.unwanted, plan.reasons))
        }

        for (line in plan.missing) {
            val element = document.createElement("uses-feature")
            element.setAttributeNS(ANDROID_NAMESPACE, "android:name", line.name)
            element.setAttributeNS(ANDROID_NAMESPACE, "android:required", line.required.toString())
            manifest.appendChild(element)
            logger.lifecycle(
                "cranpose: ${line.name} declared android:required=\"${line.required}\" " +
                    "for ${plan.reasons[line.name] ?: "this application's declaration"}"
            )
        }

        offerOpening(document, rust.opens)
        offerLinks(document, rust.links)
        declarePictureInPicture(document, rust.services)
        declareReceivers(document, rust.services)
        declareServices(document, rust.services)

        val writer = TransformerFactory.newInstance().newTransformer()
        writer.setOutputProperty(OutputKeys.INDENT, "yes")
        writer.transform(DOMSource(document), StreamResult(updatedManifest.get().asFile))
    }
}
