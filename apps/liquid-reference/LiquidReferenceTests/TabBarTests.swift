import XCTest

@MainActor
class ReferenceUITests: XCTestCase {
    var bundleIdentifier: String { "io.cranpose.liquid-reference" }

    func capture(_ name: String, app: XCUIApplication) {
        let attachment = XCTAttachment(screenshot: app.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
        let tree = XCTAttachment(string: app.debugDescription)
        tree.name = name + "-accessibility"
        tree.lifetime = .keepAlways
        add(tree)
    }

    // Cranpose publishes its accessibility tree after the frame that shows a
    // change, up to four seconds later while nothing reads the tree.
    func eventually(_ element: XCUIElement, _ predicate: NSPredicate) -> Bool {
        let expectation = XCTNSPredicateExpectation(predicate: predicate, object: element)
        return XCTWaiter().wait(for: [expectation], timeout: 5) == .completed
    }
}

@MainActor
class TabBarTests: ReferenceUITests {

    func launch(scheme: String = "light", backdrop: String = "checkerboard", initial: Int = 0, settlingSeconds: Double = 0.8,
                contactFilterTime: Double? = nil, materialProfile: Int? = nil,
                content: String? = nil, firstTitle: String = "Discover") -> XCUIApplication {
        continueAfterFailure = false
        let app = XCUIApplication(bundleIdentifier: bundleIdentifier)
        app.launchEnvironment["REFERENCE_SCHEME"] = scheme
        app.launchEnvironment["REFERENCE_BACKDROP"] = backdrop
        app.launchEnvironment["REFERENCE_RECORDING"] = "1"
        app.launchEnvironment["REFERENCE_INITIAL_DESTINATION"] = String(initial)
        app.launchEnvironment["REFERENCE_SETTLING_SECONDS"] = String(settlingSeconds)
        if let contactFilterTime { app.launchEnvironment["REFERENCE_CONTACT_FILTER_TIME"] = String(contactFilterTime) }
        if let materialProfile { app.launchEnvironment["REFERENCE_MATERIAL_PROFILE"] = String(materialProfile) }
        if let content { app.launchEnvironment["REFERENCE_CONTENT"] = content }
        app.launch()
        XCTAssertTrue(app.buttons[firstTitle].waitForExistence(timeout: 10))
        return app
    }

    func assertDestination(_ title: String, app: XCUIApplication) {
        let destination = app.staticTexts[title].firstMatch
        XCTAssertTrue(destination.waitForExistence(timeout: 5))
        XCTAssertLessThan(destination.frame.midY, app.frame.height * 0.75)
        XCTAssertTrue(eventually(app.buttons[title], NSPredicate(format: "isSelected == true")))
    }

    func testTapAndRetap() {
        let app = launch()
        capture("light-checkerboard-rest", app: app)
        for title in ["Account", "Browse", "Saved", "Discover", "Discover"] {
            app.buttons[title].tap()
            assertDestination(title, app: app)
            capture("tap-" + title, app: app)
        }
    }

    func testNativeCellGeometry() {
        let app = launch(backdrop: "solid")
        let width = app.frame.width - 50
        let cellWidth = width / 4 + 7
        let pitch = (width - cellWidth) / 3
        for (index, title) in ["Discover", "Browse", "Saved", "Account"].enumerated() {
            let frame = app.buttons[title].frame
            XCTAssertEqual(frame.width, cellWidth, accuracy: 0.34)
            XCTAssertEqual(frame.midX, 25 + cellWidth / 2 + CGFloat(index) * pitch, accuracy: 0.34)
            XCTAssertEqual(frame.height, 54, accuracy: 0.34)
            XCTAssertEqual(frame.midY, app.frame.height - 52, accuracy: 0.34)
        }
        capture("native-cell-geometry", app: app)
    }

    func testNativeCaptionWidths() throws {
        let app = launch(backdrop: "solid")
        let image = try XCTUnwrap(app.screenshot().image.cgImage)
        let data = try XCTUnwrap(image.dataProvider?.data) as Data
        XCTAssertEqual(image.bitsPerComponent, 8)
        XCTAssertTrue([24, 32].contains(image.bitsPerPixel))
        let stride = image.bitsPerPixel / 8
        let firstAlpha = [CGImageAlphaInfo.first, .premultipliedFirst, .noneSkipFirst].contains(image.alphaInfo)
        let little = image.bitmapInfo.contains(.byteOrder32Little)
        let colorStart = stride == 4 && firstAlpha != little ? 1 : 0
        let scale = CGFloat(image.width) / app.frame.width
        let top = Int((app.frame.height - 43) * scale)
        let bottom = Int((app.frame.height - 31) * scale)
        for (title, expected) in [("Browse", 34.333), ("Account", 39.333)] {
            let center = app.buttons[title].frame.midX
            let left = Int((center - 30) * scale)
            let right = Int((center + 30) * scale)
            var minimum = right
            var maximum = left
            for y in top..<bottom {
                for x in left..<right {
                    let offset = y * image.bytesPerRow + x * stride + colorStart
                    if (0..<3).allSatisfy({ data[offset + $0] < 70 }) {
                        minimum = min(minimum, x)
                        maximum = max(maximum, x)
                    }
                }
            }
            XCTAssertGreaterThan(maximum, minimum, "\(title) ink must be present")
            XCTAssertEqual(Double(maximum - minimum + 1) / Double(scale), expected, accuracy: 0.34, title)
        }
        capture("native-caption-widths", app: app)
    }

    func testScrubAcrossTabs() {
        let app = launch()
        let first = app.buttons["Discover"]
        let last = app.buttons["Account"]
        first.press(forDuration: 0.5, thenDragTo: last, withVelocity: .slow, thenHoldForDuration: 0.5)
        assertDestination("Account", app: app)
        capture("scrub-forward-released", app: app)
        last.press(forDuration: 0.5, thenDragTo: first, withVelocity: .slow, thenHoldForDuration: 0.5)
        assertDestination("Discover", app: app)
        capture("scrub-back-released", app: app)
    }

    func testDragOutside() {
        let app = launch()
        let first = app.buttons["Discover"].coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
        let outside = app.buttons["Account"].coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
            .withOffset(CGVector(dx: 0, dy: -180))
        first.press(forDuration: 0.5, thenDragTo: outside, withVelocity: .slow, thenHoldForDuration: 0.5)
        capture("outside-release", app: app)
        assertDestination("Account", app: app)
    }

    func testHoldUnselected() {
        let app = launch()
        app.buttons["Account"].press(forDuration: 3)
        assertDestination("Account", app: app)
        capture("held-unselected-released", app: app)
    }

    func testInteractionKeyframes() {
        let app = launch()
        continueAfterFailure = true
        capture("gesture-rest", app: app)
        let viewport = XCTAttachment(string: "{\"width\":\(app.frame.width),\"height\":\(app.frame.height)}")
        viewport.name = "gesture-viewport"
        viewport.lifetime = .keepAlways
        add(viewport)
        for (source, destination, speed) in [("Discover", "Account", 250.0), ("Account", "Discover", 1000.0),
                                             ("Discover", "Account", 1000.0), ("Account", "Discover", 250.0)] {
            XCTContext.runActivity(named: "down-0.8s-slide-\(speed)ptps-stop-idle-1.2s-up") { activity in
                let start = app.buttons[source].coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
                let end = app.buttons[destination].coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
                start.press(forDuration: 0.8, thenDragTo: end,
                            withVelocity: XCUIGestureVelocity(rawValue: speed), thenHoldForDuration: 1.2)
                Thread.sleep(forTimeInterval: 0.8)
                capture("gesture-\(speed)-released", app: app)
                assertDestination(destination, app: app)
                XCTAssertFalse(app.staticTexts["trace-error"].exists)
            }
        }
    }

    func testSurfaces() {
        for scheme in ["light", "dark"] {
            for backdrop in ["solid", "checkerboard"] {
                let app = launch(scheme: scheme, backdrop: backdrop)
                capture(scheme + "-" + backdrop, app: app)
                app.terminate()
            }
        }
    }
}

@MainActor
final class CranposeTabBarTests: TabBarTests {
    override var bundleIdentifier: String { "io.cranpose.liquid-cranpose" }
}

@MainActor
class NativeControlTests: ReferenceUITests {
    func testLightStates() { captureControls(scheme: "light") }
    func testDarkStates() { captureControls(scheme: "dark") }

    func testOtherControls() {
        for scheme in ["light", "dark"] {
            for component in ["icon-button", "search", "list-row"] {
                let app = launchControl(component, scheme: scheme)
                capture("control-\(component)-\(scheme)-0", app: app)
                print("CONTROL \(component) \(scheme): \(app.debugDescription)")
                app.terminate()
            }
        }
    }

    func testNavigationHeader() {
        for scheme in ["light", "dark"] {
            let app = launchControl("nav-bar", scheme: scheme)
            XCTAssertEqual(app.staticTexts.matching(identifier: "Library").count, 1)
            capture("control-nav-bar-\(scheme)-0", app: app)
            print("CONTROL nav-bar \(scheme): \(app.debugDescription)")
            app.terminate()
        }
    }

    func testSearchGeometryAndEditing() {
        let app = launchControl("search")
        let field = app.searchFields["Search"].firstMatch
        XCTAssertTrue(field.exists)
        XCTAssertEqual(field.frame.width, 300, accuracy: 0.5)
        XCTAssertEqual(field.frame.height, 44, accuracy: 0.5)
        field.tap()
        print("FOCUSED SEARCH: \(app.debugDescription)")
        app.typeText("Library")
        capture("search-typed", app: app)
        print("EDITED SEARCH: \(app.debugDescription)")
        XCTAssertTrue(app.descendants(matching: .any).matching(NSPredicate(format: "value == %@", "Library")).firstMatch.exists)
        app.terminate()
    }

    func launchControl(_ component: String, scheme: String = "light", backdrop: String = "solid", value: String = "0") -> XCUIApplication {
        let app = XCUIApplication(bundleIdentifier: bundleIdentifier)
        app.launchEnvironment["REFERENCE_COMPONENT"] = component
        app.launchEnvironment["REFERENCE_VALUE"] = value
        app.launchEnvironment["REFERENCE_SCHEME"] = scheme
        app.launchEnvironment["REFERENCE_BACKDROP"] = backdrop
        app.launch()
        // A modal dialog hides the screen behind it from readers; both apps
        // show its Delete button.
        let marker = ["alert", "confirmation"].contains(component)
            ? app.buttons["Delete"]
            : app.staticTexts[component == "sheet" ? "Sheet content" : "Reference control"]
        XCTAssertTrue(marker.waitForExistence(timeout: 10))
        return app
    }

    // The controls built on the shared glass: each value is a state worth
    // comparing, on a solid backdrop and on the checkerboard. One test for
    // each control keeps every test inside XCTest's two minutes.
    func testStepper() { captureStates("stepper", values: ["0", "0.5", "1"]) }
    func testProgress() { captureStates("progress", values: ["0", "0.5", "1"]) }
    func testActivity() { captureStates("activity", values: ["0", "1"]) }
    func testGauge() { captureStates("gauge", values: ["0", "0.5", "1"]) }
    func testDisclosure() { captureStates("disclosure", values: ["0", "1"]) }
    func testTextField() { captureStates("text-field", values: ["0", "1"]) }
    func testTextEditor() { captureStates("text-editor", values: ["0", "1"]) }
    func testPageControl() { captureStates("page-control", values: ["0", "2"]) }
    func testWheel() { captureStates("wheel", values: ["0", "3"]) }
    func testWheelSame() { captureStates("wheel-same", values: ["0"]) }
    func testWheelHeld() { captureStates("wheel-held", values: ["0"]) }
    func testTimeWheel() { captureStates("time", values: ["0"]) }
    func testTimeWheel12() { captureStates("time-12", values: ["0"]) }
    func testPopUp() { captureStates("pop-up", values: ["0", "3"]) }
    func testColorWell() { captureStates("color-well", values: ["0", "1"]) }
    func testAlert() { captureStates("alert", values: ["0"]) }
    func testConfirmationDialog() { captureStates("confirmation", values: ["0", "1", "2"]) }
    func testContentUnavailable() { captureStates("unavailable", values: ["0"]) }
    func testControlGroup() { captureStates("control-group", values: ["0"]) }
    func testToolbar() { captureStates("toolbar", values: ["0", "1", "2", "3"]) }
    func testFilterChip() { captureStates("filter-chip", values: ["0", "1"]) }

    // A long press on the tile opens its context menu, which the capture
    // shows at rest. Each variant's tile has its centre at the press point.
    func testContextMenu() { captureContextMenu(variant: 0, x: 201, y: 451) }
    func testContextMenuNearBottom() { captureContextMenu(variant: 1, x: 201, y: 781) }
    func testContextMenuNearLeft() { captureContextMenu(variant: 2, x: 91, y: 451) }
    func testContextMenuPreview() { captureContextMenu(variant: 3, x: 201, y: 451) }
    func testContextMenuLeftOfMiddle() { captureContextMenu(variant: 4, x: 130, y: 451) }

    private func captureContextMenu(variant: Int, x: Double, y: Double) {
        for scheme in ["light", "dark"] {
            for backdrop in ["solid", "checkerboard"] {
                let app = launchControl("context-menu", scheme: scheme, backdrop: backdrop, value: "\(variant)")
                let origin = app.coordinate(withNormalizedOffset: CGVector(dx: 0, dy: 0))
                origin.withOffset(CGVector(dx: x, dy: y)).press(forDuration: 1.2)
                Thread.sleep(forTimeInterval: 1.0)
                capture("control-context-menu-\(scheme)-\(backdrop)-\(variant)", app: app)
                app.terminate()
            }
        }
    }

    // Value 0 drags the row 200 points toward its leading edge and shows the
    // trailing actions; value 1 drags it the other way and shows Pin.
    func testSwipeActions() {
        for scheme in ["light", "dark"] {
            for backdrop in ["solid", "checkerboard"] {
                for (value, from, to) in [("0", 330.0, 130.0), ("1", 72.0, 272.0)] {
                    let app = launchControl("swipe-actions", scheme: scheme, backdrop: backdrop, value: value)
                    let origin = app.coordinate(withNormalizedOffset: CGVector(dx: 0, dy: 0))
                    origin.withOffset(CGVector(dx: from, dy: 451)).press(
                        forDuration: 0.05, thenDragTo: origin.withOffset(CGVector(dx: to, dy: 451)))
                    Thread.sleep(forTimeInterval: 1.0)
                    capture("control-swipe-actions-\(scheme)-\(backdrop)-\(value)", app: app)
                    app.terminate()
                }
            }
        }
    }

    // Each variant of the scroll edge fixture once it has settled, on the
    // solid backdrop only: the stripes cover the screen. The bottom tests take
    // the bars and owners that may show an effect at the bottom edge.
    func testScrollEdge() { captureScrollEdge(scheme: "light", variants: Array(0...7)) }
    func testDarkScrollEdge() { captureScrollEdge(scheme: "dark", variants: Array(0...7)) }
    func testScrollEdgeBottom() { captureScrollEdge(scheme: "light", variants: Array(9...13)) }
    func testDarkScrollEdgeBottom() { captureScrollEdge(scheme: "dark", variants: Array(9...13)) }

    private func captureScrollEdge(scheme: String, variants: [Int]) {
        for variant in variants {
            let app = launchControl("scroll-edge", scheme: scheme, value: "\(variant)")
            Thread.sleep(forTimeInterval: 1.0)
            capture("control-scroll-edge-\(scheme)-solid-\(variant)", app: app)
            app.terminate()
        }
    }

    func testListRowMargins() {
        capture("control-list-row-light-solid-4", app: launchControl("list-row", value: "4"))
    }

    func testListRows() {
        for scheme in ["light", "dark"] {
            for variant in 0...3 {
                let app = launchControl("list-row", scheme: scheme, value: "\(variant)")
                capture("control-list-row-\(scheme)-solid-\(variant)", app: app)
                app.terminate()
            }
        }
    }

    // The variants at rest, with no bar (0) and with the toolbar (8), and the
    // toolbar's and the tab bar's owners of the scroll view (9 and 10),
    // scrolled 200 points by a slow drag that leaves no fling, where the
    // other variants set the offset in code. The captures follow the
    // release at 0, 1, 3 and 7 seconds.
    func testScrollEdgeDragged() {
        for variant in ["0", "8", "9", "10"] {
            let app = launchControl("scroll-edge", value: variant)
            let origin = app.coordinate(withNormalizedOffset: CGVector(dx: 0, dy: 0))
            origin.withOffset(CGVector(dx: 201, dy: 600)).press(
                forDuration: 0.1, thenDragTo: origin.withOffset(CGVector(dx: 201, dy: 400)),
                withVelocity: XCUIGestureVelocity(rawValue: 200), thenHoldForDuration: 0.5)
            var waited = 0.0
            for second in [0.0, 1, 3, 7] {
                Thread.sleep(forTimeInterval: second - waited)
                waited = second
                capture("scroll-edge-dragged-\(variant)-at-\(Int(second))", app: app)
            }
            app.terminate()
        }
    }

    func testSheet() {
        for scheme in ["light", "dark"] {
            for backdrop in ["solid", "checkerboard"] {
                for value in ["0", "1"] {
                    let app = launchControl("sheet", scheme: scheme, backdrop: backdrop, value: value)
                    Thread.sleep(forTimeInterval: 1.0)
                    capture("control-sheet-\(scheme)-\(backdrop)-\(value)", app: app)
                    app.terminate()
                }
            }
        }
    }

    func testRefresh() {
        for scheme in ["light", "dark"] {
            let app = launchControl("refresh", scheme: scheme)
            Thread.sleep(forTimeInterval: 1.0)
            capture("control-refresh-\(scheme)-solid-0", app: app)
            app.terminate()
        }
    }

    func testDate() { captureStates("date", values: ["0"]) }

    func testStatusBarIcons() throws {
        // On a mid-gray backdrop both white (light) and black (dark) status bar
        // glyphs stand out from the background, so neither can match by hiding.
        for (scheme, expectLight) in [("dark", true), ("light", false)] {
            let app = launchControl("button", scheme: scheme, backdrop: "gray-0.5")
            Thread.sleep(forTimeInterval: 0.5)
            try assertStatusBarGlyphs(in: app, expectLight: expectLight, label: scheme)
            capture("status-bar-\(scheme)", app: app)
            app.terminate()
        }
    }

    func assertStatusBarGlyphs(in app: XCUIApplication, expectLight: Bool, label: String) throws {
        let image = try XCTUnwrap(app.screenshot().image.cgImage)
        let data = try XCTUnwrap(image.dataProvider?.data) as Data
        XCTAssertEqual(image.bitsPerComponent, 8)
        XCTAssertTrue([24, 32].contains(image.bitsPerPixel))
        let stride = image.bitsPerPixel / 8
        let firstAlpha = [CGImageAlphaInfo.first, .premultipliedFirst, .noneSkipFirst].contains(image.alphaInfo)
        let little = image.bitmapInfo.contains(.byteOrder32Little)
        let colorStart = stride == 4 && firstAlpha != little ? 1 : 0
        let scale = CGFloat(image.width) / app.frame.width
        let regions: [(String, CGRect)] = [
            ("clock", CGRect(x: 40, y: 10, width: 70, height: 35)),
            ("indicators", CGRect(x: 275, y: 10, width: 110, height: 35)),
        ]
        for (regionName, rect) in regions {
            let left = max(0, Int(rect.minX * scale))
            let right = min(image.width, Int(rect.maxX * scale))
            let top = max(0, Int(rect.minY * scale))
            let bottom = min(image.height, Int(rect.maxY * scale))
            var lightPixels = 0
            var darkPixels = 0
            for y in top..<bottom {
                for x in left..<right {
                    let offset = y * image.bytesPerRow + x * stride + colorStart
                    let c0 = data[offset]
                    let c1 = data[offset + 1]
                    let c2 = data[offset + 2]
                    if c0 > 200 && c1 > 200 && c2 > 200 {
                        lightPixels += 1
                    } else if c0 < 60 && c1 < 60 && c2 < 60 {
                        darkPixels += 1
                    }
                }
            }
            if expectLight {
                XCTAssertGreaterThan(
                    lightPixels, 50,
                    "\(label) \(regionName): expected light status bar glyphs, got light=\(lightPixels) dark=\(darkPixels)"
                )
                XCTAssertEqual(
                    darkPixels, 0,
                    "\(label) \(regionName): expected no dark status bar glyphs, got light=\(lightPixels) dark=\(darkPixels)"
                )
            } else {
                XCTAssertGreaterThan(
                    darkPixels, 50,
                    "\(label) \(regionName): expected dark status bar glyphs, got light=\(lightPixels) dark=\(darkPixels)"
                )
                XCTAssertEqual(
                    lightPixels, 0,
                    "\(label) \(regionName): expected no light status bar glyphs, got light=\(lightPixels) dark=\(darkPixels)"
                )
            }
        }
    }

    private func captureStates(_ component: String, values: [String]) {
        for scheme in ["light", "dark"] {
            for backdrop in ["solid", "checkerboard"] {
                for value in values {
                    let app = launchControl(component, scheme: scheme, backdrop: backdrop, value: value)
                    let name = "control-\(component)-\(scheme)-\(backdrop)-\(value.replacingOccurrences(of: ".", with: "p"))"
                    capture(name, app: app)
                    app.terminate()
                }
            }
        }
    }

    func testCheckerboardSurfaces() {
        for scheme in ["light", "dark"] {
            for component in ["button", "prominent-button", "card"] {
                let app = launchControl(component, scheme: scheme, backdrop: "checkerboard")
                capture("control-\(component)-\(scheme)-checkerboard-0", app: app)
                app.terminate()
            }
        }
    }

    // The faces of a surface over flat colors, which give its tone.
    func testLightCardTones() { captureTones("card", scheme: "light") }
    func testDarkCardTones() { captureTones("card", scheme: "dark") }
    func testLightSearchTones() { captureTones("search", scheme: "light") }
    func testDarkSearchTones() { captureTones("search", scheme: "dark") }
    func testDarkButtonTones() { captureTones("button", scheme: "dark") }
    func testDarkProminentTones() { captureTones("prominent-button", scheme: "dark") }

    // The alert on a plain screen, one with three actions and the field over
    // the checkerboard.
    func testAlertsAndFields() {
        for (component, backdrop, value) in [("alert", "solid", "0"), ("alert", "solid", "2"),
                                             ("confirmation", "solid", "0"),
                                             ("search", "checkerboard", "0")] {
            for scheme in ["light", "dark"] {
                let app = launchControl(component, scheme: scheme, backdrop: backdrop, value: value)
                capture("control-\(component)-\(scheme)-\(backdrop)-\(value)", app: app)
                app.terminate()
            }
        }
    }

    private func captureTones(_ component: String, scheme: String) {
        for backdrop in ["gray-0", "gray-0.25", "gray-0.5", "gray-0.75", "gray-1",
                         "rgb-1,0.23,0.19", "rgb-0.2,0.78,0.35", "rgb-0,0.48,1"] {
            let app = launchControl(component, scheme: scheme, backdrop: backdrop)
            capture("control-\(component)-\(scheme)-\(backdrop)-0", app: app)
            app.terminate()
        }
    }

    func testOpenMenu() {
        checkOpenMenu(scheme: "light")
    }

    func testDarkOpenMenu() {
        checkOpenMenu(scheme: "dark")
    }

    private func checkOpenMenu(scheme: String) {
        let app = launchControl("menu", scheme: scheme)
        app.buttons["Options"].tap()
        XCTAssertTrue(app.buttons["Copy"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["Share"].exists)
        XCTAssertTrue(app.buttons["Delete"].exists)
        waitForSettledMenu(app)
        capture("control-menu-\(scheme)-open", app: app)
        let copy = app.buttons["Copy"].frame
        let delete = app.buttons["Delete"].frame
        XCTAssertGreaterThan(copy.minY, delete.maxY)
        XCTAssertEqual(copy.midX, app.frame.midX, accuracy: 0.5)
        XCTAssertEqual(copy.width, 250, accuracy: 0.5)
        XCTAssertEqual(copy.height, 42, accuracy: 0.5)
        app.terminate()
    }

    // The pull-down menu open over the checkerboard, where its glass shows
    // what it blurs and saturates.
    func testCheckerboardOpenMenu() {
        for scheme in ["light", "dark"] {
            let app = launchControl("menu", scheme: scheme, backdrop: "checkerboard")
            app.buttons["Options"].tap()
            XCTAssertTrue(app.buttons["Copy"].waitForExistence(timeout: 5))
            waitForSettledMenu(app)
            capture("control-menu-\(scheme)-checkerboard-open", app: app)
            app.terminate()
        }
    }

    func testGroupedMenu() {
        checkGroupedMenu(scheme: "light")
    }

    func testDarkGroupedMenu() {
        checkGroupedMenu(scheme: "dark")
    }

    private func checkGroupedMenu(scheme: String) {
        let app = launchControl("menu", scheme: scheme, value: "1")
        app.buttons["Options"].tap()
        XCTAssertTrue(app.buttons["Copy"].waitForExistence(timeout: 5))
        waitForSettledMenu(app)
        capture("control-menu-\(scheme)-grouped", app: app)
        XCTAssertLessThan(app.staticTexts["Danger"].frame.minY, app.buttons["Cancel"].frame.minY)
        XCTAssertLessThan(app.staticTexts["Document"].frame.minY, app.buttons["Share"].frame.minY)
        XCTAssertLessThan(app.buttons["Cancel"].frame.minY, app.buttons["Delete"].frame.minY)
        XCTAssertLessThan(app.buttons["Share"].frame.minY, app.buttons["Copy"].frame.minY)
        app.terminate()
    }

    private func waitForSettledMenu(_ app: XCUIApplication) {
        var previous = CGRect.null
        let settled = NSPredicate { _, _ in
            let frame = app.buttons["Copy"].frame
            let unchanged = frame == previous
            previous = frame
            return unchanged && abs(frame.width - 250) <= 0.5 && abs(frame.height - 42) <= 0.5
        }
        expectation(for: settled, evaluatedWith: app)
        waitForExpectations(timeout: 3)
    }

    func testSelectionInteractions() {
        let toggle = launchControl("toggle")
        let enabled = toggle.descendants(matching: .any).matching(NSPredicate(format: "label == %@", "Enabled")).firstMatch
        XCTAssertTrue(enabled.exists)
        XCTAssertTrue(["0", "off"].contains(enabled.value as? String ?? ""))
        enabled.tap()
        XCTAssertTrue(eventually(enabled, NSPredicate(format: "value IN %@", ["1", "on"])))
        toggle.terminate()
        let segmented = launchControl("segmented")
        segmented.buttons["Saved"].tap()
        XCTAssertTrue(eventually(segmented.buttons["Saved"], NSPredicate(format: "isSelected == true")))
        waitForStableControl(segmented)
        capture("control-segmented-light-2", app: segmented)
        segmented.terminate()
    }

    private func waitForStableControl(_ app: XCUIApplication) {
        var previous: Data?
        let settled = NSPredicate { _, _ in
            let pixels = app.screenshot().pngRepresentation
            let unchanged = pixels == previous
            previous = pixels
            return unchanged
        }
        expectation(for: settled, evaluatedWith: app)
        waitForExpectations(timeout: 5)
    }

    func testSliderDrag() {
        let app = launchControl("slider", scheme: "dark", value: "0.5")
        let origin = app.coordinate(withNormalizedOffset: .zero)
        let start = origin.withOffset(CGVector(dx: 201, dy: 451))
        let end = origin.withOffset(CGVector(dx: 280, dy: 451))
        start.press(forDuration: 1.0, thenDragTo: end,
                    withVelocity: XCUIGestureVelocity(rawValue: 80),
                    thenHoldForDuration: 1.0)
        capture("slider-drag-release", app: app)
        app.terminate()
    }

    func testControlGeometry() {
        for (component, label, width, height) in [
            ("segmented", "All", 100.0, 32.0),
            ("button", "Continue", 108.7, 50.3),
            ("prominent-button", "Continue", 108.7, 50.3),
            ("chip", "Unread", 70.0, 28.0),
            ("menu", "Options", 84.0, 34.3)
        ] {
            let app = launchControl(component)
            let button = app.buttons[label].firstMatch
            XCTAssertTrue(button.exists)
            capture("geometry-\(component)", app: app)
            XCTAssertEqual(button.frame.width, width, accuracy: 0.5, component)
            XCTAssertEqual(button.frame.height, height, accuracy: 0.5, component)
            app.terminate()
        }
    }

    private func captureControls(scheme: String) {
        for component in ["slider", "toggle", "segmented", "button", "prominent-button", "chip", "card", "menu"] {
            let values = component == "slider" ? ["0", "0.5", "1"] : component == "toggle" ? ["0", "1"] : ["0"]
            for value in values {
                let app = launchControl(component, scheme: scheme, value: value)
                capture("control-\(component)-\(scheme)-\(value.replacingOccurrences(of: ".", with: "p"))", app: app)
                app.terminate()
            }
        }
    }
}

@MainActor
final class CranposeControlTests: NativeControlTests {
    override var bundleIdentifier: String { "io.cranpose.liquid-cranpose" }

    func testStatusBarIconsLiveSwitch() throws {
        let app = launchControl("status-bar", scheme: "dark", backdrop: "gray-0.5")
        Thread.sleep(forTimeInterval: 0.5)
        try assertStatusBarGlyphs(in: app, expectLight: true, label: "initial-light")

        let darkButton = app.buttons["Dark icons"].firstMatch
        XCTAssertTrue(darkButton.waitForExistence(timeout: 5))
        darkButton.tap()
        Thread.sleep(forTimeInterval: 0.5)
        try assertStatusBarGlyphs(in: app, expectLight: false, label: "switched-dark")

        let lightButton = app.buttons["Light icons"].firstMatch
        XCTAssertTrue(lightButton.waitForExistence(timeout: 5))
        lightButton.tap()
        Thread.sleep(forTimeInterval: 0.5)
        try assertStatusBarGlyphs(in: app, expectLight: true, label: "switched-light")

        darkButton.tap()
        Thread.sleep(forTimeInterval: 0.5)
        try assertStatusBarGlyphs(in: app, expectLight: false, label: "before-worker-light")

        let workerButton = app.buttons["Worker light"].firstMatch
        XCTAssertTrue(workerButton.waitForExistence(timeout: 5))
        workerButton.tap()
        Thread.sleep(forTimeInterval: 0.5)
        try assertStatusBarGlyphs(in: app, expectLight: true, label: "worker-light")
        app.terminate()
    }
}

@MainActor
final class NativeContactFilterTests: XCTestCase {
    private func capture(at time: Double, drag: Bool = false) {
        let app = XCUIApplication(bundleIdentifier: "io.cranpose.liquid-reference")
        app.launchEnvironment["REFERENCE_CONTACT_FILTER_TIME"] = String(time)
        app.launch()
        XCTAssertTrue(app.buttons["Discover"].waitForExistence(timeout: 10))
        if drag {
            app.buttons["Discover"].press(forDuration: 0.8, thenDragTo: app.buttons["Account"],
                                          withVelocity: XCUIGestureVelocity(rawValue: 1000), thenHoldForDuration: 1.2)
        } else {
            app.buttons["Discover"].press(forDuration: time + 0.4)
        }
        XCTAssertFalse(app.staticTexts["trace-error"].exists)
    }

    func test025() { capture(at: 0.025) }
    func test050() { capture(at: 0.050) }
    func test075() { capture(at: 0.075) }
    func test100() { capture(at: 0.100) }
    func test150() { capture(at: 0.150) }
    func test200() { capture(at: 0.200) }
    func test300() { capture(at: 0.300) }
    func test500() { capture(at: 0.500) }
    func test1000() { capture(at: 1.000) }
    func testFastDrag() { capture(at: 0.980, drag: true) }
    func testFastRebound() { capture(at: 1.400, drag: true) }
}

@MainActor
final class NativeContentTests: XCTestCase {
    func testCaptureVibrancyBackdrop() {
        let app = XCUIApplication(bundleIdentifier: "io.cranpose.liquid-reference")
        app.launchEnvironment["REFERENCE_EXPORT_CONTENT"] = "1"
        app.launchEnvironment["REFERENCE_HIDE_CONTENT"] = "1"
        app.launch()
        XCTAssertTrue(app.buttons["Discover"].waitForExistence(timeout: 10))
        let before = XCTAttachment(screenshot: app.screenshot())
        before.name = "vibrancy-content"
        before.lifetime = .keepAlways
        add(before)
        app.buttons["Discover"].tap()
        let settled = NSPredicate(format: "label == %@", "Settled · trace saved")
        expectation(for: settled, evaluatedWith: app.staticTexts["touch-phase"])
        waitForExpectations(timeout: 10)
        XCTAssertFalse(app.staticTexts["trace-error"].exists)
        let after = XCTAttachment(screenshot: app.screenshot())
        after.name = "vibrancy-backdrop"
        after.lifetime = .keepAlways
        add(after)
    }

    func testExportNativeContent() {
        let app = XCUIApplication(bundleIdentifier: "io.cranpose.liquid-reference")
        app.launchEnvironment["REFERENCE_EXPORT_CONTENT"] = "1"
        app.launch()
        XCTAssertTrue(app.buttons["Discover"].waitForExistence(timeout: 10))
        app.buttons["Discover"].tap()
        XCTAssertFalse(app.staticTexts["trace-error"].exists)
    }
}

@MainActor
class OpticalProbeTests: XCTestCase {
    var scheme: String { "light" }
    var wavePeriod: Double { 128 }
    var isolatesChannels: Bool { false }
    var isolatesLayers: Bool { false }
    var exposesSDF: Bool { false }
    var isolatesMonochrome: Bool { false }
    var count: Int { isolatesChannels ? 24 : isolatesLayers ? 12 : exposesSDF ? 18 : isolatesMonochrome ? 8 : 35 }

    func capture(_ indices: Range<Int>, kernel: String = "none") {
        let count: Int
        switch kernel {
        case "none": count = self.count
        case "contact-step", "pane-image": count = 10
        case "adaptive-flat": count = 7
        case "background-opacity": count = 6
        case "resting-blur": count = 4
        case "glow-mask", "lens-shadow", "inner-shadow": count = 2
        default: count = 8
        }
        continueAfterFailure = false
        let app = XCUIApplication(bundleIdentifier: "io.cranpose.liquid-reference")
        app.launchEnvironment["REFERENCE_SCHEME"] = scheme
        app.launchEnvironment["REFERENCE_OPTICAL_PROBES"] = "1"
        app.launchEnvironment["REFERENCE_OPTICAL_INDEX"] = String(indices.lowerBound)
        app.launchEnvironment["REFERENCE_OPTICAL_CHANNELS"] = isolatesChannels ? "1" : "0"
        app.launchEnvironment["REFERENCE_OPTICAL_LAYERS"] = isolatesLayers ? "1" : "0"
        app.launchEnvironment["REFERENCE_OPTICAL_SDF"] = exposesSDF ? "1" : "0"
        app.launchEnvironment["REFERENCE_OPTICAL_MONOCHROME"] = isolatesMonochrome ? "1" : "0"
        app.launchEnvironment["REFERENCE_OPTICAL_KERNEL"] = kernel
        app.launchEnvironment["REFERENCE_OPTICAL_PERIOD"] = String(wavePeriod)
        app.launchEnvironment["REFERENCE_EXPORT_CONTENT"] = "1"
        app.launchEnvironment["REFERENCE_HIDE_CONTENT"] = "1"
        app.launch()
        XCTAssertTrue(app.buttons["Account"].waitForExistence(timeout: 10))
        XCTAssertTrue(app.staticTexts["optical-probe"].waitForExistence(timeout: 5))
        for index in indices {
            if index != indices.lowerBound {
                app.buttons["Discover"].tap()
                app.buttons["Next optical probe"].tap()
            }
            XCTAssertEqual(app.staticTexts["optical-probe"].label, "Optical probe \(index + 1)/\(count) ready")
            Thread.sleep(forTimeInterval: 0.8)
            app.buttons["Account"].press(forDuration: 3.5)
            XCTAssertEqual(app.staticTexts["optical-probe"].label, "Optical probe \(index + 1)/\(count) captured")
            XCTAssertFalse(app.staticTexts["trace-error"].exists)
            Thread.sleep(forTimeInterval: 2.0)
            let pixels = XCTAttachment(screenshot: app.screenshot())
            pixels.name = "optical-probe-\(index)"
            pixels.lifetime = .keepAlways
            add(pixels)
        }
    }

}

@MainActor
final class NativeRestingBlurTests: OpticalProbeTests {
    func testKernel() {
        for index in 0..<4 { capture(index..<(index + 1), kernel: "resting-blur") }
    }
}

@MainActor
final class NativeOpticsTests: OpticalProbeTests {
    func testProbeGroup0() { capture(0..<5) }
    func testProbeGroup1() { capture(5..<10) }
    func testProbeGroup2() { capture(10..<15) }
    func testProbeGroup3() { capture(15..<20) }
    func testProbeGroup4() { capture(20..<25) }
    func testProbeGroup5() { capture(25..<30) }
    func testProbeGroup6() { capture(30..<35) }
}

@MainActor
final class NativeMonochromeOpticsTests: OpticalProbeTests {
    override var isolatesMonochrome: Bool { true }

    func testHorizontal() { capture(0..<4) }
    func testVertical() { capture(4..<8) }
}

@MainActor
final class NativeBackgroundOpacityTests: OpticalProbeTests {
    func testOpacity() { capture(0..<6, kernel: "background-opacity") }
}

@MainActor
final class NativeKernelOpticsTests: OpticalProbeTests {
    func testForegroundX0() { capture(0..<1, kernel: "foreground-wave") }
    func testForegroundX1() { capture(1..<2, kernel: "foreground-wave") }
    func testForegroundX2() { capture(2..<3, kernel: "foreground-wave") }
    func testForegroundX3() { capture(3..<4, kernel: "foreground-wave") }
    func testForegroundY0() { capture(4..<5, kernel: "foreground-wave") }
    func testForegroundY1() { capture(5..<6, kernel: "foreground-wave") }
    func testForegroundY2() { capture(6..<7, kernel: "foreground-wave") }
    func testForegroundY3() { capture(7..<8, kernel: "foreground-wave") }
    func testSpectralStepX0() { capture(0..<1, kernel: "foreground-step") }
    func testSpectralStepX1() { capture(1..<2, kernel: "foreground-step") }
    func testSpectralStepX2() { capture(2..<3, kernel: "foreground-step") }
    func testSpectralStepX3() { capture(3..<4, kernel: "foreground-step") }
    func testSpectralStepY0() { capture(4..<5, kernel: "foreground-step") }
    func testSpectralStepY1() { capture(5..<6, kernel: "foreground-step") }
    func testSpectralStepY2() { capture(6..<7, kernel: "foreground-step") }
    func testSpectralStepY3() { capture(7..<8, kernel: "foreground-step") }
    func testBackgroundX0() { capture(0..<1, kernel: "background-wave") }
    func testBackgroundX1() { capture(1..<2, kernel: "background-wave") }
    func testBackgroundX2() { capture(2..<3, kernel: "background-wave") }
    func testBackgroundX3() { capture(3..<4, kernel: "background-wave") }
    func testBackgroundY0() { capture(4..<5, kernel: "background-wave") }
    func testBackgroundY1() { capture(5..<6, kernel: "background-wave") }
    func testBackgroundY2() { capture(6..<7, kernel: "background-wave") }
    func testBackgroundY3() { capture(7..<8, kernel: "background-wave") }
}

@MainActor
final class NativeInnerShadowOpticsTests: OpticalProbeTests {
    func test0() { capture(0..<1, kernel: "inner-shadow") }
    func test1() { capture(1..<2, kernel: "inner-shadow") }
}

@MainActor
class NativeAdaptiveOpticsTests: OpticalProbeTests {
    func test0() { capture(0..<1, kernel: "adaptive-flat") }
    func test1() { capture(1..<2, kernel: "adaptive-flat") }
    func test2() { capture(2..<3, kernel: "adaptive-flat") }
    func test3() { capture(3..<4, kernel: "adaptive-flat") }
    func test4() { capture(4..<5, kernel: "adaptive-flat") }
    func test5() { capture(5..<6, kernel: "adaptive-flat") }
    func test6() { capture(6..<7, kernel: "adaptive-flat") }
}

@MainActor
final class NativeDarkAdaptiveOpticsTests: NativeAdaptiveOpticsTests {
    override var scheme: String { "dark" }
}

@MainActor
class NativeAdaptiveBoundaryTests: OpticalProbeTests {
    var boundaryKernel: String { "adaptive-boundaries" }
    func testLower() { capture(0..<4, kernel: boundaryKernel) }
    func testUpper() { capture(4..<8, kernel: boundaryKernel) }
}

@MainActor
final class NativeDarkAdaptiveBoundaryTests: NativeAdaptiveBoundaryTests {
    override var scheme: String { "dark" }
}

@MainActor
class NativeFineAdaptiveBoundaryTests: NativeAdaptiveBoundaryTests {
    override var boundaryKernel: String { "adaptive-boundaries-fine" }
}

@MainActor
final class NativeDarkFineAdaptiveBoundaryTests: NativeFineAdaptiveBoundaryTests {
    override var scheme: String { "dark" }
}

@MainActor
final class NativeContactKernelOpticsTests: OpticalProbeTests {
    func testX000() { capture(0..<1, kernel: "contact-step") }
    func testY000() { capture(1..<2, kernel: "contact-step") }
    func testX025() { capture(2..<3, kernel: "contact-step") }
    func testY025() { capture(3..<4, kernel: "contact-step") }
    func testX050() { capture(4..<5, kernel: "contact-step") }
    func testY050() { capture(5..<6, kernel: "contact-step") }
    func testX075() { capture(6..<7, kernel: "contact-step") }
    func testY075() { capture(7..<8, kernel: "contact-step") }
    func testX100() { capture(8..<9, kernel: "contact-step") }
    func testY100() { capture(9..<10, kernel: "contact-step") }
}

@MainActor
class NativePaneKernelOpticsTests: OpticalProbeTests {
    func testX0() { capture(0..<1, kernel: "pane-wave") }
    func testX1() { capture(1..<2, kernel: "pane-wave") }
    func testX2() { capture(2..<3, kernel: "pane-wave") }
    func testX3() { capture(3..<4, kernel: "pane-wave") }
    func testY0() { capture(4..<5, kernel: "pane-wave") }
    func testY1() { capture(5..<6, kernel: "pane-wave") }
    func testY2() { capture(6..<7, kernel: "pane-wave") }
    func testY3() { capture(7..<8, kernel: "pane-wave") }
}

@MainActor
final class NativePaneFineKernelOpticsTests: NativePaneKernelOpticsTests {
    override var wavePeriod: Double { 32 }
}

@MainActor
final class NativeContentKernelOpticsTests: OpticalProbeTests {
    func testX0() { capture(0..<1, kernel: "content-wave") }
    func testX1() { capture(1..<2, kernel: "content-wave") }
    func testX2() { capture(2..<3, kernel: "content-wave") }
    func testX3() { capture(3..<4, kernel: "content-wave") }
    func testY0() { capture(4..<5, kernel: "content-wave") }
    func testY1() { capture(5..<6, kernel: "content-wave") }
    func testY2() { capture(6..<7, kernel: "content-wave") }
    func testY3() { capture(7..<8, kernel: "content-wave") }
}

@MainActor
final class NativeChannelOpticsTests: OpticalProbeTests {
    override var isolatesChannels: Bool { true }

    func testRedHorizontal() { capture(0..<4) }
    func testRedVertical() { capture(4..<8) }
    func testGreenHorizontal() { capture(8..<12) }
    func testGreenVertical() { capture(12..<16) }
    func testBlueHorizontal() { capture(16..<20) }
    func testBlueVertical() { capture(20..<24) }
}

@MainActor
final class NativeLayerOpticsTests: OpticalProbeTests {
    override var isolatesLayers: Bool { true }

    func testBaseline() { capture(0..<1) }
    func testInitialWarp() { capture(1..<2) }
    func testLiftedWarp() { capture(2..<3) }
    func testContentWarp() { capture(3..<4) }
    func testChromaticForeground() { capture(4..<5) }
    func testHighlight() { capture(5..<6) }
    func testGlobalGlow() { capture(6..<7) }
    func testLocalGlow() { capture(7..<8) }
    func testLensBackgroundWarp() { capture(8..<9) }
    func testPaneHighlight() { capture(9..<10) }
    func testPaneHighlightAndGlobal() { capture(10..<11) }
    func testInnerShadow() { capture(11..<12) }
}

@MainActor
final class NativeSDFOpticsTests: OpticalProbeTests {
    override var exposesSDF: Bool { true }

    func testInitialBlack() { capture(0..<1) }
    func testInitialWhite() { capture(1..<2) }
    func testLiftedBlack() { capture(2..<3) }
    func testLiftedWhite() { capture(3..<4) }
    func testContentBlack() { capture(4..<5) }
    func testContentWhite() { capture(5..<6) }
    func testHighlightBlack() { capture(6..<7) }
    func testHighlightWhite() { capture(7..<8) }
    func testBackgroundBlack() { capture(8..<9) }
    func testBackgroundWhite() { capture(9..<10) }
    func testForegroundBlack() { capture(10..<11) }
    func testForegroundWhite() { capture(11..<12) }
    func testPaneHighlightBlack() { capture(12..<13) }
    func testPaneHighlightWhite() { capture(13..<14) }
    func testPaneHighlightTallBlack() { capture(14..<15) }
    func testPaneHighlightTallWhite() { capture(15..<16) }
    func testLensHighlightTallBlack() { capture(16..<17) }
    func testLensHighlightTallWhite() { capture(17..<18) }
}

@MainActor
final class NativeGlowMaskTests: OpticalProbeTests {
    func testContactOpacity() { capture(0..<1, kernel: "glow-mask") }
    func testUnitOpacity() { capture(1..<2, kernel: "glow-mask") }
}

@MainActor
final class NativeLensShadowOpticsTests: OpticalProbeTests {
    func testBaseline() { capture(0..<1, kernel: "lens-shadow") }
    func testWithoutShadow() { capture(1..<2, kernel: "lens-shadow") }
}

@MainActor
final class NativePaneImageOpticsTests: OpticalProbeTests {
    func test0() { capture(0..<1, kernel: "pane-image") }
    func test1() { capture(1..<2, kernel: "pane-image") }
    func test2() { capture(2..<3, kernel: "pane-image") }
    func test3() { capture(3..<4, kernel: "pane-image") }
    func test4() { capture(4..<5, kernel: "pane-image") }
    func test5() { capture(5..<6, kernel: "pane-image") }
    func test6() { capture(6..<7, kernel: "pane-image") }
    func test7() { capture(7..<8, kernel: "pane-image") }
    func test8() { capture(8..<9, kernel: "pane-image") }
    func test9() { capture(9..<10, kernel: "pane-image") }
}
