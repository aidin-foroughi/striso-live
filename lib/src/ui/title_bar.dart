// The window's own title bar (DESIGN.md 3): the header is the bar. What it needs of the window:
// the layer behind the header's controls that drags the window (a double click maximizes, a right
// click opens the system menu), the three window buttons drawn at the right end on Windows and
// Linux, and the frame around the app that keeps those buttons above every dialog and menu, so
// the window can always be closed, minimized and moved.

import 'package:flutter/scheduler.dart';
import 'package:material_ui/material_ui.dart';
import 'package:window_manager/window_manager.dart';

import '../controller.dart';
import '../theme.dart';
import '../window_chrome.dart';

/// The window chrome for the widgets below; without one (a widget pumped on its own in a test) a
/// detached one.
class WindowChromeScope extends InheritedNotifier<WindowChrome> {
  const WindowChromeScope({super.key, required WindowChrome chrome, required super.child}) : super(notifier: chrome);

  static final WindowChrome _none = WindowChrome.detached();

  static WindowChrome of(BuildContext context) => context.dependOnInheritedWidgetOfExactType<WindowChromeScope>()?.notifier ?? _none;
}

/// Fills its parent: a drag moves the window, a double click does what the system's title bar
/// does (maximize), a right click opens the system's window menu. It goes behind the bar's
/// controls, never around them: its double click would hold back their clicks.
class BarDragArea extends StatelessWidget {
  const BarDragArea({super.key});

  @override
  Widget build(BuildContext context) {
    final w = WindowChromeScope.of(context).window;
    return w == null ? const SizedBox.expand() : DragToMoveArea(window: w, child: const SizedBox.expand());
  }
}

/// Popup routes open (dialogs, menus): their barrier covers the header, so the frame puts a drag
/// strip over it meanwhile.
class PopupRoutes extends NavigatorObserver {
  final open = ValueNotifier<int>(0);

  void _add(Route<dynamic>? route, int d) {
    if (route is! PopupRoute) return;
    void set() => open.value = (open.value + d).clamp(0, 1 << 20);
    // a route pushed while the tree builds: after the frame
    if (SchedulerBinding.instance.schedulerPhase == SchedulerPhase.persistentCallbacks) {
      SchedulerBinding.instance.addPostFrameCallback((_) => set());
    } else {
      set();
    }
  }

  @override
  void didPush(Route<dynamic> route, Route<dynamic>? previousRoute) => _add(route, 1);
  @override
  void didPop(Route<dynamic> route, Route<dynamic>? previousRoute) => _add(route, -1);
  @override
  void didRemove(Route<dynamic> route, Route<dynamic>? previousRoute) => _add(route, -1);
  @override
  void didReplace({Route<dynamic>? newRoute, Route<dynamic>? oldRoute}) {
    _add(oldRoute, -1);
    _add(newRoute, 1);
  }
}

/// Around the whole app (MaterialApp.builder): the window buttons over the bar's right end, above
/// every route; while a dialog or menu is open, a drag strip over the bar; on Linux the resize
/// edges.
class WindowFrame extends StatefulWidget {
  final WindowChrome chrome;
  final AppController ctl;
  final PopupRoutes popups;
  final Widget child;
  const WindowFrame({super.key, required this.chrome, required this.ctl, required this.popups, required this.child});

  @override
  State<WindowFrame> createState() => _WindowFrameState();
}

class _WindowFrameState extends State<WindowFrame> {
  @override
  void initState() {
    super.initState();
    widget.ctl.addListener(_stage);
  }

  @override
  void dispose() {
    widget.ctl.removeListener(_stage);
    super.dispose();
  }

  void _stage() => widget.chrome.showLights(!widget.ctl.stage);

  @override
  Widget build(BuildContext context) {
    final chrome = widget.chrome, ctl = widget.ctl;
    return WindowChromeScope(
      chrome: chrome,
      child: ListenableBuilder(
        listenable: Listenable.merge([chrome, ctl, widget.popups.open]),
        builder: (context, _) {
          final bar = ctl.stage ? Sizes.stageStrip : Sizes.header;
          final reduced = ctl.options.reducedMotion || MediaQuery.maybeDisableAnimationsOf(context) == true;
          Widget w = Stack(
            children: [
              widget.child,
              if (chrome.window != null && widget.popups.open.value > 0)
                Positioned(top: 0, left: 0, right: 0, height: bar, child: const BarDragArea()),
              if (chrome.buttons == WindowButtons.drawn)
                Positioned(
                  top: 0,
                  right: 0,
                  child: AnimatedContainer(
                    duration: reduced ? Timing.reduced : Timing.stage,
                    curve: Timing.curveOpen,
                    height: bar,
                    child: CaptionButtons(chrome),
                  ),
                ),
            ],
          );
          if (chrome.resizeByWidgets && !chrome.maximized && !chrome.fullScreen) w = DragToResizeArea(window: chrome.window, child: w);
          return w;
        },
      ),
    );
  }
}

/// Minimize, maximize or restore, close: as tall as the bar, flush with the window's corner.
class CaptionButtons extends StatelessWidget {
  final WindowChrome chrome;
  const CaptionButtons(this.chrome, {super.key});

  @override
  Widget build(BuildContext context) {
    final dim = !chrome.focused;
    final max = _CaptionButton(
      key: const Key('win-maximize'),
      label: chrome.maximized ? 'Restore' : 'Maximize',
      glyph: chrome.maximized ? _Glyph.restore : _Glyph.maximize,
      dim: dim,
      onTap: chrome.toggleMaximize,
    );
    return Row(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        _CaptionButton(key: const Key('win-minimize'), label: 'Minimize', glyph: _Glyph.minimize, dim: dim, onTap: chrome.minimize),
        // Windows 11 opens its snap layouts on this button
        chrome.window == null ? max : MaximizeButtonArea(window: chrome.window, child: max),
        _CaptionButton(key: const Key('win-close'), label: 'Close', glyph: _Glyph.close, dim: dim, danger: true, onTap: chrome.close),
      ],
    );
  }
}

enum _Glyph { minimize, maximize, restore, close }

class _CaptionButton extends StatefulWidget {
  final String label;
  final _Glyph glyph;
  final bool dim, danger;
  final VoidCallback onTap;
  const _CaptionButton({super.key, required this.label, required this.glyph, required this.dim, required this.onTap, this.danger = false});

  @override
  State<_CaptionButton> createState() => _CaptionButtonState();
}

class _CaptionButtonState extends State<_CaptionButton> {
  bool _hover = false, _down = false;

  @override
  Widget build(BuildContext context) {
    final Color bg, fg;
    if (_hover || _down) {
      bg = widget.danger ? Pal.error.withValues(alpha: _down ? 0.8 : 1) : (_down ? Pal.bg3 : Pal.bg2);
      fg = widget.danger ? Pal.bg0 : Pal.text1;
    } else {
      bg = Pal.bg2.withValues(alpha: 0);
      fg = widget.dim ? Pal.text3 : Pal.text2;
    }
    return Semantics(
      button: true,
      label: widget.label,
      child: MouseRegion(
        onEnter: (_) => setState(() => _hover = true),
        onExit: (_) => setState(() => _hover = false),
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTapDown: (_) => setState(() => _down = true),
          onTapCancel: () => setState(() => _down = false),
          onTapUp: (_) => setState(() => _down = false),
          onTap: widget.onTap,
          child: AnimatedContainer(
            duration: Timing.quick,
            width: WindowChrome.buttonWidth,
            color: bg,
            alignment: Alignment.center,
            child: CustomPaint(size: const Size.square(10), painter: _GlyphPainter(widget.glyph, fg)),
          ),
        ),
      ),
    );
  }
}

/// 10 px glyphs in 1 px lines, as the system's.
class _GlyphPainter extends CustomPainter {
  final _Glyph glyph;
  final Color color;
  _GlyphPainter(this.glyph, this.color);

  @override
  void paint(Canvas g, Size s) {
    final p = Paint()
      ..color = color
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1;
    switch (glyph) {
      case _Glyph.minimize:
        g.drawLine(const Offset(0, 5.5), const Offset(10, 5.5), p);
      case _Glyph.maximize:
        g.drawRect(const Rect.fromLTWH(0.5, 0.5, 9, 9), p);
      case _Glyph.restore:
        g.drawRect(const Rect.fromLTWH(0.5, 2.5, 7, 7), p);
        g.drawPath(
          Path()
            ..moveTo(2.5, 2.5)
            ..lineTo(2.5, 0.5)
            ..lineTo(9.5, 0.5)
            ..lineTo(9.5, 7.5)
            ..lineTo(7.5, 7.5),
          p,
        );
      case _Glyph.close:
        g.drawLine(const Offset(0.5, 0.5), const Offset(9.5, 9.5), p);
        g.drawLine(const Offset(9.5, 0.5), const Offset(0.5, 9.5), p);
    }
  }

  @override
  bool shouldRepaint(covariant _GlyphPainter old) => old.glyph != glyph || old.color != color;
}
