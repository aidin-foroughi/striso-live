//! The active instrument, as the UI and the domain logic see it (docs/architecture.md): the
//! console protocol (StrisoClient), what it can do (BoardCapabilities), what plays it by hand,
//! where Save writes, and when it is gone. The Striso over USB and the virtual Striso implement it;
//! nothing above this asks which one plays: it asks the capabilities.
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use futures::FutureExt;
use futures::future::LocalBoxFuture;
use striso_proto::client::StrisoClient;
use striso_proto::playable::PlayableBoard;
use striso_proto::rt::Rt;
use striso_proto::{Transport, UsbError};

use super::machine::Mode;

/// What the board that plays can do, and how the app names it. The Striso's board and Virtual's
/// each fill it in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoardCapabilities {
	/// In a sentence: "the Striso", "Virtual"; `short` on a button: "Striso", "Virtual".
	pub name: &'static str,
	pub short: &'static str,
	/// Next to the sound's name (None: none): "VIRTUAL".
	pub tag: Option<&'static str>,
	/// A device on this computer's USB: it can be unplugged and comes back by itself, its USB audio
	/// is Through PC's input, its USB audio statistics are read.
	pub usb: bool,
	/// The app starts it again at once, so an engine put on a slot or erased takes effect now (else
	/// at its next power-up).
	pub restarts: bool,
	/// This computer's MIDI controllers play it (its own USB-MIDI input): the first time it plays,
	/// every input is chosen.
	pub midi_in: bool,
	/// Its settings are kept on this computer: Save writes its own update drive, then the flash is
	/// kept.
	pub kept_here: bool,
	/// The problem when its firmware is too old, before "(found …)".
	pub outdated: &'static str,
}

impl BoardCapabilities {
	pub const STRISO: BoardCapabilities = BoardCapabilities {
		name: "the Striso",
		short: "Striso",
		tag: None,
		usb: true,
		restarts: false,
		midi_in: false,
		kept_here: false,
		outdated: "This Striso needs a firmware update to work with Striso Live",
	};

	pub const VIRTUAL: BoardCapabilities = BoardCapabilities {
		name: "Virtual",
		short: "Virtual",
		tag: Some("VIRTUAL"),
		usb: false,
		restarts: true,
		midi_in: true,
		kept_here: true,
		outdated: "This build is too old for Striso Live",
	};
}

pub trait Board {
	fn mode(&self) -> Mode;

	fn caps(&self) -> &'static BoardCapabilities;

	/// For the status and the log: "Striso", "Virtual Striso (2026-10-24 v2.2.4-80)".
	fn label(&self) -> String;

	/// The console protocol: version, lists, voice select, parameters, K, N, X, Y, y, load.
	fn client(&self) -> Rc<StrisoClient>;

	/// The board view plays it by hand (the virtual Striso), or None.
	fn hand(&self) -> Option<Rc<dyn PlayableBoard>> {
		None
	}

	/// Where Save to Striso finds the bootloader's drive: None for the computer's drives.
	fn save_roots(&self) -> Option<Vec<PathBuf>> {
		None
	}

	/// Opens the console; a UsbError when it cannot.
	fn open(&self) -> LocalBoxFuture<'static, Result<(), UsbError>> {
		let c = self.client();
		async move { c.connect().await }.boxed_local()
	}

	/// Stream off, the console released. Idempotent.
	fn close(&self) -> LocalBoxFuture<'static, ()>;
}

/// The client let go of, waiting at most 2 s for it.
pub fn close_client(rt: &Rt, c: Rc<StrisoClient>) -> LocalBoxFuture<'static, ()> {
	let rt = rt.clone();
	async move {
		let _ = rt.timeout(Duration::from_secs(2), c.disconnect()).await;
	}
	.boxed_local()
}

/// The Striso over its USB console.
pub struct StrisoBoard {
	rt: Rt,
	client: Rc<StrisoClient>,
}

impl StrisoBoard {
	pub fn new(rt: &Rt, t: Rc<dyn Transport>) -> Self {
		Self { rt: rt.clone(), client: StrisoClient::new(rt.clone(), t) }
	}
}

impl Board for StrisoBoard {
	fn mode(&self) -> Mode {
		Mode::Striso
	}

	fn caps(&self) -> &'static BoardCapabilities {
		&BoardCapabilities::STRISO
	}

	fn label(&self) -> String {
		"Striso".into()
	}

	fn client(&self) -> Rc<StrisoClient> {
		self.client.clone()
	}

	fn close(&self) -> LocalBoxFuture<'static, ()> {
		close_client(&self.rt, self.client.clone())
	}
}
