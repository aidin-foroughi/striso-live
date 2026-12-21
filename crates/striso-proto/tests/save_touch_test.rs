//! Save to Striso's half on the computer: the firmware's config (Stcc, recorded from the virtual
//! board in tests/fixtures/config_uf2.txt) read from its reply, the guard on what may be written, and
//! the copy to the one Striso update drive after a backup. The config itself is the firmware's: the
//! app builds none. No board is involved.
mod support;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use striso_proto::rt::RealRuntime;
use striso_proto::save_touch::*;
use support::read_fixture;

fn reply() -> Vec<String> {
	read_fixture("config_uf2.txt").get("c")
}

fn refuses(r: Result<impl std::fmt::Debug, ConfigError>, what: &str) {
	match r {
		Err(e) => assert!(e.message.contains(what), "{:?} does not say {what:?}", e.message),
		Ok(v) => panic!("not refused ({what}): {v:?}"),
	}
}

fn set_u32(d: &mut [u8], o: usize, v: u32) {
	d[o..o + 4].copy_from_slice(&v.to_le_bytes());
}

#[test]
fn the_firmware_s_stcc_reply_its_bytes_whole_uf2_blocks_of_the_config_area() {
	let r = reply();
	let data = parse_config_reply(&r).unwrap();
	assert_eq!(data.len(), r[0].split(' ').next_back().unwrap().parse::<usize>().unwrap());
	assert_eq!(data.len() % 512, 0);
	check_config_uf2(&data).unwrap();
	// the records are the firmware's: its header record and the save's preset
	assert_eq!(&data[32..48], b"MConfig v1.0    ");
	assert!(data.windows(16).any(|w| w == b"iGpreset1       "));
}

#[test]
fn a_reply_that_is_not_whole_not_hex_or_the_board_s_refusal_no_bytes() {
	let r = reply();
	refuses(parse_config_reply(&r[..r.len() - 1]), "whole");
	let mut skip = vec![r[0].clone()];
	skip.extend(r[2..].iter().cloned());
	refuses(parse_config_reply(&skip), "whole");
	refuses(parse_config_reply(&[r[0].as_str(), "zz", "c end"]), "not hex");
	refuses(parse_config_reply(&["c err too large: 9000 records"]), "too large: 9000 records");
	refuses(parse_config_reply::<String>(&[]), "whole");
}

#[test]
fn the_guard_only_striso_config_blocks_inside_0x08020000_to_0x08040000() {
	let data = parse_config_reply(&reply()).unwrap();
	refuses(check_config_uf2(&[]), "not a config UF2");
	refuses(check_config_uf2(&[0u8; 100]), "not a config UF2");
	let mut outside = data.clone();
	set_u32(&mut outside, 12, 0x08000000);
	refuses(check_config_uf2(&outside), "outside 0x08020000-0x08040000");
	let mut foreign = data.clone();
	set_u32(&mut foreign, 28, 0x12345678);
	refuses(check_config_uf2(&foreign), "not a Striso UF2 block");
}

/// The firmware tool's check (fw-cli 12): whole, in order, every block of the config's own size,
/// the family flag set, main flash.
#[test]
fn the_guard_a_config_cut_short_out_of_order_or_of_other_blocks_is_refused() {
	let one = parse_config_reply(&reply()).unwrap();
	// the recorded config's block, and a second after it: a config of two blocks
	let mut data = [one[..512].to_vec(), one[..512].to_vec()].concat();
	set_u32(&mut data, 24, 2);
	set_u32(&mut data, 512 + 20, 1);
	set_u32(&mut data, 512 + 24, 2);
	let at = u32::from_le_bytes(data[12..16].try_into().unwrap());
	set_u32(&mut data, 512 + 12, at + 256);
	check_config_uf2(&data).unwrap();
	refuses(check_config_uf2(&data[..512]), "out of order");
	let swapped = [&data[512..], &data[..512]].concat();
	refuses(check_config_uf2(&swapped), "out of order");
	let mut size = data.clone();
	set_u32(&mut size, 16, 255);
	refuses(check_config_uf2(&size), "not a main-flash block of the size it should be");
	let mut not_main = data.clone();
	not_main[8] |= 1;
	refuses(check_config_uf2(&not_main), "not a main-flash block");
	let mut no_flag = data.clone();
	no_flag[9] &= !0x20;
	refuses(check_config_uf2(&no_flag), "not a Striso UF2 block");
	let mut end = data.clone();
	end[508] ^= 1;
	refuses(check_config_uf2(&end), "not a Striso UF2 block");
}

#[test]
fn a_backup_is_named_by_its_time_and_written_whole() {
	let dir = std::env::temp_dir().join(format!("striso-proto-backup-{}", std::process::id()));
	let p = write_backup(&dir.join("deeper"), b"the old config").unwrap();
	let name = p.file_name().unwrap().to_string_lossy().into_owned();
	assert!(name.starts_with("config_20") && name.ends_with(".uf2") && name.len() == "config_2026-12-20_123456.uf2".len(), "{name}");
	assert_eq!(std::fs::read(&p).unwrap(), b"the old config");
	let _ = std::fs::remove_dir_all(&dir);
}

// save to a drive ---------------------------------------------------------------------------------

static N: AtomicUsize = AtomicUsize::new(0);

/// A fresh directory for one test, removed when dropped.
struct Tmp(PathBuf);

impl Tmp {
	fn new() -> Self {
		let p = std::env::temp_dir().join(format!("striso_save_{}_{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
		let _ = std::fs::remove_dir_all(&p);
		std::fs::create_dir_all(&p).unwrap();
		Self(p)
	}

	fn drive(&self, name: &str, info: &str) -> PathBuf {
		let d = self.0.join(name);
		std::fs::create_dir_all(&d).unwrap();
		std::fs::write(d.join("INFO_UF2.TXT"), info).unwrap();
		std::fs::write(d.join("CONFIG.UF2"), previous()).unwrap();
		d
	}

	fn roots(&self) -> Box<dyn Fn() -> Vec<String>> {
		let p = self.0.clone();
		Box::new(move || {
			std::fs::read_dir(&p)
				.unwrap()
				.flatten()
				.filter(|e| e.path().is_dir())
				.map(|e| e.path().to_string_lossy().into_owned())
				.collect()
		})
	}

	fn backups(&self) -> String {
		self.0.join("backups").to_string_lossy().into_owned()
	}
}

impl Drop for Tmp {
	fn drop(&mut self) {
		let _ = std::fs::remove_dir_all(&self.0);
	}
}

fn previous() -> Vec<u8> {
	(0..512).map(|i| (i & 0xff) as u8).collect()
}

fn exists(p: &Path) -> bool {
	p.exists()
}

#[test]
fn save_to_a_drive_writes_the_firmware_s_config_as_newcfg_uf2_to_the_one_striso_drive_after_a_backup_waits_for_the_restart() {
	let tmp = Tmp::new();
	let config = parse_config_reply(&reply()).unwrap();
	let striso = tmp.drive("S", "UF2 Bootloader v1.0\r\nModel: Striso control board\r\n");
	tmp.drive("X", "UF2 Bootloader\r\nModel: some other board\r\n");
	let steps = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
	let s2 = steps.clone();
	let real = RealRuntime::new();
	let rt = real.rt();
	let mut o = SaveTouchOptions::new(tmp.backups());
	o.progress = Some(Box::new(move |t| s2.borrow_mut().push(t.to_string())));
	o.roots = Some(tmp.roots());
	o.reboot_timeout = Duration::from_secs(10);
	let (r, written) = real.block_on(async {
		let save = save_touch(&rt, &config, o);
		// the board reboots once the file is written: the drive goes away
		let watch = async {
			while !exists(&striso.join("NEWCFG.UF2")) {
				rt.sleep(Duration::from_millis(50)).await;
			}
			rt.sleep(Duration::from_millis(100)).await;
			let written = std::fs::read(striso.join("NEWCFG.UF2")).unwrap();
			std::fs::remove_file(striso.join("INFO_UF2.TXT")).unwrap();
			written
		};
		futures::join!(save, watch)
	});
	assert!(r.ok, "{}", r.message);
	assert_eq!(written, config, "the bytes as the firmware built them");
	assert_eq!(std::fs::read(r.backup_path.unwrap()).unwrap(), previous());
	assert!(!exists(&tmp.0.join("X/NEWCFG.UF2")), "the other drive is not touched");
	assert!(steps.borrow()[0].contains("update drive"));
}

#[test]
fn save_to_a_drive_two_striso_drives_refuses_and_writes_nothing() {
	let tmp = Tmp::new();
	let config = parse_config_reply(&reply()).unwrap();
	tmp.drive("A", "Model: Striso");
	tmp.drive("B", "Model: Striso");
	let real = RealRuntime::new();
	let mut o = SaveTouchOptions::new(tmp.backups());
	o.roots = Some(tmp.roots());
	let r = real.block_on(save_touch(&real.rt(), &config, o));
	assert!(!r.ok);
	assert!(r.message.contains("more than one"));
	assert!(!exists(&tmp.0.join("A/NEWCFG.UF2")) && !exists(&tmp.0.join("B/NEWCFG.UF2")));
}

#[test]
fn save_to_a_drive_no_drive_times_out_nothing_written_a_config_outside_the_area_refused_before_anything() {
	let tmp = Tmp::new();
	let config = parse_config_reply(&reply()).unwrap();
	let real = RealRuntime::new();
	let mut o = SaveTouchOptions::new(tmp.backups());
	o.roots = Some(tmp.roots());
	o.drive_timeout = Duration::from_millis(300);
	let r = real.block_on(save_touch(&real.rt(), &config, o));
	assert!(!r.ok);
	assert!(r.message.contains("timed out"));
	tmp.drive("S", "Model: Striso");
	let mut bad = config.clone();
	set_u32(&mut bad, 12, 0x08000000);
	let mut o = SaveTouchOptions::new(tmp.backups());
	o.roots = Some(tmp.roots());
	let refused = real.block_on(save_touch(&real.rt(), &bad, o));
	assert!(!refused.ok);
	assert!(refused.message.contains("outside 0x08020000-0x08040000"), "{}", refused.message);
	assert!(!exists(&tmp.0.join("S/NEWCFG.UF2")));
	assert!(!exists(&tmp.0.join("backups")), "refused before the backup");
}

#[test]
fn save_to_a_drive_fake_save_every_step_but_the_drive_fail_says_so() {
	let tmp = Tmp::new();
	let config = parse_config_reply(&reply()).unwrap();
	let real = RealRuntime::new();
	let no_drive = || -> Box<dyn Fn() -> Vec<String>> { Box::new(|| panic!("no drive is looked for")) };
	let mut o = SaveTouchOptions::new(tmp.backups());
	o.fake = Some(FakeSave::Ok);
	o.roots = Some(no_drive());
	let ok = real.block_on(save_touch(&real.rt(), &config, o));
	assert!(ok.ok, "{}", ok.message);
	let mut o = SaveTouchOptions::new(tmp.backups());
	o.fake = Some(FakeSave::Fail);
	o.roots = Some(no_drive());
	let fail = real.block_on(save_touch(&real.rt(), &config, o));
	assert!(!fail.ok);
	assert!(fail.message.contains("fake save failure"));
}

#[test]
fn a_backups_name_is_its_utc_time() {
	let t = std::time::UNIX_EPOCH + Duration::from_secs(1_797_616_560);
	assert_eq!(striso_proto::save_touch::stamp(t), "2026-12-18_175600");
	assert_eq!(striso_proto::save_touch::stamp(std::time::UNIX_EPOCH), "1970-01-01_000000");
}

#[test]
fn a_replaced_drive_is_refused_even_at_the_same_path() {
	let tmp = Tmp::new();
	let config = parse_config_reply(&reply()).unwrap();
	let drive = tmp.drive("A", "Striso Serial: A");
	let other = tmp.drive("B", "Striso Serial: B");
	let mut o = SaveTouchOptions::new(tmp.backups());
	let path = drive.clone();
	o.roots = Some(Box::new(move || vec![path.display().to_string()]));
	let path = drive.clone();
	o.progress = Some(Box::new(move |t| {
		if t.starts_with("Writing") {
			std::fs::rename(&path, path.with_extension("old")).unwrap();
			std::fs::rename(&other, &path).unwrap();
		}
	}));
	let rt = RealRuntime::new();
	let r = rt.block_on(save_touch(&rt.rt(), &config, o));
	assert!(!r.ok);
	assert!(r.backup_path.is_some());
	assert!(!drive.join("NEWCFG.UF2").exists());
	let a = write_backup(&tmp.0, b"A").unwrap();
	let b = write_backup(&tmp.0, b"B").unwrap();
	assert_ne!(a, b);
	assert_eq!(std::fs::read(a).unwrap(), b"A");
}
