//! StcU: the board's USB audio counters, parsed by their words (the firmware's reply is text), in
//! the UAC1 firmware's layout and the UAC2 firmware's; Stct, the board's ring target. The client
//! asking the board: crates/striso-virtual's USB audio tests.
use striso_proto::*;

// as the UAC1 firmware's usb_audio.c prints it
const UAC1: [&str; 5] = [
	"usb audio: streaming 48000 Hz 24 bit (alt 1), source synth",
	"since last U: packets sent 2001 missed 3 built 2001 (47:4 48:1993 49:4)",
	"rate: 96048 frames in 2001 ms of host clock = 48000.000 Hz",
	"ring: level 150 now, 146 filtered, 98..190 before packets (target 144 of 512)",
	"underruns 1 overruns 0 primes 2; packet build avg 900 max 1400 cycles",
];

// the UAC2 firmware (doc/usb_audio.md)
const UAC2: [&str; 9] = [
	"usb audio (UAC2): streaming 48000 Hz 24 bit (alt 1), source synth",
	"since last U: packets sent 30012 missed 4 (host skipped 3, flushed early 1); built 30012 (47:31 48:29950 49:31)",
	"rate: 1440560 frames in 30012 ms of host clock = 48000.266 Hz",
	"ring: level 104 now, 96 filtered, 65..128 before packets (target 96 = 2000 us, of 512)",
	"faults: underruns 2 overruns 1 primes 2 (silent packets 5), fast starts 1",
	"frames: not ready at SOF 1; SOF late (>1.1 ms) 7 lost 0, max interval 1012 us",
	"builds: after fetch 30012, after miss 0, at SOF 1; fetch at 95..140 us (avg 110) after SOF; build avg 1900 max 2600 cycles",
	"synth: commit 210 us avg, 420 max after its DMA interrupt (block 667 us); off cadence 0; since boot: blocks lost 3, repeated 3",
	"cpu: usb audio ISR hooks 9000000 cycles = 0.22% over 30012 ms; longest lock: thread 12 us, ISR 4 us",
];

#[test]
fn uac1_firmware_every_number() {
	let s = parse_usb_audio_stats(&UAC1).unwrap();
	assert_eq!(s.streaming, Some(true));
	assert_eq!(s.uac, None);
	assert_eq!(
		[s.alt, s.sent, s.missed, s.built, s.size47, s.size48, s.size49],
		[Some(1), Some(2001), Some(3), Some(2001), Some(4), Some(1993), Some(4)]
	);
	assert_eq!(s.rate_hz, Some(48000.0));
	assert_eq!(
		[s.ring_now, s.ring_filtered, s.ring_min, s.ring_max, s.ring_target, s.ring_size],
		[Some(150), Some(146), Some(98), Some(190), Some(144), Some(512)]
	);
	assert!(!s.priming);
	assert_eq!([s.underruns, s.overruns, s.primes, s.host_skipped, s.not_ready], [Some(1), Some(0), Some(2), None, None]);
	assert_eq!(s.drops(), 1);
}

#[test]
fn uac2_firmware_the_new_fields_board_dropouts_are_underruns_plus_host_skipped_plus_not_ready() {
	let s = parse_usb_audio_stats(&UAC2).unwrap();
	assert_eq!(s.uac, Some(2));
	assert_eq!(
		[s.sent, s.missed, s.host_skipped, s.flushed_early, s.built, s.size48],
		[Some(30012), Some(4), Some(3), Some(1), Some(30012), Some(29950)]
	);
	assert_eq!(s.rate_hz, Some(48000.266));
	assert_eq!(
		[s.ring_now, s.ring_filtered, s.ring_min, s.ring_max, s.ring_target, s.ring_size],
		[Some(104), Some(96), Some(65), Some(128), Some(96), Some(512)]
	);
	assert_eq!([s.underruns, s.overruns, s.primes, s.silent_packets, s.fast_starts], [Some(2), Some(1), Some(2), Some(5), Some(1)]);
	assert_eq!([s.not_ready, s.sof_late, s.sof_lost, s.sof_max_interval_us], [Some(1), Some(7), Some(0), Some(1012)]);
	assert_eq!([s.fetch_min_us, s.fetch_max_us], [Some(95), Some(140)]);
	assert_eq!([s.synth_commit_max_us, s.off_cadence, s.blocks_lost], [Some(420), Some(0), Some(3)]);
	assert_eq!(s.cpu_percent, Some(0.22));
	assert_eq!([s.lock_thread_us, s.lock_isr_us], [Some(12), Some(4)]);
	assert_eq!(s.drops(), 2 + 3 + 1);
	assert!(is_last_usb_audio_line(UAC2[8]));
	assert!(is_last_usb_audio_line(UAC1[4]));
	assert!(!is_last_usb_audio_line(UAC2[4]), "the faults line is not the end");
}

#[test]
fn tolerant_lines_in_another_order_words_added_some_missing_other_lines_around() {
	let s = parse_usb_audio_stats(&[
		"some unrelated line",
		"faults: underruns 0 overruns 5 primes 0",
		"ring: level 12 now, -3 filtered, -10..40 before packets (target 96 of 256), priming",
		"usb audio (UAC1): idle (alt 0), source test tone (L 1 kHz, R 500 Hz, -6 dBFS)",
	])
	.unwrap();
	assert_eq!(s.streaming, Some(false));
	assert_eq!(s.uac, Some(1));
	assert_eq!(s.sent, None);
	assert_eq!([s.ring_filtered, s.ring_min, s.ring_max, s.ring_target, s.ring_size], [Some(-3), Some(-10), Some(40), Some(96), Some(256)]);
	assert!(s.priming);
	assert_eq!(s.drops(), 0, "overruns: the host stopped fetching, not a board dropout");
}

#[test]
fn not_a_stcu_reply_none() {
	assert!(parse_usb_audio_stats::<&str>(&[]).is_none());
	assert!(parse_usb_audio_stats(&["Stcs", "voice 3 viola"]).is_none());
}

#[test]
fn u_and_stct_the_commands_and_the_reply() {
	assert_eq!(Cmd::usb_audio(), vec![0x53, 0x74, 0x63, 0x55]);
	assert_eq!(Cmd::usb_audio_target(72).unwrap(), vec![0x53, 0x74, 0x63, 0x74, 0x30, 0x37, 0x32]);
	assert_eq!(Cmd::usb_audio_target(0).unwrap(), vec![0x53, 0x74, 0x63, 0x74, 0x30, 0x30, 0x30]);
	assert!(Cmd::usb_audio_target(48).is_err());
	assert!(Cmd::usb_audio_target(257).is_err());
	assert_eq!(parse_usb_audio_target("usb audio target 72 frames (1500 us)"), Some(72));
	assert_eq!(parse_usb_audio_target("voice 3"), None);
}
