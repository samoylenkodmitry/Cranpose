package dev.cranpose.gradle

import org.gradle.api.model.ObjectFactory
import org.gradle.api.provider.ListProperty
import org.gradle.api.provider.MapProperty
import org.gradle.api.provider.Property
import org.gradle.api.provider.SetProperty
import org.gradle.kotlin.dsl.mapProperty
import javax.inject.Inject

/**
 * How this application is built on Cranpose.
 *
 * Everything has a default that is right for an ordinary application, so a
 * build file states only what is genuinely specific to it: which Cargo package
 * holds its `cdylib`, and which optional services it uses.
 *
 * The `debug` and `release` Android build types select the corresponding ABI,
 * profile and feature settings regardless of flavor names or debuggability.
 * Custom build types use debug settings when debuggable and release settings
 * otherwise.
 */
abstract class CranposeExtension @Inject constructor(objects: ObjectFactory) {

    /** The Cargo workspace root, relative to the Gradle project or absolute. */
    val workspaceRoot: Property<String> = objects.property(String::class.java)

    /** The Cargo package whose `cdylib` is packaged into the APK. */
    val cargoPackage: Property<String> = objects.property(String::class.java)

    /**
     * The library name `NativeActivity` loads, without the `lib` prefix or the
     * `.so` suffix. Defaults to the Cargo package name with dashes replaced by
     * underscores, which is what Cargo names the artifact.
     */
    val libraryName: Property<String> = objects.property(String::class.java)

    /** Cargo features enabled for the Android build. */
    val features: ListProperty<String> = objects.listProperty(String::class.java)

    /**
     * Extra Cargo features for individual architectures, on top of [features].
     *
     * Some native dependencies do not build everywhere — a 32-bit architecture
     * an inference or codec backend has no port for, say. Naming the feature
     * per architecture ships that architecture without it rather than dropping
     * the architecture or the feature. Architectures that end up with the same
     * feature set reuse the same Cargo dependencies.
     *
     * Debug and release are stated separately for the same reason their ABIs
     * and profiles are: an expensive backend a release ships is not something
     * an edit/deploy loop should pay for on every build.
     */
    val debugAbiFeatures: MapProperty<String, List<String>> = objects.mapProperty()

    /** Extra Cargo features per architecture for release variants. */
    val releaseAbiFeatures: MapProperty<String, List<String>> = objects.mapProperty()

    /** Whether the Android build passes `--no-default-features`. */
    val defaultFeatures: Property<Boolean> = objects.property(Boolean::class.java)

    /** ABIs built for debug variants. */
    val debugAbis: ListProperty<String> = objects.listProperty(String::class.java)

    /** ABIs built for release variants. */
    val releaseAbis: ListProperty<String> = objects.listProperty(String::class.java)

    /**
     * The Cargo profile used for release variants.
     *
     * Defaults to `release`, the one profile Cargo defines for every project.
     * A profile the plugin picked instead would have to be declared in the
     * application's own `Cargo.toml`, and a release build that fails with
     * `profile is not defined` before the application's code is even reached
     * is not something a plugin gets to impose. An application that keeps a
     * faster local release profile names it here and declares it itself.
     */
    val releaseProfile: Property<String> = objects.property(String::class.java)

    /** The Cargo profile used for debug variants. */
    val debugProfile: Property<String> = objects.property(String::class.java)

    /**
     * The Android API level the native library is linked against.
     *
     * Defaults to the lowest effective `minSdk` among enabled application
     * variants, including product flavors, because their Cargo build cache is
     * shared. With no enabled variants, uses `defaultConfig.minSdk` when set.
     * An explicit value overrides this default. It matters because the
     * library links with every symbol resolved against this level's platform
     * libraries: a call that Android added later fails the build instead of
     * the library load on an older device. Without a level `cargo-ndk` links
     * against API 21.
     */
    val androidApiLevel: Property<Int> = objects.property(Int::class.java)

    /**
     * Environment variables set for the Cargo build.
     *
     * What a `build.rs` reads: the version Gradle stamped into the package, a
     * build identifier, an API endpoint chosen per flavour. Cargo rebuilds when
     * a variable the build script marked changes, so a value that comes from
     * Gradle reaches the binary rather than the last one that did.
     * `CRANPOSE_CAPABILITIES_DIR` is reserved for the plugin's configuration
     * cache directory and cannot be overridden here.
     */
    val environment: MapProperty<String, String> =
        objects.mapProperty(String::class.java, String::class.java)

    /**
     * The optional services this application uses. Each one contributes the
     * permissions and components that service needs and nothing else, so an
     * application that does not record video never asks for the camera.
     *
     * Valid names: `billing`, `camera`, `haptics`, `input-method`,
     * `meta-entitlement`, `microphone-standby`, `network`, `notifications`,
     * `overlay`, `television`, `wear-ongoing`, `wearable`, `xr`.
     * The `input-method` service makes the application a system keyboard
     * whose board `AppLauncher::with_input_method` names.
     * The `xr` service makes an immersive app for headsets: Meta Quest, Pico,
     * HTC Vive, Android XR and Steam Frame (see `xrStore`).
     * The `meta-entitlement` service adds the Meta Platform SDK and the
     * check of Meta's store (see `metaAppId`). An application that lists it
     * accepts the Meta Platform Technologies SDK License Agreement
     * (https://developers.meta.com/vr/licenses/oculussdk/), which binds
     * whoever downloads or uses the SDK.
     */
    val services: SetProperty<String> = objects.setProperty(String::class.java)

    /**
     * The store an `xr` build goes to. Two entries of the `xr` manifest differ
     * between stores, and this picks their values:
     *
     * - `meta` (the default): the Meta Horizon Store. The headset must track
     *   the head, and the launching activity stays out of the recent list.
     * - `android-xr`: Google Play for Android XR, which reads the OpenXR
     *   feature as required.
     * - `open`: Pico, HTC, Steam Frame and sideloading. Every feature stays
     *   optional.
     *
     * The Gradle property `cranposeXrStore` sets the default, so one
     * application builds for each store from the command line.
     */
    val xrStore: Property<String> = objects.property(String::class.java)

    /**
     * The id that the Meta Horizon developer dashboard gives the app, for the
     * `meta-entitlement` service. The merged manifest carries it as
     * `com.meta.horizon.platform.ovr.OCULUS_APP_ID`. The check reads it
     * from there. The Gradle property `cranposeMetaAppId` sets the default, so
     * the id comes from the command line or a file that the repository does not
     * hold. The build fails without it.
     */
    val metaAppId: Property<String> = objects.property(String::class.java)

    /**
     * The hardware features this application demands of a device.
     *
     * The default is none, and that is the point. A permission carries a
     * hardware feature with it: `android.permission.CAMERA` makes Android's
     * packaging tools require `android.hardware.camera`, which takes the
     * application off every device with no camera and stops updates for people
     * who already have it. The plugin writes those features into the merged
     * manifest as `android:required="false"`, and refuses a build where a
     * feature stays required that is not named here.
     *
     * So an application that cannot work without a camera says so, once:
     *
     *     cranpose {
     *         services.add("camera")
     *         requiredFeatures.add("android.hardware.camera")
     *     }
     *
     * and one that scans a photo it was given, or imports a file, says
     * nothing and reaches every device.
     */
    val requiredFeatures: SetProperty<String> = objects.setProperty(String::class.java)

    /** The activity label, used for the launcher entry. */
    val label: Property<String> = objects.property(String::class.java)

    /** The activity theme resource. */
    val theme: Property<String> = objects.property(String::class.java)
}
