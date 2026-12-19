//! Striso Live: the live companion for the Striso board. The app (the window, the screens, the
//! controller) over the crates that talk to the board (striso-proto, striso-usb, striso-virtual,
//! striso-audio).
//!   gpui_rt.rs   the runtime the controller runs on: GPUI's foreground executor
//!   theme.rs     the design tokens (DESIGN.md; tokens.rs generated from design/tokens.json)
//!   ui/          the window and its screens
pub mod gpui_rt;
#[rustfmt::skip]
#[allow(dead_code)]
mod param_icons;
pub mod theme;
#[rustfmt::skip]
#[allow(dead_code)]
mod tokens;
pub mod ui;

use std::borrow::Cow;

use gpui::{App, Bounds, Point, TitlebarOptions, WindowBounds, WindowKind, WindowOptions, point, px, size};

/// the window's size at the start and its least (DESIGN.md; the Flutter runner's 1480 x 960, and
/// Sizes.minWidth / minHeight)
pub const WINDOW_SIZE: (f32, f32) = (1480.0, 960.0);
pub const WINDOW_MIN: (f32, f32) = (theme::MIN_WIDTH, theme::MIN_HEIGHT);

/// Inter into the text system (compiled in: the app installs no font)
pub fn load_fonts(cx: &App) {
	if let Err(e) = cx.text_system().add_fonts(vec![Cow::Borrowed(theme::INTER)]) {
		eprintln!("Striso Live: the font did not load: {e:#}");
	}
}

/// The app's window: the screen fills it, under no title bar of the OS's (the header is the bar);
/// the frame stays the OS's (its resize edges, snapping, shadow, system menu). macOS: the traffic
/// lights centred in the bar's height, 16 px in. `offscreen`: placed out of sight and not focused
/// (tool/window_alive.ps1).
pub fn window_options(cx: &App, offscreen: bool) -> WindowOptions {
	let mut bounds = Bounds::centered(None, size(px(WINDOW_SIZE.0), px(WINDOW_SIZE.1)), cx);
	if offscreen {
		bounds.origin = Point { x: px(-32000.0), y: px(-32000.0) };
	}
	WindowOptions {
		window_bounds: Some(WindowBounds::Windowed(bounds)),
		titlebar: Some(TitlebarOptions {
			title: Some("Striso Live".into()),
			appears_transparent: true,
			traffic_light_position: Some(point(px(16.0), px((theme::HEADER - 14.0) / 2.0))),
		}),
		window_min_size: Some(size(px(WINDOW_MIN.0), px(WINDOW_MIN.1))),
		show: true,
		focus: !offscreen,
		kind: WindowKind::Normal,
		app_owns_titlebar_drag: cfg!(target_os = "macos"),
		app_id: Some("striso-live".into()),
		window_decorations: if cfg!(all(unix, not(target_os = "macos"))) { Some(gpui::WindowDecorations::Client) } else { None },
		..Default::default()
	}
}
