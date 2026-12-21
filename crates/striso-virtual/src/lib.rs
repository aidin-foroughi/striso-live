//! The virtual Striso board: the firmware's own code (synth control, every voice engine and the
//! effects, the USB console protocol, the config store) as a library on the PC, from
//! striso-control-firmware (virtual/, the striso_virtual library), loaded at run time (a port of
//! the Dart package striso_virtual). Behind [`VirtualBoardTransport`] it is a board on USB to the
//! client; [`VirtualBoard`] renders its audio, injects keys and motion and shows its LEDs;
//! [`VirtualPlayer`] plays it by hand.
pub mod bindings;
pub mod board;
pub mod factory;
pub mod player;
pub mod transport;

pub use bindings::{
	LoadFailure, LoadFailureKind, SV_API_VERSION, SV_FLASH_SIZE, SV_LED_DIM, SV_LED_OFF, SV_LED_ON, SV_TEST_FX_INIT, SV_TEST_MOTION_OFF,
	SV_USB_ATTACHED, SV_USB_BOOTLOADER, SV_USB_DETACHED, StrisoVirtualLib, library_name, striso_virtual_candidates,
};
pub use board::{BoardError, BoardHold, BoardOptions, VirtualBoard, VirtualLeds, VirtualState};
pub use factory::{factory_store, seed_store};
pub use player::VirtualPlayer;
pub use transport::{VirtualBoardTransport, WRITE_RETRY, WRITE_STALL, write_all, write_pieces};
