import XCTest

@MainActor
final class AccessibilityRobotTests: RobotTestCase {
    func testSystemAppearanceAtLaunchAndWhileActive() {
        let device = XCUIDevice.shared
        let previous = device.appearance
        defer { device.appearance = previous }
        device.appearance = .dark
        let app = launch()
        defer { capture(app, "system-appearance") }
        func showsTheme(_ value: String) -> Bool {
            let heading = NSPredicate(format: "label == %@ AND value == %@", "Accessibility robot", value)
            return app.descendants(matching: .any).matching(heading).firstMatch.waitForExistence(timeout: 5)
        }
        XCTAssertTrue(showsTheme("Dark theme"))
        app.buttons["Increase"].tap()
        XCTAssertTrue(named("Action count: 1", in: app).waitForExistence(timeout: 5))
        device.appearance = .light
        XCTAssertTrue(showsTheme("Light theme"))
        device.appearance = .dark
        XCTAssertTrue(showsTheme("Dark theme"))
        XCTAssertTrue(named("Action count: 1", in: app).exists)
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

    // No app in a simulator hears `.return` and `.escape` of XCTest. It hears the
    // signs of these keys.
    private let returnKey = "\u{23CE}"
    private let escapeKey = "\u{241B}"

    /// Tab, Return and Escape of a keyboard work without a text field, and Tab leaves one.
    func testKeysOfAnAttachedKeyboard() {
        let app = launch()
        defer { capture(app, "attached-keyboard") }
        app.typeKey(.tab, modifierFlags: [])
        app.typeKey(.rightArrow, modifierFlags: [])
        let selected = NSPredicate(format: "value == %@", "checked, 3 of 3")
        XCTAssertEqual(XCTWaiter.wait(for: [
            XCTNSPredicateExpectation(predicate: selected, object: app.buttons["Collection"])
        ], timeout: 5), .completed)
        app.typeKey(.tab, modifierFlags: [])
        app.typeKey(returnKey, modifierFlags: [])
        XCTAssertTrue(app.buttons["Close preferences"].waitForExistence(timeout: 5))
        app.typeKey(escapeKey, modifierFlags: [])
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

        letDeviceProveItself()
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

        letDeviceProveItself()
        app.buttons["Lose device 4 times"].tap()
        XCTAssertTrue(
            app.wait(for: .notRunning, timeout: 30),
            "Four GPU device losses in a row did not end the iOS app."
        )
    }

    /// Lets the new device last longer than the five seconds before which its loss counts as one
    /// more in a row.
    private func letDeviceProveItself() {
        RunLoop.current.run(until: Date().addingTimeInterval(6))
    }
}
