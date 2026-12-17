import Cocoa
import FlutterMacOS

class MainFlutterWindow: NSWindow {
  // The app's header is the title bar (lib/src/ui/title_bar.dart): 48 px tall (Sizes.header), the
  // traffic lights centred in it, the first one 16 px from the edge (WindowChrome.lightsRoom
  // leaves them their room).
  private let barHeight: CGFloat = 48
  private let lightsLeft: CGFloat = 16
  private var placingLights = false

  override func awakeFromNib() {
    let flutterViewController = FlutterViewController()
    self.contentViewController = flutterViewController
    // the faceplate wants room: 1480 x 960 where the screen has it
    let visible = NSScreen.main?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1480, height: 960)
    let size = NSSize(width: min(1480, visible.width), height: min(960, visible.height))
    self.setFrame(NSRect(x: visible.midX - size.width / 2, y: visible.midY - size.height / 2, width: size.width, height: size.height), display: true)
    self.minSize = NSSize(width: 1000, height: 700)
    self.title = "Striso Live"
    // a transparent, full-size title bar from the start (the app asks for the same through
    // window_manager once it runs): the content is never seen under a system title bar
    self.titlebarAppearsTransparent = true
    self.titleVisibility = .hidden
    self.styleMask.insert(.fullSizeContentView)

    RegisterGeneratedPlugins(registry: flutterViewController)

    // --hidden or --smoke=<s> (smoke tests): the window stays invisible and off-screen, takes no
    // clicks, and the app no Dock icon or focus (as the Windows runner's minimized, off-screen one)
    if CommandLine.arguments.contains(where: { $0 == "--hidden" || $0.hasPrefix("--smoke=") }) {
      NSApp.setActivationPolicy(.prohibited)
      self.alphaValue = 0
      self.ignoresMouseEvents = true
      self.setFrameOrigin(NSPoint(x: -32000, y: -32000))
    }

    super.awakeFromNib()

    // AppKit puts the traffic lights back where a 28 px title bar has them whenever it lays the
    // title bar out again: after a resize, full screen, a style change, a change of focus
    let center = NotificationCenter.default
    for name in [
      NSWindow.didResizeNotification, NSWindow.didEndLiveResizeNotification, NSWindow.didExitFullScreenNotification,
      NSWindow.didBecomeKeyNotification, NSWindow.didResignKeyNotification, NSWindow.didBecomeMainNotification,
    ] {
      center.addObserver(self, selector: #selector(placeTrafficLights), name: name, object: self)
    }
    if let container = standardWindowButton(.closeButton)?.superview?.superview {
      container.postsFrameChangedNotifications = true
      center.addObserver(self, selector: #selector(placeTrafficLights), name: NSView.frameDidChangeNotification, object: container)
    }
    placeTrafficLights()
  }

  /// The traffic lights centred in the app's bar. In native full screen the system has them in its
  /// own bar; they are left alone there.
  @objc private func placeTrafficLights() {
    if placingLights || styleMask.contains(.fullScreen) { return }
    guard let close = standardWindowButton(.closeButton), let mini = standardWindowButton(.miniaturizeButton),
      let zoom = standardWindowButton(.zoomButton), let container = close.superview?.superview
    else { return }
    placingLights = true
    defer { placingLights = false }
    var bar = container.frame
    if bar.height != barHeight || bar.minY != frame.height - barHeight {
      bar.size.height = barHeight
      bar.origin.y = frame.height - barHeight
      container.frame = bar
    }
    let step = mini.frame.minX - close.frame.minX
    for (i, button) in [close, mini, zoom].enumerated() {
      let origin = NSPoint(x: lightsLeft + CGFloat(i) * step, y: ((barHeight - button.frame.height) / 2).rounded())
      if button.frame.origin != origin { button.setFrameOrigin(origin) }
    }
  }
}
