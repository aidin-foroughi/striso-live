//! Boots a virtual Striso (the board's firmware built for this computer), talks to it through the
//! same client as a real board, plays a note and renders its sound.
//!
//!     STRISO_VIRTUAL_LIB=<path to striso_virtual.dll|.dylib|.so> cargo run -p striso-virtual --example virtual_board
//!
//! (CI's virtual jobs run it on the firmware's Virtual library and check what it prints:
//! virtual_board.expected.)
use std::rc::Rc;

use striso_proto::{RealRuntime, StrisoClient};
use striso_virtual::{BoardOptions, VirtualBoard, VirtualBoardTransport};

fn main() {
	// The board, on the firmware library STRISO_VIRTUAL_LIB names.
	let lib = std::env::var("STRISO_VIRTUAL_LIB").unwrap_or_else(|_| panic!("set STRISO_VIRTUAL_LIB to a striso_virtual library"));
	let board = VirtualBoard::new(&lib, BoardOptions::default()).unwrap_or_else(|e| panic!("no virtual board: {e}"));
	println!("firmware {}", board.firmware_version());

	// A client on its console, as for a USB board: it runs on its own runtime, on this thread.
	let runtime = RealRuntime::new();
	let rt = runtime.rt();
	board.start_realtime(0);
	let client = StrisoClient::new(Rc::new(VirtualBoardTransport::new(board.clone(), rt.clone())), rt);
	let (version, voices) = runtime
		.block_on(async {
			client.connect().await?; // (the transport's UsbError; a request's is a ClientError)
			Ok::<_, Box<dyn std::error::Error>>((client.get_version().await?, client.list_voices().await?))
		})
		.unwrap_or_else(|e| panic!("the board did not answer: {e}"));
	println!("the board says firmware {}", version.fw);
	let playing = voices.iter().find(|v| v.current).map_or("?", |v| v.name.as_str());
	println!("{} voices; playing: {playing}", voices.len());
	runtime.block_on(client.disconnect());
	board.stop_realtime();

	// A key pressed (key 30, pressure and velocity about half of full scale) for a while, then the
	// sound it made: a quarter of a second of the board's USB audio.
	board.inject_key(30, 4000, 4000, 0, 0);
	board.advance_ms(200).expect("time");
	let audio = board.render(48000 / 4).expect("render");
	let peak = audio.iter().fold(0.0f32, |m, s| m.max(s.abs()));
	println!("rendered {} frames, peak {peak:.3}", audio.len() / 2);
	board.dispose();
}
