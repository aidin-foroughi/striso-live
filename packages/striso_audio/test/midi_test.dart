// MIDI input: MidiInputs (the choice, hot-plug, "in use", stop) against FakeMidiBackend on
// fake_async's clock, and the native binding (native-io's nio_midi.h) when the library is built: init and
// the list (opens nothing), nio_midi_inject through the recording test sink, the monitor, and the
// Dart parser of the fake against the native one on a random byte stream. No MIDI device needed:
//   cmake -S native -B ../../build/striso_audio && cmake --build ../../build/striso_audio --config Release
// (Windows; macOS: sh native/build_macos.sh), or STRISO_AUDIO_LIB=<path to the library>.
import 'dart:ffi';
import 'dart:io';
import 'dart:isolate';
import 'dart:math';

import 'package:fake_async/fake_async.dart';
import 'package:ffi/ffi.dart';
import 'package:striso_audio/striso_audio.dart';
import 'package:test/test.dart';

/// Tests: once started, empties nio_midi_test_sink 50 ms later (from its own isolate, as a board
/// drains while the driver's thread waits).
void _drainLater((SendPort, String) a) {
  final read = DynamicLibrary.open(a.$2).lookupFunction<Int32 Function(Pointer<Uint8>, Int32), int Function(Pointer<Uint8>, int)>('nio_midi_test_sink_read');
  final b = calloc<Uint8>(65536);
  a.$1.send(true);
  sleep(const Duration(milliseconds: 50));
  read(b, 65536);
  calloc.free(b);
}

String? findLib() {
  final env = Platform.environment['STRISO_AUDIO_LIB'];
  final c = [
    if (env != null && env.isNotEmpty) env,
    if (Platform.isWindows) ...['../../build/striso_audio/Release/striso_audio.dll', '../../build/windows/x64/runner/Release/striso_audio.dll'],
    if (Platform.isMacOS) 'native/build/macos/libstriso_audio.dylib',
    if (Platform.isLinux) '../../build/striso_audio/libstriso_audio.so',
  ];
  for (final p in c) {
    if (File(p).existsSync()) return File(p).absolute.path;
  }
  return null;
}

class Rig {
  final FakeAsync async;
  final fake = FakeMidiBackend();
  final prefs = <Map<String, Object?>>[];
  final logs = <String>[];
  late final MidiInputs inputs;
  var notified = 0;

  Rig(this.async, {Iterable<String> chosen = const []}) {
    fake.clock = () => async.elapsed.inMicroseconds;
    inputs = MidiInputs(fake, chosen: chosen, onPrefs: prefs.add, log: logs.add);
    inputs.addListener(() => notified++);
  }

  void seconds(double s) => async.elapse(Duration(microseconds: (s * 1e6).round()));
  MidiInputStatus st(String id) => inputs.status(id)!;
}

void main() {
  group('MidiInputs on the fake', () {
    test('nothing chosen: nothing opened; select opens at once and is persisted', () {
      fakeAsync((async) {
        final r = Rig(async);
        r.fake.plug('A', name: 'LinnStrument');
        r.fake.plug('B', name: 'Striso');
        expect(r.inputs.start(), isTrue);
        expect(r.fake.calls.where((c) => c.startsWith('open')), isEmpty);
        expect(r.inputs.devices.map((d) => '${d.id}:${d.state.name}'), ['A:off', 'B:off']);

        r.inputs.select('A', true);
        expect(r.fake.calls, contains('open A'));
        expect(r.st('A').state, MidiInputState.open);
        expect(r.st('A').text, 'open');
        expect(r.prefs.last, {
          'inputs': [
            {'id': 'A', 'name': 'LinnStrument'},
          ],
        });
        expect(r.notified, greaterThan(0));

        // what the open input plays reaches the sink as USB-MIDI packets, exactly
        r.inputs.setSinks(0x1234, 0, 0x5678);
        expect(r.fake.sinkFn, 0x1234);
        r.fake.play('A', [0x90, 60, 100, 0xF8, 62, 0, 0xF0, 1, 2, 0xF7, 0xD0, 0x22]);
        expect(r.fake.sinkCalls, [
          [0x09, 0x90, 60, 100, 0x09, 0x90, 62, 0, 0x0D, 0xD0, 0x22, 0],
        ]);
        expect(r.fake.play('B', [0x90, 60, 100]), 0, reason: 'B is not chosen: closed');

        r.inputs.select('A', false);
        expect(r.fake.calls.last, 'close A');
        expect(r.st('A').state, MidiInputState.off);
        expect(r.prefs.last, {'inputs': <Object?>[]});
        r.inputs.stop();
      });
    });

    test('one device, two views (a MIDI 2.0 endpoint and its WinMM port): listed once, opened once, the 2.0 one', () {
      fakeAsync((async) {
        final r = Rig(async, chosen: ['W']); // the WinMM port, chosen in an earlier run
        r.fake.plug('W', name: 'Striso board #279', link: 'swd-striso');
        r.fake.plug('K', name: 'Keyboard');
        expect(r.inputs.start(), isTrue);
        expect(r.inputs.devices.map((d) => d.id), ['W', 'K']);
        expect(r.st('W').state, MidiInputState.open);
        // the service's MIDI 2.0 endpoint of the same device appears a moment later
        r.fake.plug('U', name: 'Striso', link: 'swd-striso');
        r.fake.midi2.add('U');
        r.seconds(1.1);
        expect(r.inputs.devices.map((d) => '${d.id}:${d.state.name}:${d.midi2}'), ['K:off:false', 'U:open:true'], reason: 'listed once, the 2.0 view');
        expect(r.fake.calls, containsAllInOrder(['open W', 'open U', 'close W']));
        expect(r.inputs.chosen, {'U'});
        expect(r.prefs.last['inputs'], [
          {'id': 'U', 'name': 'Striso'},
        ]);
        expect(r.logs.any((l) => l.contains('is the same device as')), isTrue);
        // the hidden view is closed: what it plays goes nowhere, nothing arrives twice
        expect(r.fake.play('W', [0x90, 60, 100]), 0);
        // choosing either view chooses the device
        r.inputs.select('U', false);
        expect(r.inputs.chosen, isEmpty);
        r.inputs.select('W', true);
        expect(r.inputs.chosen, {'U'});
        expect(r.st('U').state, MidiInputState.open);
        // the 2.0 view goes (the service stopped): the 1.0 port is the device now
        r.fake.unplug('U');
        r.fake.midi2.remove('U');
        r.seconds(1.1);
        expect(r.inputs.devices.map((d) => '${d.id}:${d.state.name}'), ['W:open', 'K:off']);
        expect(r.inputs.chosen, {'W'});
        r.inputs.stop();
      });
    });

    test('two MIDI 1.0 ports of one device (macOS: one entity, a multi-port interface) stay two inputs', () {
      fakeAsync((async) {
        final r = Rig(async, chosen: ['P1', 'P2']);
        r.fake.plug('P1', name: 'Interface port 1', link: 'entity:42');
        r.fake.plug('P2', name: 'Interface port 2', link: 'entity:42');
        expect(r.inputs.start(), isTrue);
        expect(r.inputs.devices.map((d) => '${d.id}:${d.state.name}'), ['P1:open', 'P2:open'], reason: 'no MIDI 2.0 view: nothing is hidden');
        expect(r.fake.play('P2', [0x90, 60, 100]), 1);
        r.inputs.stop();
      });
    });

    test('unplugged and back: not connected, then reopened by the next refresh', () {
      fakeAsync((async) {
        final r = Rig(async, chosen: ['A']);
        r.fake.plug('A', name: 'Striso');
        r.inputs.start();
        expect(r.st('A').state, MidiInputState.open);
        r.inputs.setSinks(1, 0, 2);

        r.fake.unplug('A');
        r.seconds(1);
        expect(r.st('A').state, MidiInputState.notConnected);
        expect(r.st('A').text, 'not connected');
        expect(r.st('A').name, 'Striso', reason: 'the name is kept while it is away');
        final gone = r.fake.devices().singleWhere((d) => d.id == 'A');
        expect(gone.present, isFalse);
        expect(gone.error, midiErrGone);

        r.seconds(3);
        expect(r.fake.calls.where((c) => c == 'open A').length, 1, reason: 'not retried while away');

        r.fake.plug('A', name: 'Striso');
        r.seconds(1);
        expect(r.fake.calls.where((c) => c == 'open A').length, 2);
        expect(r.st('A').state, MidiInputState.open);
        r.fake.play('A', [0xB0, 74, 64]);
        expect(r.fake.sinkCalls.last, [0x0B, 0xB0, 74, 64]);
        r.inputs.stop();
      });
    });

    test('in use by another program: says so, retries every second, opens when freed', () {
      fakeAsync((async) {
        final r = Rig(async, chosen: ['K']);
        r.fake.plug('K', name: 'Keyboard');
        r.fake.inUse.add('K');
        r.inputs.start();
        expect(r.st('K').state, MidiInputState.inUse);
        expect(r.st('K').text, 'in use by another program');
        r.seconds(2);
        expect(r.fake.calls.where((c) => c == 'open K').length, 3);
        expect(r.logs.where((l) => l.contains('in use')).length, 1, reason: 'logged once, not every retry');

        r.fake.inUse.remove('K');
        r.seconds(1);
        expect(r.st('K').state, MidiInputState.open);

        r.fake.openErrors['X'] = midiErrOpen;
        r.fake.plug('X', name: 'Broken');
        r.inputs.select('X', true);
        expect(r.st('X').state, MidiInputState.error);
        expect(r.st('X').text, midiErrorText(midiErrOpen));
        r.inputs.stop();
      });
    });

    test('a chosen input that is not there is listed as not connected', () {
      fakeAsync((async) {
        final r = Rig(async);
        r.inputs.select('Z', true);
        expect(r.st('Z').state, MidiInputState.stopped);
        r.inputs.start();
        expect(r.inputs.devices.single.id, 'Z');
        expect(r.st('Z').state, MidiInputState.notConnected);
        r.inputs.stop();
      });
    });

    test('stop closes everything and leaves no timer', () {
      fakeAsync((async) {
        final r = Rig(async, chosen: ['A', 'B']);
        r.fake.plug('A');
        r.fake.plug('B');
        r.inputs.start();
        expect(async.periodicTimerCount, 1);
        expect(r.fake.devices().where((d) => d.open).length, 2);

        r.inputs.stop();
        expect(r.fake.calls.last, 'closeAll');
        expect(r.fake.devices().where((d) => d.open), isEmpty);
        expect(async.periodicTimerCount, 0);
        expect(async.pendingTimers, isEmpty);
        final n = r.fake.refreshes;
        r.seconds(10);
        expect(r.fake.refreshes, n, reason: 'nothing runs while stopped');
        expect(r.st('A').state, MidiInputState.stopped);

        // start again: reopened
        r.inputs.start();
        expect(r.fake.devices().where((d) => d.open).length, 2);
        r.inputs.dispose();
        expect(async.pendingTimers, isEmpty);
        expect(r.fake.inited, isFalse);
      });
    });

    test('no MIDI system: start says so and runs nothing', () {
      fakeAsync((async) {
        final r = Rig(async, chosen: ['A']);
        r.fake.available = false;
        expect(r.inputs.start(), isFalse);
        expect(r.inputs.available, isFalse);
        expect(async.pendingTimers, isEmpty);
        expect(r.st('A').state, MidiInputState.stopped);
        expect(r.st('A').text, midiErrorText(midiErrSystem));
      });
    });

    test('activity: messages in the last second, per input and total', () {
      fakeAsync((async) {
        final r = Rig(async, chosen: ['A', 'B']);
        r.fake.plug('A');
        r.fake.plug('B');
        r.inputs.start();
        r.seconds(0.5);
        for (var i = 0; i < 10; i++) {
          r.fake.play('A', [0xA0, 60, i]);
        }
        r.fake.play('B', [0x90, 60, 1, 0x80, 60, 0]);
        r.seconds(0.5); // the tick at 1 s
        expect(r.inputs.activityOf('A'), 10);
        expect(r.inputs.activityOf('B'), 2);
        expect(r.inputs.activity, 12);
        expect(r.st('A').activity, 10);
        expect(r.inputs.recent.length, 12);
        r.seconds(1);
        expect(r.inputs.activity, 0, reason: 'quiet for a second');
        r.inputs.stop();
      });
    });

    test('prefs: toJson and back, a plain list too', () {
      final fake = FakeMidiBackend();
      final a = MidiInputs(fake, chosen: ['b', 'a'], names: {'a': 'Alpha'});
      expect(a.toJson(), {
        'inputs': [
          {'id': 'a', 'name': 'Alpha'},
          {'id': 'b'},
        ],
      });
      expect(MidiInputs.fromJson(fake, a.toJson()).chosen, {'a', 'b'});
      expect(MidiInputs.fromJson(fake, ['x', 'y']).chosen, {'x', 'y'});
      expect(MidiInputs.fromJson(fake, null).chosen, isEmpty);
      expect(MidiInputs.fromJson(fake, a.toJson()).status('a')!.name, 'Alpha');
    });

    test('the fake parser: running status, real time, sysex, 2-byte messages, velocity 0', () {
      final p = MidiParser();
      expect(p.feed([0x90, 60, 100, 62, 0]), [9, 0x90, 60, 100, 9, 0x90, 62, 0]);
      expect(p.feed([0xF8, 0xFE]), isEmpty);
      expect(p.feed([0xF0, 1, 2, 0xF7, 64, 1]), isEmpty, reason: 'sysex cancels running status');
      expect(p.feed([0xC2, 5, 0xE0, 0, 0x40]), [0xC, 0xC2, 5, 0, 0xE, 0xE0, 0, 0x40]);
      expect(p.feed([0xF2, 1, 2, 0xB0]), isEmpty);
      expect(p.feed([7]), isEmpty);
      expect(p.feed([0x7F]), [0xB, 0xB0, 7, 0x7F]);
    });
  });

  group('native', () {
    final path = findLib();
    final skip = path == null ? 'striso_audio is not built (see the header of this file)' : null;
    late NativeMidiBackend m;

    setUpAll(() {
      if (path == null) return;
      m = NativeMidiBackend.of(StrisoAudioLib.load(explicit: path))!;
    });

    test('init and list the system inputs (opens nothing)', () {
      expect(m.init(), isTrue);
      expect(m.init(), isTrue, reason: 'idempotent');
      final g = m.refresh();
      expect(m.refresh(), g, reason: 'nothing changed');
      final list = m.devices();
      // ignore: avoid_print
      print('MIDI inputs: ${list.isEmpty ? 'none' : list.join(', ')}');
      expect(list.where((d) => d.open && !d.isVirtual), isEmpty);
      expect(m.open('dart test: no such input'), midiErrNotFound);
    }, skip: skip);

    test('a sink that takes nothing (its board\'s MIDI full): the packets wait and go once it drains; past the wait they are lost, never cut', () async {
      m.init();
      m.setSinks(m.testSinkAddress, 0, 0);
      m.testSinkRead();
      // the test sink holds 64 KB, all or none: fill it
      final note = [0x90, 60, 100];
      for (var i = 0; i < 16384; i++) {
        m.inject('dart-full', note);
      }
      final lost0 = m.sinkLost;
      // nobody drains: after the wait the note is lost, and nothing of it went in
      final sw = Stopwatch()..start();
      m.inject('dart-full', [0x80, 60, 0]);
      expect(sw.elapsedMilliseconds, greaterThanOrEqualTo(400));
      expect(m.sinkLost, lost0 + 1);
      // another isolate drains it 50 ms into the wait: the Note Off gets there
      final ready = ReceivePort();
      final iso = await Isolate.spawn(_drainLater, (ready.sendPort, path!));
      await ready.first;
      m.inject('dart-full', [0x80, 60, 0]);
      expect(m.sinkLost, lost0 + 1, reason: 'taken once the board had room');
      iso.kill();
      expect(m.testSinkRead(), [0x08, 0x80, 60, 0]);
      m.setSinks(0, 0, 0);
    }, skip: skip);

    test('inject without a device: exact packets to the sink, the monitor, the virtual device', () {
      m.init();
      m.setSinks(m.testSinkAddress, 0, 0);
      m.testSinkRead();
      m.events();
      final n = m.inject('dart-test', [0x90, 60, 100, 0xF8, 62, 0, 0xF0, 1, 2, 0xF7, 0xC3, 5, 0xFE]);
      expect(n, 3);
      expect(m.testSinkRead(), [0x09, 0x90, 60, 100, 0x09, 0x90, 62, 0, 0x0C, 0xC3, 5, 0]);
      final d = m.devices().singleWhere((d) => d.id == 'dart-test');
      expect(d.isVirtual, isTrue);
      expect(d.open, isTrue);
      expect(d.messages, 3);
      final ev = m.events();
      expect(ev.map((e) => e.bytes), [
        [0x90, 60, 100],
        [0x90, 62, 0],
        [0xC3, 5],
      ]);
      expect(ev.every((e) => e.device == d.slot), isTrue);
      expect(ev.last.tUs, d.lastUs);
      expect(d.lastUs, inInclusiveRange(1, m.clockUs()));

      // MidiInputs sees it as an open (virtual) input
      final inputs = MidiInputs(m);
      inputs.start();
      expect(inputs.status('dart-test')!.state, MidiInputState.open);
      inputs.stop();

      // with no sink: not delivered
      m.setSinks(0, 0, 0);
      m.inject('dart-test', [0xB0, 1, 2]);
      expect(m.testSinkRead(), isEmpty);
      m.close('dart-test');
      expect(m.devices().where((d) => d.id == 'dart-test'), isEmpty);
    }, skip: skip);

    test('MIDI 2.0: UMP words untouched to the UMP sink; the input is MIDI 2.0; bytes stay on the byte sink', () {
      m.init();
      m.setSinks(m.testSinkAddress, m.testUmpSinkAddress, 0);
      m.testSinkRead();
      m.testUmpSinkRead();
      const words = [0x40D10000, 0x8CCCCCCC, 0x40913E00, 0xB0000000, 0x00000000, 0x40813E00, 0x50000000];
      expect(m.injectUmp('dart-ump', words), 4, reason: '4 packets');
      expect(m.testUmpSinkRead(), words);
      expect(m.testSinkRead(), isEmpty, reason: 'no translation to MIDI 1.0');
      final d = m.devices().singleWhere((d) => d.id == 'dart-ump');
      expect(d.midi2, isTrue);
      expect(d.messages, 4);
      final inputs = MidiInputs(m)..start();
      expect(inputs.status('dart-ump')!.midi2, isTrue);
      inputs.stop();
      m.inject('dart-bytes', [0x90, 60, 100]);
      expect(m.testUmpSinkRead(), isEmpty);
      expect(m.testSinkRead(), [0x09, 0x90, 60, 100]);
      m.close('dart-ump');
      m.close('dart-bytes');
      m.setSinks(0, 0, 0);
    }, skip: skip);

    test('MIDI 2.0 through the system (macOS: a CoreMIDI virtual source; Windows: Windows MIDI Services\' loopback): words untouched', () {
      m.init();
      final id = m.testUmpSource();
      if (id == null) {
        markTestSkipped('no MIDI 2.0 source on this system: ${m.midi2Status()}');
        return;
      }
      m.refresh();
      final d = m.devices().singleWhere((d) => d.id == id);
      expect(d.midi2, isTrue, reason: '$d');
      m.setSinks(0, m.testUmpSinkAddress, 0);
      m.testUmpSinkRead();
      expect(m.open(id), midiOk);
      const words = [0x40D10000, 0x8CCCCCCC, 0x40913E00, 0xB0000000, 0x40813E00, 0x50000000];
      expect(m.testUmpSend(words), 0);
      final got = <int>[];
      final sw = Stopwatch()..start();
      while (got.length < words.length && sw.elapsedMilliseconds < 2000) {
        got.addAll(m.testUmpSinkRead());
      }
      // ignore: avoid_print
      print('MIDI 2.0 through ${d.name}: ${got.length} words in ${sw.elapsedMilliseconds} ms');
      expect(got, words);
      m.close(id);
      m.setSinks(0, 0, 0);
    }, skip: skip);

    test('the fake parser equals the native one on 20000 random bytes', () {
      m.init();
      m.setSinks(m.testSinkAddress, 0, 0);
      m.testSinkRead();
      final rnd = Random(7);
      // mostly data, some statuses of every kind, real time and sysex
      final bytes = [
        for (var i = 0; i < 20000; i++)
          switch (rnd.nextInt(10)) {
            < 6 => rnd.nextInt(0x80),
            < 8 => 0x80 + rnd.nextInt(0x70),
            8 => 0xF0 + rnd.nextInt(0x10),
            _ => 0xF8,
          },
      ];
      final want = MidiParser().feed(bytes);
      final got = <int>[];
      for (var i = 0; i < bytes.length; i += 500) {
        m.inject('dart-cross', bytes.sublist(i, min(i + 500, bytes.length)));
        got.addAll(m.testSinkRead());
      }
      expect(want.length, greaterThan(1000));
      expect(got, want);
      m.setSinks(0, 0, 0);
      m.close('dart-cross');
      m.events();
      m.shutdown();
      expect(m.devices(), isEmpty);
    }, skip: skip);
  });
}
