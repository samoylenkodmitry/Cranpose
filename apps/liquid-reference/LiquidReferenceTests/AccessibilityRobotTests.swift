import UIKit
import XCTest

@MainActor
final class AccessibilityRobotTests: XCTestCase {
    private func launch(
        screen: String = "accessibility_robot",
        title: String = "Accessibility robot"
    ) -> XCUIApplication {
        continueAfterFailure = false
        let app = XCUIApplication(bundleIdentifier: "io.cranpose.demo")
        app.launchArguments = ["--test_screen=\(screen)"]
        app.launch()
        // The hosted runner's simulator starts with a cold Metal compiler. In two nightlies the first
        // launch's pipelines landed 18 and 33 seconds after it, and the screen stays dark until they do.
        // Each wait returns as soon as its state is reached.
        XCTAssertTrue(named(title, in: app).waitForExistence(timeout: 60))
        XCTAssertTrue(
            drawsScreen(app),
            "The app drew no screen in 90 seconds: the first frame it drew while its pipelines compiled stays on the display until something asks for another."
        )
        return app
    }

    private func named(_ name: String, in app: XCUIApplication) -> XCUIElement {
        app.descendants(matching: .any).matching(NSPredicate(format: "label == %@", name)).firstMatch
    }

    private func capture(_ app: XCUIApplication, _ name: String) {
        for attachment in [XCTAttachment(screenshot: app.screenshot()), XCTAttachment(string: app.debugDescription)] {
            attachment.name = name
            attachment.lifetime = .keepAlways
            add(attachment)
        }
    }

    /// The screen below the status bar, whose clock changes, as PNG data.
    private func content(_ app: XCUIApplication) -> Data? {
        guard let image = app.screenshot().image.cgImage else { return nil }
        let top = image.height / 8
        let below = CGRect(x: 0, y: top, width: image.width, height: image.height - top)
        return image.cropping(to: below).flatMap { UIImage(cgImage: $0).pngData() }
    }

    /// Whether the screen below the status bar holds more than a background within ninety seconds.
    private func drawsScreen(_ app: XCUIApplication) -> Bool {
        let deadline = Date().addingTimeInterval(90)
        repeat {
            if holdsContent(app) { return true }
            RunLoop.current.run(until: Date().addingTimeInterval(0.25))
        } while Date() < deadline
        return false
    }

    /// Whether the screen below the status bar shows more than a handful of colors.
    private func holdsContent(_ app: XCUIApplication) -> Bool {
        guard let image = app.screenshot().image.cgImage else { return false }
        let top = image.height / 8
        let width = image.width
        let height = image.height - top
        guard let below = image.cropping(to: CGRect(x: 0, y: top, width: width, height: height)) else { return false }
        var pixels = [UInt8](repeating: 0, count: width * height * 4)
        guard let context = CGContext(
            data: &pixels, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else { return false }
        context.draw(below, in: CGRect(x: 0, y: 0, width: width, height: height))
        var colors = Set<UInt32>()
        for y in stride(from: 0, to: height, by: 4) {
            for x in stride(from: 0, to: width, by: 4) {
                let at = (y * width + x) * 4
                colors.insert(UInt32(pixels[at]) << 16 | UInt32(pixels[at + 1]) << 8 | UInt32(pixels[at + 2]))
                if colors.count > 16 { return true }
            }
        }
        return false
    }

    /// Whether the app draws a screen other than `previous` within five seconds.
    private func drawsChange(from previous: Data?, in app: XCUIApplication) -> Bool {
        let deadline = Date().addingTimeInterval(5)
        repeat {
            if content(app) != previous { return true }
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
        } while Date() < deadline
        return false
    }

    func testBackgroundAndReturn() {
        let app = launch()
        defer { capture(app, "background-return") }
        app.buttons["Increase"].tap()
        XCTAssertTrue(named("Action count: 1", in: app).waitForExistence(timeout: 5))
        XCUIDevice.shared.press(.home)
        // The hosted runner's simulator took 1 to 7 seconds to suspend the app, and once 13 seconds
        // to finish the home screen's animation, while the app's own work for it takes 0.1 seconds.
        XCTAssertTrue(app.wait(for: .runningBackgroundSuspended, timeout: 60) || app.state == .runningBackground)
        app.activate()
        XCTAssertTrue(app.wait(for: .runningForeground, timeout: 60))
        // The composition kept its state, and its input draws new frames.
        XCTAssertTrue(named("Action count: 1", in: app).waitForExistence(timeout: 5))
        let returned = content(app)
        app.buttons["Increase"].tap()
        XCTAssertTrue(named("Action count: 2", in: app).waitForExistence(timeout: 5))
        XCTAssertTrue(drawsChange(from: returned, in: app))
    }

    func testNamesStateAndRanges() {
        let app = launch()
        defer { capture(app, "names-state-ranges") }
        XCTAssertTrue(named("Account, Account", in: app).exists)
        XCTAssertTrue(app.buttons["Remove"].exists)
        // XCUITest finds a control by its test tag, the accessibility identifier.
        XCTAssertEqual(app.buttons.matching(identifier: "increase-button").firstMatch.label, "Increase")
        XCTAssertFalse(app.buttons["Disabled action"].isEnabled)
        XCTAssertFalse(app.debugDescription.contains("robot-secret-value"))
        XCTAssertFalse(named("Decorative secret", in: app).exists)
        let progress = named("Loading", in: app)
        XCTAssertTrue(progress.exists)
        XCTAssertFalse(app.sliders["Loading"].exists)
        XCTAssertEqual(progress.value as? String, "40")
        let volume = named("Volume", in: app)
        XCTAssertTrue(volume.exists)
        XCTAssertEqual(volume.value as? String, "30")
        XCTAssertEqual(named("Express", in: app).value as? String, "checked, 2 of 3")
        XCTAssertEqual(named("Standard", in: app).value as? String, "not checked, 1 of 3")
    }

    func testActivationThroughNativeControls() {
        let app = launch()
        defer { capture(app, "activation") }
        for (name, count) in [("Increase", 1), ("Remove", 2), ("Decrease", 1)] {
            app.buttons[name].tap()
            XCTAssertTrue(named("Action count: \(count)", in: app).waitForExistence(timeout: 5))
        }
        app.buttons["Open preferences"].tap()
        XCTAssertTrue(app.buttons["Close preferences"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["Increase"].exists)
        app.buttons["Open confirmation"].tap()
        XCTAssertTrue(app.buttons["Close confirmation"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["Close preferences"].exists)
        app.buttons["Close confirmation"].tap()
        XCTAssertTrue(app.buttons["Close preferences"].waitForExistence(timeout: 5))
        app.buttons["Close preferences"].tap()
        XCTAssertTrue(app.buttons["Increase"].waitForExistence(timeout: 5))
    }

    func testNativeTextEditing() {
        let app = launch()
        defer { capture(app, "native-text-editing") }
        let notes = named("Notes", in: app)
        XCTAssertTrue(notes.exists)
        notes.tap()
        notes.typeText(" robot")
        XCTAssertTrue(named("Edited: initial robot", in: app).waitForExistence(timeout: 5))
    }

    /// Tab, Return and Escape of a keyboard work without a text field, and Tab leaves one.
    func testKeysOfAnAttachedKeyboard() {
        let app = launch()
        defer { capture(app, "attached-keyboard") }
        app.typeKey(.tab, modifierFlags: [])
        app.typeKey(.return, modifierFlags: [])
        XCTAssertTrue(app.buttons["Close preferences"].waitForExistence(timeout: 5))
        app.typeKey(.escape, modifierFlags: [])
        XCTAssertTrue(app.buttons["Increase"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["Close preferences"].exists)
        let notes = named("Notes", in: app)
        notes.tap()
        app.typeKey("q", modifierFlags: [])
        XCTAssertTrue(named("Edited: initialq", in: app).waitForExistence(timeout: 5))
        app.typeKey(.tab, modifierFlags: [])
        app.typeKey("w", modifierFlags: [])
        XCTAssertFalse(named("Edited: initialqw", in: app).waitForExistence(timeout: 2))
        XCTAssertTrue(named("Edited: initialq", in: app).exists)
    }

    /// On an iPad the left button of a mouse presses a control. The right one presses none, and
    /// neither does a click with Control held.
    func testContextClickPressesNoControl() {
        XCTAssertTrue(XCUIDevice.shared.supportsPointerInteraction, "an iPhone has no pointer")
        let app = launch()
        defer { capture(app, "context-click") }
        let increase = app.buttons["Increase"]
        increase.rightClick()
        XCUIElement.perform(withKeyModifiers: .control) { increase.click() }
        XCTAssertFalse(named("Action count: 1", in: app).waitForExistence(timeout: 2))
        increase.click()
        XCTAssertTrue(named("Action count: 1", in: app).waitForExistence(timeout: 5))
    }

    func testTransientGpuErrorResumesDrawing() {
        let app = launch(screen: "gpu_recovery_robot", title: "GPU recovery robot")
        defer { capture(app, "transient-gpu-error") }
        app.buttons["Trigger transient error"].tap()
        XCTAssertTrue(named("Error injected", in: app).waitForExistence(timeout: 10))
        RunLoop.current.run(until: Date().addingTimeInterval(0.5))
        let afterFault = content(app)
        XCTAssertTrue(
            drawsChange(from: afterFault, in: app),
            "Animation stopped after a transient GPU submission error on a valid device."
        )
        let resumed = content(app)
        XCTAssertTrue(
            drawsChange(from: resumed, in: app),
            "Animation did not keep presenting after recovering from a transient GPU error."
        )
        XCTAssertTrue(named("Error cleared", in: app).waitForExistence(timeout: 5))
        XCTAssertEqual(app.state, .runningForeground)
    }

    func testFiniteGpuLossesResumeDrawing() {
        let app = launch(screen: "gpu_recovery_robot", title: "GPU recovery robot")
        defer { capture(app, "finite-gpu-losses") }
        XCTAssertTrue(named("Device generation: 1", in: app).waitForExistence(timeout: 5))

        app.buttons["Lose device once"].tap()
        XCTAssertTrue(
            named("Device generation: 2", in: app).waitForExistence(timeout: 15),
            "App did not open a replacement GPU device after a single loss."
        )
        XCTAssertEqual(app.state, .runningForeground)
        let afterSingle = content(app)
        XCTAssertTrue(
            drawsChange(from: afterSingle, in: app),
            "Animation did not resume after a single GPU device loss."
        )

        app.buttons["Lose device 3 times"].tap()
        XCTAssertTrue(
            named("Device generation: 5", in: app).waitForExistence(timeout: 15),
            "App did not survive three consecutive GPU device losses up to the recovery limit."
        )
        XCTAssertEqual(app.state, .runningForeground)
        let afterBurst = content(app)
        XCTAssertTrue(
            drawsChange(from: afterBurst, in: app),
            "Animation stopped after recovering from three consecutive GPU device losses."
        )
        let resumed = content(app)
        XCTAssertTrue(
            drawsChange(from: resumed, in: app),
            "Animation did not keep presenting after three consecutive GPU device losses."
        )
    }

    func testRepeatedGpuLossesEndApp() {
        let app = launch(screen: "gpu_recovery_robot", title: "GPU recovery robot")
        defer {
            if app.state != .notRunning {
                capture(app, "repeated-gpu-losses")
            }
        }
        XCTAssertTrue(named("Device generation: 1", in: app).waitForExistence(timeout: 5))

        app.buttons["Lose device 3 times"].tap()
        XCTAssertTrue(
            named("Device generation: 4", in: app).waitForExistence(timeout: 15),
            "App ended before reaching the recovery limit of three consecutive GPU losses."
        )
        XCTAssertEqual(app.state, .runningForeground)
        let beforeLimit = content(app)
        XCTAssertTrue(
            drawsChange(from: beforeLimit, in: app),
            "App did not present after surviving three consecutive GPU losses."
        )

        app.buttons["Lose device 4 times"].tap()
        XCTAssertTrue(
            app.wait(for: .notRunning, timeout: 30),
            "Four consecutive GPU device losses without a presented frame did not end the iOS app."
        )
    }
}
