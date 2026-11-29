import Cocoa
import FlutterMacOS

/// The window every desktop app opens: 1280 x 820 points of content, titled
/// after the screen in `PERF_SCENARIO`, as `desktop.py` measures it.
class MainFlutterWindow: NSWindow {
  override func awakeFromNib() {
    let flutterViewController = FlutterViewController()
    self.contentViewController = flutterViewController
    let environment = ProcessInfo.processInfo.environment
    if let title = environment["PERF_TITLE"], !title.isEmpty {
      self.title = title
    } else {
      let layout: String
      switch environment["PERF_SCENARIO"] {
      case "wall": layout = "Still wall"
      case "patchwork": layout = "Patchwork"
      default: layout = "Gauntlet"
      }
      let tier = Int(environment["PERF_TIER"] ?? "") ?? 5
      self.title = "Flutter · \(layout) · tier \(tier)"
    }
    self.setContentSize(NSSize(width: 1280, height: 820))
    self.styleMask.remove(.resizable)

    RegisterGeneratedPlugins(registry: flutterViewController)

    super.awakeFromNib()
  }
}
