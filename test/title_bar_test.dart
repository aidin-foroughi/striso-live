// The header as the window's title bar, without a window behind it: the drawn window buttons
// (Windows, Linux) and what they ask of the window, the room of the macOS traffic lights, the
// stage strip, the drag layer behind the controls, and the buttons above a dialog. At the three
// window sizes, for both kinds of window buttons, whatever system the test runs on.
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:striso_live/src/theme.dart';
import 'package:striso_live/src/ui/header.dart';
import 'package:striso_live/src/ui/title_bar.dart';
import 'package:striso_live/src/window_chrome.dart';

import 'support/virtual.dart';

class RecordingChrome extends WindowChrome {
  final calls = <String>[];
  RecordingChrome(WindowButtons buttons) : super.detached(buttons: buttons);
  @override
  void minimize() => calls.add('minimize');
  @override
  void toggleMaximize() => calls.add('maximize');
  @override
  void close() => calls.add('close');
}

const sizes = [Size(1000, 700), Size(1280, 800), Size(1600, 1000)];

void main() {
  for (final size in sizes) {
    final at = '${size.width.toInt()}x${size.height.toInt()}';

    testWidgets('$at, drawn buttons: in the corner, as tall as the bar, above a dialog; the header clear of them', (tester) async {
      final chrome = RecordingChrome(WindowButtons.drawn);
      final ctl = await bootApp(tester, size: size, chrome: chrome);
      await settle(tester, ms: 300);
      expect(tester.takeException(), isNull);
      expect(tester.getRect(find.byType(CaptionButtons)), Rect.fromLTRB(size.width - 3 * WindowChrome.buttonWidth, 0, size.width, Sizes.header));
      expect(tester.getRect(find.byKey(const Key('win-close'))).right, size.width);
      // the drag layer is under the whole bar, and the bar's own controls end before the buttons
      expect(
        tester.getRect(find.descendant(of: find.byType(TopBar), matching: find.byType(BarDragArea))),
        Rect.fromLTWH(0, 0, size.width, Sizes.header),
      );
      expect(tester.getRect(find.byKey(const Key('mode-virtual'))).right, lessThan(tester.getRect(find.byKey(const Key('tab-play'))).left));
      expect(tester.getRect(find.byKey(const Key('status'))).right, lessThanOrEqualTo(size.width - chrome.rightRoom));

      await tester.tap(find.byKey(const Key('win-minimize')));
      await tester.tap(find.byKey(const Key('win-maximize')));
      expect(chrome.calls, ['minimize', 'maximize']);

      // a dialog's barrier covers the header, not the window buttons
      await tester.tap(find.byKey(const Key('mode-virtual')));
      await settle(tester, ms: 400);
      expect(find.byType(ModalBarrier), findsWidgets);
      await tester.tap(find.byKey(const Key('win-close')));
      expect(chrome.calls.last, 'close');
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await settle(tester, ms: 400);

      // stage mode: the strip, the buttons as tall as it
      ctl.setStage(true);
      await settle(tester, ms: 600);
      expect(tester.takeException(), isNull);
      expect(tester.getRect(find.byType(CaptionButtons)), Rect.fromLTRB(size.width - 3 * WindowChrome.buttonWidth, 0, size.width, Sizes.stageStrip));
      expect(tester.getRect(find.byIcon(Icons.fullscreen_exit)).right, lessThanOrEqualTo(size.width - chrome.rightRoom));
      ctl.setStage(false);
      await settle(tester, ms: 600);
      await finish(tester, ctl);
    });

    testWidgets('$at, traffic lights: their room at the left, none in stage mode or full screen; no drawn buttons', (tester) async {
      final chrome = RecordingChrome(WindowButtons.lights);
      final ctl = await bootApp(tester, size: size, chrome: chrome);
      await settle(tester, ms: 300);
      expect(tester.takeException(), isNull);
      expect(find.byType(CaptionButtons), findsNothing);
      expect(tester.getRect(find.byKey(const Key('mode-striso'))).left, greaterThan(WindowChrome.lightsRoom));
      expect(tester.getRect(find.byKey(const Key('mode-virtual'))).right, lessThan(tester.getRect(find.byKey(const Key('tab-play'))).left));
      expect(tester.getRect(find.byKey(const Key('status'))).right, lessThanOrEqualTo(size.width - Space.gutter));
      ctl.setStage(true);
      await settle(tester, ms: 600);
      expect(tester.takeException(), isNull);
      expect(chrome.leftRoom, 0, reason: 'the lights hide with the header');
      ctl.setStage(false);
      await settle(tester, ms: 600);
      expect(chrome.leftRoom, WindowChrome.lightsRoom);
      await finish(tester, ctl);
    });
  }
}
