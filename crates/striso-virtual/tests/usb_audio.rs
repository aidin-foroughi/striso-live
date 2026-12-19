//! striso_proto's client asking the virtual board for its USB audio counters (StcU) and setting its
//! ring target (Stct): the board answers in the UAC2 firmware's layout. The parser against both
//! firmwares' layouts: striso-proto's tests/usb_audio_stats.rs.
mod support;

use support::{boot, run};

#[test]
fn u_and_t_on_the_virtual_board_its_counters_and_the_ring_target_it_reports() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let s = boot(&rt, None).await;
		let c = &s.c;
		let st = c.get_usb_audio_stats().await.expect("the counters");
		assert_eq!(st.uac, Some(2));
		assert_eq!(st.streaming, Some(false), "no host streams the virtual board's USB audio");
		assert_eq!(st.drops(), 0);
		let target = st.ring_target.expect("a ring target") as i32;
		assert_eq!(c.set_usb_audio_target(0).await, Some(target), "0 only asks");
		let other = if target == 80 { 96 } else { 80 };
		assert_eq!(c.set_usb_audio_target(other).await, Some(other));
		assert_eq!(c.get_usb_audio_stats().await.expect("again").ring_target, Some(other as i64));
	});
}
