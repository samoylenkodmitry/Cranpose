// Run on the benchmark Mac while nothing measures there.
// swift tests/display_cover.swift /path/to/FrameCount.app
//
// The cover lies over the windows of every other app, takes no focus, leaves
// the display quiet and ends with the process that it was opened for, however
// that process ends.
import AppKit
import Foundation

struct Reading: Decodable {
    let fps: Double
}

struct Failure: Error, CustomStringConvertible {
    let description: String
}

func expect(_ holds: Bool, _ claim: String) throws {
    guard holds else { throw Failure(description: "not so: \(claim)") }
    print("ok: \(claim)")
}

func opened(_ app: URL, _ arguments: [String]) throws -> Process {
    let open = Process()
    open.executableURL = URL(fileURLWithPath: "/usr/bin/open")
    open.arguments = ["-g", "-W", "-n", app.path, "--args"] + arguments
    try open.run()
    return open
}

/// The windows at the level of the apps' own, the topmost first.
func windows() -> [(owner: String, pid: pid_t, frame: CGRect)] {
    let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
    return (list as? [[String: Any]] ?? []).compactMap { window in
        guard window[kCGWindowLayer as String] as? Int == 0,
              let owner = window[kCGWindowOwnerName as String] as? String,
              let pid = window[kCGWindowOwnerPID as String] as? pid_t,
              let bounds = window[kCGWindowBounds as String] as? [String: Any],
              let frame = CGRect(dictionaryRepresentation: bounds as CFDictionary) else { return nil }
        return (owner, pid, frame)
    }
}

func cover() -> pid_t? {
    windows().first { $0.owner == "FrameCount" && $0.frame == CGDisplayBounds(CGMainDisplayID()) }?.pid
}

func comes(within seconds: Double, _ holds: () -> Bool) -> Bool {
    let deadline = Date(timeIntervalSinceNow: seconds)
    while Date() < deadline {
        if holds() { return true }
        Thread.sleep(forTimeInterval: 0.1)
    }
    return holds()
}

func ambientFps(_ app: URL) throws -> Double {
    let output = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".json")
    defer { try? FileManager.default.removeItem(at: output) }
    try opened(app, ["--ambient", output.path, "--seconds", "3"]).waitUntilExit()
    return try JSONDecoder().decode(Reading.self, from: Data(contentsOf: output)).fps
}

func checkCover(_ app: URL) throws {
    print("composites a second before the cover: \(try ambientFps(app))")
    let front = NSWorkspace.shared.frontmostApplication?.processIdentifier
    let owner = Process()
    owner.executableURL = URL(fileURLWithPath: "/bin/sleep")
    owner.arguments = ["60"]
    try owner.run()
    defer { owner.terminate() }
    let report = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".json")
    defer { try? FileManager.default.removeItem(at: report) }
    let open = try opened(app, ["--cover", String(owner.processIdentifier), "--out", report.path])
    try expect(comes(within: 10) { FileManager.default.fileExists(atPath: report.path) }, "the cover says it is up")
    try expect(cover() != nil, "a window covers the main display")
    try expect(windows().first?.pid == cover(), "it lies above every other window")
    try expect(NSWorkspace.shared.frontmostApplication?.processIdentifier == front, "the app in front stays in front")
    // A notification moves the display for a second or two: the harness reads
    // three times as well.
    var fps = try ambientFps(app)
    for _ in 1...2 where fps > 5 { fps = try ambientFps(app) }
    try expect(fps <= 5, "the display is quiet: \(fps) composites a second")
    kill(owner.processIdentifier, SIGKILL)
    try expect(comes(within: 5) { cover() == nil }, "the cover ends with a killed owner")
    try expect(comes(within: 5) { !open.isRunning }, "its process ends too")
}

do {
    guard CommandLine.arguments.count == 2 else {
        fputs("Usage: swift display_cover.swift /path/to/FrameCount.app\n", stderr)
        exit(2)
    }
    try checkCover(URL(fileURLWithPath: CommandLine.arguments[1]))
} catch {
    fputs("\(error)\n", stderr)
    exit(1)
}
