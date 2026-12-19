//! The Striso's USB audio measured headlessly: see src/cli.rs for the commands.
use striso_proto::rt::RealRuntime;

fn main() {
	let args: Vec<String> = std::env::args().skip(1).collect();
	let r = RealRuntime::new();
	let code = r.block_on(striso_bench::cli::run_cli(r.rt(), args));
	// the USB threads and the audio library are done by now; exit at once
	std::process::exit(code);
}
