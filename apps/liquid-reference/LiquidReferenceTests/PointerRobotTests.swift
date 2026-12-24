import XCTest

/// A mouse or a trackpad on an iPad. An iPhone has no pointer.
@MainActor
final class PointerRobotTests: RobotTestCase {
    /// On an iPad the left button of a mouse presses a control. The right one presses none, and
    /// neither does a click with Control held.
    func testContextClickPressesNoControl() {
        let app = launch()
        defer { capture(app, "context-click") }
        let increase = app.buttons["Increase"]
        increase.rightClick()
        XCUIElement.perform(withKeyModifiers: .control) { increase.click() }
        XCTAssertFalse(named("Action count: 1", in: app).waitForExistence(timeout: 2))
        increase.click()
        XCTAssertTrue(named("Action count: 1", in: app).waitForExistence(timeout: 5))
    }
}
