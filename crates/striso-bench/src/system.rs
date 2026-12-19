//! What the operating system says about the Striso: its USB functions and the drivers bound to
//! them (Windows: PnP through PowerShell's Get-PnpDevice, read only), its MIDI port (Windows:
//! winmm), its audio input (the audio library's device list).
use std::collections::BTreeMap;
use std::process::Command;

use serde_json::Value;

/// One device node: id, name, class, status, service.
pub type Pnp = BTreeMap<String, String>;

/// Windows: every present device node of VID F055 / PID 57C0 with its service (driver).
pub fn striso_pnp() -> Vec<Pnp> {
	if !cfg!(windows) {
		return Vec::new();
	}
	const SCRIPT: &str = r"Get-PnpDevice -PresentOnly | Where-Object { $_.InstanceId -like 'USB\VID_F055&PID_57C0*' -or $_.InstanceId -like 'SWD\MMDEVAPI*' -and $_.FriendlyName -like '*Striso*' } | ForEach-Object { $s = (Get-PnpDeviceProperty -InstanceId $_.InstanceId -KeyName 'DEVPKEY_Device_Service' -ErrorAction SilentlyContinue).Data; [pscustomobject]@{ id = $_.InstanceId; name = $_.FriendlyName; class = $_.Class; status = $_.Status; service = $s } } | ConvertTo-Json -Compress";
	let out = match Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT]).output() {
		Ok(o) => String::from_utf8_lossy(&o.stdout).trim().to_string(),
		Err(e) => return vec![Pnp::from([("error".to_string(), e.to_string())])],
	};
	if out.is_empty() {
		return Vec::new();
	}
	let j: Value = match serde_json::from_str(&out) {
		Ok(j) => j,
		Err(e) => return vec![Pnp::from([("error".to_string(), e.to_string())])],
	};
	let list = match j {
		Value::Array(l) => l,
		v => vec![v],
	};
	list.iter()
		.filter_map(Value::as_object)
		.map(|e| {
			["id", "name", "class", "status", "service"]
				.iter()
				.map(|k| {
					let v = match e.get(*k) {
						None | Some(Value::Null) => String::new(),
						Some(Value::String(s)) => s.clone(),
						Some(v) => v.to_string(),
					};
					(k.to_string(), v)
				})
				.collect()
		})
		.collect()
}

fn driver_of(pnp: &[Pnp], mi: &str) -> Option<String> {
	pnp.iter().find(|d| d.get("id").is_some_and(|i| i.to_uppercase().contains(mi))).and_then(|d| d.get("service").cloned())
}

/// The driver bound to the Striso's audio function (interface 3: MI_03), e.g. usbaudio2.
pub fn audio_driver_of(pnp: &[Pnp]) -> Option<String> {
	driver_of(pnp, "&MI_03")
}

/// The driver bound to the vendor interface (2), WinUSB for the console.
pub fn console_driver_of(pnp: &[Pnp]) -> Option<String> {
	driver_of(pnp, "&MI_02")
}

#[cfg(windows)]
mod winmm {
	#[repr(C)]
	pub struct MidiInCapsW {
		pub w_mid: u16,
		pub w_pid: u16,
		pub v_driver_version: u32,
		pub sz_pname: [u16; 32],
		pub dw_support: u32,
	}

	#[link(name = "winmm")]
	unsafe extern "system" {
		pub fn midiInGetNumDevs() -> u32;
		pub fn midiInGetDevCapsW(id: usize, caps: *mut MidiInCapsW, size: u32) -> u32;
	}
}

/// The MIDI inputs (Windows: winmm; elsewhere an empty list means "not looked up").
pub fn midi_inputs() -> Vec<String> {
	#[cfg(windows)]
	{
		let mut out = Vec::new();
		// SAFETY: plain winmm calls with a caps struct of the size given
		unsafe {
			let n = winmm::midiInGetNumDevs();
			for i in 0..n {
				let mut c: winmm::MidiInCapsW = std::mem::zeroed();
				if winmm::midiInGetDevCapsW(i as usize, &mut c, size_of::<winmm::MidiInCapsW>() as u32) != 0 {
					continue;
				}
				let end = c.sz_pname.iter().position(|&x| x == 0).unwrap_or(32);
				out.push(String::from_utf16_lossy(&c.sz_pname[..end]));
			}
		}
		out
	}
	#[cfg(not(windows))]
	{
		Vec::new()
	}
}
