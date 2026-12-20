//! The app's runtime (striso_proto::rt): the controller, the session and the protocol run on
//! GPUI's foreground executor (the main thread), with its timers, so a board's reply and a frame of
//! the UI never run at the same time. In GPUI's tests the clock is GPUI's virtual one.
use std::time::{Duration, Instant};

use futures::FutureExt;
use futures::future::LocalBoxFuture;
use gpui::{BackgroundExecutor, ForegroundExecutor};
use striso_proto::rt::{Rt, Runtime};

pub struct GpuiRuntime {
	fg: ForegroundExecutor,
	bg: BackgroundExecutor,
	start: Instant,
}

impl GpuiRuntime {
	pub fn new(fg: ForegroundExecutor, bg: BackgroundExecutor) -> Self {
		let start = bg.now();
		Self { fg, bg, start }
	}

	/// the runtime of an app's context
	pub fn rt(cx: &gpui::App) -> Rt {
		Rt::new(Self::new(cx.foreground_executor().clone(), cx.background_executor().clone()))
	}
}

impl Runtime for GpuiRuntime {
	fn now(&self) -> Duration {
		self.bg.now().saturating_duration_since(self.start)
	}

	fn sleep(&self, d: Duration) -> LocalBoxFuture<'static, ()> {
		self.bg.timer(d).map(|_| ()).boxed_local()
	}

	fn spawn_detached(&self, f: LocalBoxFuture<'static, ()>) {
		self.fg.spawn(f).detach();
	}

	fn spawn_blocking(&self, f: Box<dyn FnOnce() + Send>) {
		self.bg.spawn(async move { f() }).detach();
	}
}
