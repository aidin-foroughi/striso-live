// The window without the system's title bar (window_manager): the app's header is the title bar.
// Windows and Linux: minimize, maximize and close are drawn by the app at the right end; the
// window keeps its native frame, so snapping, the snap layouts on the maximize button, resizing
// from every edge and the system menu stay the system's. macOS: the title bar is transparent and
// the content runs under it; the traffic lights stay native (the runner centres them in the bar)
// and the bar leaves them room at the left.

import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:window_manager/window_manager.dart';

import 'app_log.dart';

/// Whose window buttons the bar has.
enum WindowButtons {
  /// The system's frame and title bar (no window found): the bar draws none and leaves no room.
  system,

  /// Drawn by the app at the bar's right end (Windows, Linux).
  drawn,

  /// The system's traffic lights over the bar's left end (macOS).
  lights,
}

class WindowChrome extends ChangeNotifier {
  /// The app's window; null in tests and when none was found.
  final Window? window;
  final WindowButtons buttons;

  bool _maximized = false, _fullScreen = false, _focused = true, _lightsShown = true;
  ListenerId? _listener;

  /// One drawn button; three of them at the bar's right end.
  static const buttonWidth = 46.0;

  /// The traffic lights' room at the bar's left end: the first light 16 px from the edge (the
  /// runner places them, macos/Runner/MainFlutterWindow.swift), 12 px after the last.
  static const lightsRoom = 82.0;

  WindowChrome._(this.window, this.buttons);

  /// No window behind it (tests, screenshots): the bar is laid out as on this system, or as
  /// [buttons] says; the buttons do nothing.
  WindowChrome.detached({WindowButtons? buttons})
    : window = null,
      buttons = buttons ?? (Platform.isMacOS ? WindowButtons.lights : WindowButtons.drawn);

  /// Takes the title bar off the app's window. Called before the first frame, so the window is
  /// never seen with the system's bar.
  factory WindowChrome.attach() {
    try {
      // the runner shows its window after the first frame; window_manager finds it hidden too
      final w = WindowManager.instance.getCurrent();
      if (w == null) {
        appLog.err('window: not found, the system title bar stays');
        return WindowChrome._(null, WindowButtons.system);
      }
      w.titleBarStyle = TitleBarStyle.hidden;
      // a hidden title bar hides the traffic lights with it; they stay
      if (Platform.isMacOS) w.isWindowControlButtonsVisible = true;
      final c = WindowChrome._(w, Platform.isMacOS ? WindowButtons.lights : WindowButtons.drawn);
      c._read();
      c._listener = w.addListener(c._onEvent);
      return c;
    } catch (e) {
      appLog.err('window: $e, the system title bar stays');
      return WindowChrome._(null, WindowButtons.system);
    }
  }

  bool get maximized => _maximized;
  bool get fullScreen => _fullScreen;

  /// False while another program's window has the focus: the drawn buttons dim, as the system's.
  bool get focused => _focused;

  /// The bar's room for the window buttons at its left end, and at its right.
  double get leftRoom => buttons == WindowButtons.lights && !_fullScreen && _lightsShown ? lightsRoom : 0;
  double get rightRoom => buttons == WindowButtons.drawn ? 3 * buttonWidth : 0;

  /// Linux: a window without decorations has no resize border of its own.
  bool get resizeByWidgets => window != null && Platform.isLinux;

  void _read() {
    final w = window;
    if (w == null) return;
    _maximized = w.isMaximized;
    _fullScreen = w.isFullScreen;
    _focused = w.isFocused || !w.isVisible;
  }

  void _onEvent(WindowEvent e) {
    switch (e) {
      case WindowMaximizedEvent() || WindowRestoredEvent() || WindowEnteredFullScreenEvent() || WindowExitedFullScreenEvent():
        final w = window!;
        _maximized = w.isMaximized;
        _fullScreen = w.isFullScreen;
      case WindowFocusedEvent():
        _focused = true;
      case WindowBlurredEvent():
        _focused = false;
      default:
        return;
    }
    notifyListeners();
  }

  void minimize() => window?.minimize();

  void toggleMaximize() {
    final w = window;
    if (w == null) return;
    w.isMaximized ? w.unmaximize() : w.maximize();
  }

  /// As the system's close button: the app's exit handler lets go of the board first.
  void close() => window?.close();

  /// macOS, stage mode: the 24 px strip has no room for the traffic lights, they hide with the
  /// header and come back with it.
  void showLights(bool on) {
    if (buttons != WindowButtons.lights || on == _lightsShown) return;
    _lightsShown = on;
    window?.isWindowControlButtonsVisible = on;
    notifyListeners();
  }

  @override
  void dispose() {
    final l = _listener;
    if (l != null) window?.removeListener(l);
    super.dispose();
  }
}
