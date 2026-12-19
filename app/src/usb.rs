//! The Striso's USB console as the session sees it: striso-usb's service (nusb: WinUSB, IOKit,
//! usbfs), started on first use. Its log lines go to the app's log.
use std::rc::Rc;

use futures::FutureExt;
use futures::future::LocalBoxFuture;
use striso_proto::Transport;
use striso_usb::UsbService;

use crate::session::session::{Probe, UsbBackend};

#[derive(Default)]
pub struct NativeUsbBackend {
	svc: UsbService,
}

impl NativeUsbBackend {
	pub fn new() -> Self {
		Self::default()
	}
}

impl UsbBackend for NativeUsbBackend {
	fn probe(&self) -> LocalBoxFuture<'static, Result<Probe, String>> {
		let p = self.svc.probe();
		async move {
			let r = p.await;
			Ok(Probe { present: r.present, at: r.where_ })
		}
		.boxed_local()
	}

	fn transport(&self) -> Rc<dyn Transport> {
		Rc::new(self.svc.transport())
	}

	fn dispose(&self) -> LocalBoxFuture<'static, ()> {
		self.svc.dispose();
		async {}.boxed_local()
	}
}
