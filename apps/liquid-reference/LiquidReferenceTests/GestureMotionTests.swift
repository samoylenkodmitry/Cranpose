import XCTest

// Controls in motion, recorded by XCTest's screen video. `TouchProbe` draws a
// clock over each frame and stores every touch with its time.
@MainActor
class NativeGestureMotionTests: ReferenceUITests {
    struct Step {
        let x: CGFloat
        let y: CGFloat
        let at: Double
    }

    private func launch(_ component: String, value: String = "0", scheme: String = "light", backdrop: String = "solid", recording: Bool = true) -> XCUIApplication {
        continueAfterFailure = false
        let app = XCUIApplication(bundleIdentifier: bundleIdentifier)
        app.launchEnvironment = ["REFERENCE_COMPONENT": component, "REFERENCE_VALUE": value,
                                 "REFERENCE_SCHEME": scheme, "REFERENCE_BACKDROP": backdrop,
                                 "REFERENCE_RECORDING": recording ? "1" : "0", "REFERENCE_SETTLING_SECONDS": "1"]
        app.launch()
        XCTAssertTrue(app.staticTexts["Reference control"].waitForExistence(timeout: 10))
        return app
    }

    // One finger that goes down on the first step, passes the others and
    // lifts `hold` seconds after the last.
    private func touch(_ steps: [Step], hold: Double, settle: Double = 1.5) throws {
        var points = steps.map { NSValue(cgPoint: CGPoint(x: $0.x, y: $0.y)) }
        var offsets = steps.map { NSNumber(value: $0.at) }
        let last = steps[steps.count - 1]
        while points.count < 3 {
            points.append(NSValue(cgPoint: CGPoint(x: last.x, y: last.y)))
            offsets.append(NSNumber(value: offsets[offsets.count - 1].doubleValue + hold / 4))
        }
        points.append(points[points.count - 1])
        offsets.append(NSNumber(value: last.at + hold))
        try ReferenceGesture.synthesize(points: points, offsets: offsets, name: "Reference gesture")
        Thread.sleep(forTimeInterval: settle)
    }

    private func press(_ x: CGFloat, _ y: CGFloat, for hold: Double, settle: Double = 1.5) throws {
        try touch([Step(x: x, y: y, at: 0)], hold: hold, settle: settle)
    }

    func testContextMenu() throws {
        for scheme in ["light", "dark"] {
            let app = launch("context-menu", scheme: scheme, backdrop: "checkerboard")
            try press(201, 451, for: 1.5)
            capture("context-menu-open-\(scheme)", app: app)
            try press(40, 780, for: 0.05)
            app.terminate()
        }
    }

    // The finger that opened the menu moves on: onto Share, onto a disabled
    // Share, off the menu, or a little over the lifted tile.
    func testContextMenuSlideToAction() throws { try slideFromTile(name: "action", x: 201, y: 598) }
    func testContextMenuSlideToDisabled() throws { try slideFromTile(name: "disabled", value: "5", x: 201, y: 598) }
    func testContextMenuSlideOutside() throws { try slideFromTile(name: "outside", x: 40, y: 780) }
    func testContextMenuNudge() throws { try slideFromTile(name: "nudge", x: 206, y: 455) }

    private func slideFromTile(name: String, value: String = "0", x: CGFloat, y: CGFloat) throws {
        let app = launch("context-menu", value: value, recording: false)
        let path = (0...12).map { step in
            let part = CGFloat(step) / 12
            return Step(x: 201 + (x - 201) * part, y: 451 + (y - 451) * part, at: 1.2 + Double(step) * 0.05)
        }
        try touch([Step(x: 201, y: 451, at: 0)] + path, hold: 0.6)
        capture("context-menu-slide-\(name)", app: app)
        print("SLIDE \(name): \(app.staticTexts.allElementsBoundByIndex.map(\.label)) \(app.buttons.allElementsBoundByIndex.map(\.label))")
    }

    func testToolbarPress() throws {
        for (value, from, to) in [("2", 54.0, 95.0), ("0", 62.0, 62.0)] {
            let app = launch("toolbar", value: value, backdrop: "checkerboard")
            let y = app.frame.height - 28 - 24
            try touch([Step(x: from, y: y, at: 0), Step(x: from, y: y, at: 0.8), Step(x: to, y: y, at: 1.1)], hold: 0.6)
            capture("toolbar-released-\(value)", app: app)
            app.terminate()
        }
    }

    func testSwipeRow() throws {
        let app = launch("swipe-actions")
        // Slow: partly open, open, past the actions, back to partly open.
        try touch([Step(x: 330, y: 451, at: 0), Step(x: 270, y: 451, at: 0.4), Step(x: 270, y: 451, at: 0.8),
                   Step(x: 174, y: 451, at: 1.2), Step(x: 174, y: 451, at: 1.6), Step(x: 60, y: 451, at: 2.0),
                   Step(x: 60, y: 451, at: 2.4), Step(x: 280, y: 451, at: 3.0)], hold: 0.5)
        capture("swipe-partial", app: app)
        // A flick opens the row and another one closes it.
        try touch([Step(x: 330, y: 451, at: 0), Step(x: 300, y: 451, at: 0.03), Step(x: 270, y: 451, at: 0.06)], hold: 0.01)
        capture("swipe-flick", app: app)
        try touch([Step(x: 160, y: 451, at: 0), Step(x: 190, y: 451, at: 0.03), Step(x: 220, y: 451, at: 0.06)], hold: 0.01)
        app.terminate()
    }

    func testFullSwipe() throws {
        let app = launch("swipe-actions", value: "1")
        // Slow: open, past the threshold, back before it, past it again.
        try touch([Step(x: 340, y: 451, at: 0), Step(x: 180, y: 451, at: 0.6), Step(x: 180, y: 451, at: 0.8),
                   Step(x: 40, y: 451, at: 2.0), Step(x: 40, y: 451, at: 2.4), Step(x: 180, y: 451, at: 3.4),
                   Step(x: 180, y: 451, at: 3.6), Step(x: 40, y: 451, at: 4.6)], hold: 0.4, settle: 2)
        // A flick across the row.
        try touch([Step(x: 340, y: 451, at: 0), Step(x: 200, y: 451, at: 0.06), Step(x: 60, y: 451, at: 0.12)], hold: 0.01)
        app.terminate()
    }

    func testPullToRefresh() throws {
        for scheme in ["light", "dark"] {
            let app = launch("refresh", value: "1", scheme: scheme)
            try touch([Step(x: 201, y: 300, at: 0), Step(x: 201, y: 380, at: 0.6), Step(x: 201, y: 380, at: 0.9),
                       Step(x: 201, y: 620, at: 2.1)], hold: 0.8, settle: 3.5)
            app.terminate()
        }
    }

    func testActivity() throws {
        for value in ["0", "1"] {
            let app = launch("activity", value: value)
            Thread.sleep(forTimeInterval: 3)
            app.terminate()
        }
    }

    func testDisclosure() throws {
        let app = launch("disclosure")
        try press(201, 451, for: 0.06)
        let header = app.descendants(matching: .any).matching(NSPredicate(format: "label == 'Details'")).firstMatch.frame
        try press(header.midX, header.midY, for: 0.06)
        app.terminate()
    }

    // A tap shows the dialog, a finger holds its Cancel, and the lift closes it.
    func testAlertPress() throws { try dialog("alert", value: "1") }
    func testConfirmationPress() throws { try dialog("confirmation", value: "3") }

    private func dialog(_ component: String, value: String) throws {
        for scheme in ["light", "dark"] {
            let app = launch(component, value: value, scheme: scheme, backdrop: "checkerboard")
            try press(201, 451, for: 0.06)
            capture("\(component)-open-\(scheme)", app: app)
            let button = app.buttons[component == "alert" ? "Cancel" : "Delete"].firstMatch.frame
            print("SLIDE \(component) button \(button)")
            try press(button.midX, button.midY, for: 0.8)
            app.terminate()
        }
    }

    func testContextMenuFromPreview() throws {
        let app = launch("context-menu", value: "3")
        try press(201, 451, for: 1.2)
        try press(40, 780, for: 0.05)
        app.terminate()
    }

    func testPopUpMenu() throws {
        for scheme in ["light", "dark"] {
            let app = launch("pop-up", value: "3", scheme: scheme, backdrop: "checkerboard")
            try press(201, 451, for: 0.06)
            capture("pop-up-open-\(scheme)", app: app)
            try press(201, 520, for: 0.6)
            capture("pop-up-chosen-\(scheme)", app: app)
            app.terminate()
        }
    }

    func testTextFieldFocus() throws {
        for scheme in ["light", "dark"] {
            let app = launch("text-field", value: "1", scheme: scheme)
            try press(201, 451, for: 0.06, settle: 2)
            capture("text-field-focused-\(scheme)", app: app)
            app.terminate()
        }
    }

    // A finger that rests on an option of the open menu and chooses it.
    func testPopUpRowPress() throws {
        let app = launch("pop-up", value: "3", backdrop: "checkerboard")
        try press(201, 451, for: 0.06)
        try press(201, 353, for: 0.6)
        capture("pop-up-row-chosen", app: app)
        app.terminate()
    }

    // The value after a hold tells how often a held half steps.
    func testStepperPress() throws {
        for scheme in ["light", "dark"] {
            let app = launch("stepper", value: "0", scheme: scheme, backdrop: "checkerboard")
            try press(224, 451, for: 1.6, settle: 1)
            print("SLIDE stepper \(scheme): \(String(describing: app.steppers.firstMatch.value))")
            app.terminate()
        }
    }

    func testControlGroupPress() throws {
        for scheme in ["light", "dark"] {
            let app = launch("control-group", scheme: scheme)
            try press(126, 451, for: 0.8, settle: 1)
            try press(276, 451, for: 0.06, settle: 1)
            app.terminate()
        }
    }

    // A tap beside the dots, a hold on them and a slow slide along them.
    func testPageControl() throws {
        for scheme in ["light", "dark"] {
            let app = launch("page-control", value: "2", scheme: scheme)
            try press(260, 451, for: 0.06)
            try touch([Step(x: 201, y: 451, at: 0), Step(x: 201, y: 451, at: 0.8), Step(x: 260, y: 451, at: 2)], hold: 0.4)
            app.terminate()
        }
    }

    // The held page control and the pressed parts of a group over colors.
    func testHeldOverCheckerboard() throws {
        for scheme in ["light", "dark"] {
            let app = launch("page-control", value: "2", scheme: scheme, backdrop: "checkerboard")
            try press(201, 451, for: 0.8, settle: 0.8)
            app.terminate()
        }
        let app = launch("control-group", scheme: "dark", backdrop: "checkerboard")
        try press(126, 451, for: 0.8, settle: 0.8)
        app.terminate()
    }

    // Ten steps reach the bound, where the plus dims.
    func testStepperRepeat() throws {
        let app = launch("stepper", value: "0")
        try press(224, 451, for: 4.7, settle: 0.5)
        app.terminate()
    }

    func testTextEditorFocus() throws {
        for scheme in ["light", "dark"] {
            let app = launch("text-editor", value: "1", scheme: scheme)
            try press(201, 420, for: 0.06, settle: 2)
            capture("text-editor-focused-\(scheme)", app: app)
            app.terminate()
        }
    }

    // The wheel dragged by a row and a half, then flung.
    func testWheel() throws {
        let app = launch("wheel", value: "3")
        try touch([Step(x: 201, y: 451, at: 0), Step(x: 201, y: 403, at: 0.8)], hold: 0.4, settle: 2)
        try touch([Step(x: 201, y: 421, at: 0), Step(x: 201, y: 451, at: 0.03), Step(x: 201, y: 481, at: 0.06)], hold: 0.01, settle: 3)
        capture("wheel-flung", app: app)
        app.terminate()
    }

    // The wheels of the months and years, which a tap on the month opens.
    func testDateWheels() throws {
        let app = launch("date", recording: false)
        try press(116, 327, for: 0.06, settle: 1.5)
        capture("date-wheels", app: app)
        try touch([Step(x: 140, y: 474, at: 0), Step(x: 140, y: 548, at: 0.4)], hold: 0.4, settle: 2)
        capture("date-wheels-november", app: app)
        app.terminate()
    }

    // Flings of the minutes, whose rows go on past both ends of the way: a slow
    // one, a fast one, and a drag that stops between two rows.
    func testWheelFling() throws {
        let app = launch("time", scheme: "light")
        try touch([Step(x: 233, y: 451, at: 0), Step(x: 233, y: 436, at: 0.033), Step(x: 233, y: 421, at: 0.066)], hold: 0.01, settle: 2)
        try touch([Step(x: 233, y: 431, at: 0), Step(x: 233, y: 466, at: 0.033), Step(x: 233, y: 501, at: 0.066)], hold: 0.01, settle: 3)
        try touch([Step(x: 233, y: 451, at: 0), Step(x: 233, y: 421, at: 0.5)], hold: 0.4, settle: 1.5)
        app.terminate()
    }

    // Drags of the hours and the minutes past the ends of the day and the hour.
    func testTimeWheelEnds() throws {
        let app = launch("time", scheme: "light", recording: false)
        try touch([Step(x: 172, y: 451, at: 0), Step(x: 172, y: 800, at: 0.7)], hold: 0.4, settle: 2)
        capture("time-wheel-hours", app: app)
        for _ in 0..<2 {
            try touch([Step(x: 233, y: 451, at: 0), Step(x: 233, y: 100, at: 0.7)], hold: 0.4, settle: 2)
        }
        capture("time-wheel-minutes", app: app)
        app.terminate()
        let twelve = launch("time-12", scheme: "light", recording: false)
        try touch([Step(x: 143, y: 451, at: 0), Step(x: 143, y: 345, at: 0.5)], hold: 0.4, settle: 2)
        capture("time-wheel-noon", app: twelve)
        twelve.terminate()
    }

    func testColorPanel() throws {
        for scheme in ["light", "dark"] {
            let app = launch("color-well", scheme: scheme, recording: false)
            try press(201, 451, for: 0.06, settle: 2)
            capture("color-panel-\(scheme)", app: app)
            app.terminate()
        }
    }

    func testUnavailableSymbol() throws {
        for scheme in ["light", "dark"] {
            let app = launch("unavailable", value: "1", scheme: scheme, recording: false)
            capture("unavailable-symbol-\(scheme)", app: app)
            app.terminate()
        }
    }

    func testPopover() throws {
        for scheme in ["light", "dark"] {
            let app = launch("popover", scheme: scheme, backdrop: "checkerboard")
            try press(201, 451, for: 0.06)
            capture("popover-open-\(scheme)", app: app)
            try press(40, 780, for: 0.06)
            app.terminate()
        }
    }

    // The panel of a color well in its three modes.
    func testColorPanelLight() throws { try colorPanel("light") }
    func testColorPanelDark() throws { try colorPanel("dark") }

    private func colorPanel(_ scheme: String) throws {
        let app = launch("color-well", scheme: scheme, recording: false)
        try press(201, 451, for: 0.06, settle: 1)
        for (index, mode) in ["Grid", "Spectrum", "Sliders"].enumerated() {
            let part = app.buttons[mode].firstMatch
            XCTAssertTrue(part.waitForExistence(timeout: 10))
            if index > 0 { part.tap() }
            Thread.sleep(forTimeInterval: 1)
            capture("color-panel-\(mode.lowercased())-\(scheme)", app: app)
        }
        app.terminate()
    }

    // What each mode shows once a person picked a color there.
    func testColorPanelPicks() throws {
        let app = launch("color-well", scheme: "light", recording: false)
        try press(201, 451, for: 0.06, settle: 1)
        for mode in ["Grid", "Spectrum", "Sliders"] {
            let part = app.buttons[mode].firstMatch
            XCTAssertTrue(part.waitForExistence(timeout: 10))
            part.tap()
            Thread.sleep(forTimeInterval: 0.6)
            switch mode {
            case "Grid":
                try press(245, 511, for: 0.06, settle: 0.6)
            case "Spectrum":
                capture("color-picked-spectrum-before", app: app)
                try press(290, 430, for: 0.06, settle: 0.6)
            default:
                capture("color-picked-sliders-before", app: app)
                try press(160, 385, for: 0.06, settle: 0.6)
                try press(120, 699, for: 0.06, settle: 0.6)
                try press(361, 773, for: 0.06, settle: 0.6)
            }
            capture("color-picked-\(mode.lowercased())", app: app)
        }
        app.terminate()
    }
}
