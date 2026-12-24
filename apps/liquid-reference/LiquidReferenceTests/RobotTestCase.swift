import UIKit
import XCTest

/// Starts the demo on one of its robot screens, finds its parts and keeps pictures of it.
@MainActor
class RobotTestCase: XCTestCase {
    func launch(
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

    func named(_ name: String, in app: XCUIApplication) -> XCUIElement {
        app.descendants(matching: .any).matching(NSPredicate(format: "label == %@", name)).firstMatch
    }

    func capture(_ app: XCUIApplication, _ name: String) {
        for attachment in [XCTAttachment(screenshot: app.screenshot()), XCTAttachment(string: app.debugDescription)] {
            attachment.name = name
            attachment.lifetime = .keepAlways
            add(attachment)
        }
    }

    /// The screen below the status bar, whose clock changes, as PNG data.
    func content(_ app: XCUIApplication) -> Data? {
        guard let image = app.screenshot().image.cgImage else { return nil }
        let top = image.height / 8
        let below = CGRect(x: 0, y: top, width: image.width, height: image.height - top)
        return image.cropping(to: below).flatMap { UIImage(cgImage: $0).pngData() }
    }

    /// Whether the screen below the status bar holds more than a background within ninety seconds.
    func drawsScreen(_ app: XCUIApplication) -> Bool {
        let deadline = Date().addingTimeInterval(90)
        repeat {
            if holdsContent(app) { return true }
            RunLoop.current.run(until: Date().addingTimeInterval(0.25))
        } while Date() < deadline
        return false
    }

    /// Whether the screen below the status bar shows more than a handful of colors.
    func holdsContent(_ app: XCUIApplication) -> Bool {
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
    func drawsChange(from previous: Data?, in app: XCUIApplication) -> Bool {
        let deadline = Date().addingTimeInterval(5)
        repeat {
            if content(app) != previous { return true }
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
        } while Date() < deadline
        return false
    }
}
