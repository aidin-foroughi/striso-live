//! striso_proto's client against the virtual board (the firmware's own code): the version, the voice
//! list and the parameter lists while the stream runs, a voice switch, a burst of writes coalesced,
//! writes the board clamps or refuses (Q err), replies to back to back commands kept apart, the key
//! layout (StcG) against what the stream, the key list and StcN say of the keys, and an engine
//! package into a slot with its progress, as the board lists it, and the board's refusals; the
//! slot's erase holding the console, a write of 1 s failing through it as on the board.
//! What the board answers is what is expected. The client without a board: striso-proto's
//! tests/client.rs.
mod support;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::future::IntoFuture;
use std::rc::Rc;
use std::time::Duration;

use striso_proto::client::{ClientError, ParamList, Take};
use striso_proto::modules::{InstallStep, SlotState, module_install_head};
use striso_proto::protocol::{Cmd, Kind, QErr, Src, Target, apply_words, conform_value, to_float32};
use striso_proto::transport::WRITE_TIMEOUT;
use striso_proto::tuning::TUNING_KEY_LINE;
use support::{TempDir, boot, collect, run, sleep};

#[test]
fn the_parameters_words_stcw_an_icon_a_label_and_a_hover_text_for_every_parameter_in_stcps_order() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let s = boot(&rt, None).await;
		let c = &s.c;
		let voices = c.list_voices().await.expect("the voices");
		let va = voices.iter().find(|x| x.name.starts_with("va:")).expect("a va voice");
		assert!(c.select_voice(va.index).await.expect("selected").ok);
		let mut ps = c.get_params(Target::Voice).await.expect("the voice's parameters");
		let Some(w) = c.get_words().await.ok() else {
			eprintln!("skipped: this firmware has no Stcw");
			return;
		};
		assert_eq!(w.name, ps.name);
		assert_eq!(w.words.len(), ps.params.len());
		apply_words(&mut ps.params, &w.words);
		for p in &ps.params {
			assert!(!p.icon.is_empty(), "{}", p.name);
			assert!(!p.label.is_empty(), "{}", p.name);
			assert!(!p.hover.is_empty(), "{}", p.name);
		}
		assert_eq!(ps.params[0].icon, "level");
	});
}

#[test]
fn version_voices_params_voice_switch_and_parameter_writes_while_streaming() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let s = boot(&rt, None).await;
		let (b, c) = (&s.b, &s.c);
		let (keys, motions) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
		let ids = Rc::new(RefCell::new(BTreeSet::new()));
		let (k, m, i) = (keys.clone(), motions.clone(), ids.clone());
		c.set_on_stream(Some(Rc::new(move |src, id, _vals: &[i32], n| {
			if src == Src::Dis && n == 4 {
				k.set(k.get() + 1);
				i.borrow_mut().insert(id);
			}
			if src == Src::Accel && n == 7 {
				m.set(m.get() + 1);
			}
		})));
		let v = c.get_version().await.expect("the version");
		assert!(v.line.starts_with(&b.firmware_version()));
		c.start_stream(); // (the write goes out at once)

		let voices = c.list_voices().await.expect("the voices");
		assert_eq!(voices.len() as i32, b.state().voices);
		let current: Vec<_> = voices.iter().filter(|x| x.current).collect();
		assert_eq!(current.len(), 1);
		assert_eq!(current[0].index, b.state().voice);
		let p0 = c.get_params(Target::Voice).await.expect("p");
		assert_eq!(p0.name, voices[b.state().voice as usize].name);
		assert!(p0.complete);
		assert_eq!(p0.params.len() as i32, p0.count);
		let f = c.get_params(Target::Fx).await.expect("f");
		assert_eq!(f.name, "fx");
		assert!(f.complete);

		// a voice whose name has a space: the reply keeps it whole
		let spaced = voices.iter().find(|x| x.name.contains(' ')).expect("a voice with a space");
		let sel = c.select_voice(spaced.index).await.expect("selected");
		assert_eq!((sel.ok, sel.index, sel.name.as_deref()), (true, spaced.index, Some(spaced.name.as_str())));
		assert_eq!(b.state().voice, spaced.index);
		let ps = c.get_params(Target::Voice).await.expect("p");
		assert_eq!(ps.name, spaced.name);

		// a burst of writes to one parameter is coalesced; the last value wins
		let p = ps.params.iter().find(|x| x.kind == Kind::Continuous && x.max > x.min).expect("a continuous parameter").clone();
		for k in 0..=100 {
			c.set_param(Target::Voice, p.index, p.min + (p.max - p.min) * k as f64 / 200.0);
		}
		let fp = f.params.iter().find(|x| x.kind == Kind::Continuous && x.max > x.min).expect("a continuous fx parameter").clone();
		let f_target = conform_value(&fp, fp.min + 0.75 * (fp.max - fp.min));
		c.set_param(Target::Fx, fp.index, f_target);
		sleep(&rt, 80).await;
		assert_eq!(
			c.get_params(Target::Voice).await.unwrap().params[p.index as usize].value,
			conform_value(&p, p.min + (p.max - p.min) * 0.5)
		);
		assert_eq!(c.get_params(Target::Fx).await.unwrap().params[fp.index as usize].value, f_target);
		assert!(c.sent_params() < 10);

		let l = c.get_load().await.ok();
		assert!(l.is_some_and(|l| l.budget > 0));

		// a parameter past the voice's last: the board answers Q err
		let (errs, sub) = collect(&c.q_errors);
		c.set_param(Target::Voice, ps.count as u8, 1.0);
		sleep(&rt, 80).await;
		assert_eq!(*errs.borrow(), vec![QErr { target: Target::Voice, index: ps.count as u8 }]);
		drop(sub);

		// keys played on the board arrive as stream messages, with the motion sensor's; every id the
		// stream reports is a button of the board's key layout
		let layout = c.get_key_layout().await.expect("the key layout");
		let played = layout.keys[30].id;
		for k in 0..20 {
			b.inject_key(played, 2000 + 50 * k, if k == 0 { 2000 } else { 0 }, 0, 0);
			sleep(&rt, 20).await;
		}
		b.inject_key(played, 0, 0, 0, 0);
		sleep(&rt, 100).await;
		assert!(keys.get() > 5);
		assert!(motions.get() > 20);
		assert!(ids.borrow().contains(&played));
		for id in ids.borrow().iter() {
			assert!(layout.key_ids.contains(id));
		}
		assert_eq!(c.diagnostics().parser.truncated, 0);

		c.disconnect().await;
		let b2 = b.clone();
		support::until10(&rt, move || !b2.state().streaming).await; // disconnect stops the stream
	});
}

#[test]
fn touch_and_key_targets_list_write_clamp_and_errors() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let s = boot(&rt, None).await;
		let c = &s.c;
		let g = c.get_params(Target::Touch).await.expect("touch");
		assert!(g.complete);
		let k = c.get_params(Target::Keys).await.expect("keys");
		assert_eq!(k.params.len(), 61);
		let layout = c.get_key_layout().await.expect("layout");
		let names: Vec<_> = k.params.iter().map(|p| p.name.clone()).collect();
		let want: Vec<_> = layout.keys.iter().map(|k| k.name.clone()).collect();
		assert_eq!(names, want, "the key list in key-number order, named as the layout names the keys");
		let (errs, sub) = collect(&c.q_errors);
		c.set_param(Target::Keys, 5, k.params[5].max * 2.0); // out of range: the board answers Q err
		c.set_param(Target::Touch, 0, g.params[0].max * 2.0); // clamps to its max
		c.set_param(Target::Keys, 6, 1.25);
		sleep(&rt, 80).await;
		assert_eq!(*errs.borrow(), vec![QErr { target: Target::Keys, index: 5 }]);
		assert_eq!(c.get_params(Target::Touch).await.unwrap().params[0].value, g.params[0].max);
		let k2 = c.get_params(Target::Keys).await.unwrap().params;
		assert_eq!(k2[6].value, to_float32(1.25));
		assert_eq!(k2[5].value, k.params[5].value, "the refused write changed nothing");
		drop(sub);
	});
}

#[test]
fn the_key_layout_stcg_the_keys_stcn_names_and_tunes_the_same_in_12_tet() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let s = boot(&rt, None).await;
		let c = &s.c;
		let layout = c.get_key_layout().await.expect("layout");
		assert_eq!(layout.keys.len(), 61);
		assert!(layout.key_ids.iter().all(|id| *id < layout.buttons));
		assert!(!layout.flip, "the factory settings");
		let t = c.get_tuning().await.expect("the tuning");
		assert!(t.is_plain12());
		assert_eq!(t.base, layout.start_note as f64);
		// StcN by key number: its names are the layout's, and every key plays its 12-TET pitch
		let r = c
			.request(
				Cmd::tuning(),
				Box::new(|l: &str| if TUNING_KEY_LINE.is_match(l) { Take::More } else { Take::No }),
				Duration::from_millis(600),
				Duration::from_millis(90),
			)
			.await;
		let mut named = BTreeMap::new();
		for l in &r.lines {
			let f: Vec<&str> = l.split_whitespace().collect();
			named.insert(f[0].parse::<i32>().expect("a key number"), f[1].to_string());
		}
		for k in &layout.keys {
			assert_eq!(named.get(&k.n), Some(&k.name), "key {}", k.n);
			let want = (layout.start_note + 12 * k.c0 + 7 * k.c1) as f64;
			let got = t.pitch_of_button(&layout, k.id).expect("a pitch");
			assert!((got - want).abs() < 1e-4, "key {} {}: {got} != {want}", k.n, k.name);
		}
	});
}

#[test]
fn replies_to_back_to_back_commands_are_not_mixed_up() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let s = boot(&rt, None).await;
		let (b, c) = (&s.b, &s.c);
		c.start_stream(); // (the write goes out at once)
		let (voices, voice, load, fx) = futures::join!(
			c.list_voices().into_future(),
			c.get_params(Target::Voice).into_future(),
			c.get_load().into_future(),
			c.get_params(Target::Fx).into_future()
		);
		assert_eq!(voices.expect("the voices").len() as i32, b.state().voices);
		assert_eq!(voice.map(|p: ParamList| p.target), Ok(Target::Voice));
		assert!(load.expect("the load").blocks >= 0);
		assert_eq!(fx.map(|p| p.target), Ok(Target::Fx));
	});
}

/// The slot's erase holds the board's console for up to 2.2 s while its queue is full (on the
/// board 1.1 to 2.2 s; the virtual board's erases take the longest). It comes at the package's end,
/// once every byte came and was checked: the package's own writes are taken, and a write after it
/// waits for the board as a USB transfer does: one of [`WRITE_TIMEOUT`] through the erase fails
/// part way. The install goes on to its end.
#[test]
fn the_slots_erase_holds_the_console_a_one_second_write_fails_through_it_an_installs_writes_wait() {
	let _g = support::serial();
	need_library!();
	let Some(accordion) = support::test_package("accordion") else {
		eprintln!("skipped: no accordion.awvapkg ($STRISO_PACKAGE_DIR or the firmware build)");
		return;
	};
	run(|rt| async move {
		let dir = TempDir::new("sv-erase");
		let s = boot(&rt, Some(dir.file("modules.bin"))).await;
		let c = &s.c;
		let pkg = std::fs::read(&accordion).expect("the package");
		// the package 4 KB a write, as the install writes it: every piece taken (nothing is erased
		// before its end)
		c.send(module_install_head(pkg.len())).await.expect("the install's command");
		for piece in pkg.chunks(4096) {
			c.send(piece.to_vec()).await.expect("the package's pieces: taken");
		}
		// (the board's time: the transport's timeouts count it)
		let board_ms = || Duration::from_millis(s.b.time_frames() * 1000 / 48000);
		// its last byte started the slot's erase: 4 KB more (bytes the console drops) wait, and
		// fail at 1 s
		let t0 = board_ms();
		let r = c.send(vec![0; 4096]).await;
		let took = board_ms() - t0;
		assert!(r.is_err(), "a write of 1 s through the slot's erase fails");
		assert!(took >= WRITE_TIMEOUT && took < WRITE_TIMEOUT + Duration::from_millis(500), "{took:?}");
		// the rest of the erase: the install ends, and the console works again
		sleep(&rt, 3000).await;
		let slots = c.list_module_slots().await.expect("the console answers again").slots;
		assert!(slots.iter().any(|s| s.holds_engine()), "installed");
		c.install_module(&pkg, None).await.expect("installed");
		drop(s);
	});
}

/// The package: this PC's accordion from the firmware build's test packages (as
/// virtual_board.rs's engine module tests find it).
#[test]
fn engine_slots_install_with_progress_listed_as_the_board_took_it_the_boards_refusals() {
	let _g = support::serial();
	need_library!();
	let Some(accordion) = support::test_package("accordion") else {
		eprintln!("skipped: no accordion.awvapkg ($STRISO_PACKAGE_DIR or the firmware build)");
		return;
	};
	run(|rt| async move {
		let dir = TempDir::new("sv-slots");
		let s = boot(&rt, Some(dir.file("modules.bin"))).await;
		let c = &s.c;
		let all = c.list_module_slots().await.expect("the slots");
		assert!(all.limits.image > 0 && all.limits.voices > 0 && all.limits.hot > 0, "the board's limits: {:?}", all.limits);
		let slots = all.slots;
		assert!(!slots.is_empty());
		assert!(slots.iter().all(|s| s.state == SlotState::Empty));
		let own = c.list_voices().await.expect("the voices").len();
		let pkg = std::fs::read(&accordion).expect("the package");
		let seen = Rc::new(RefCell::new(Vec::new()));
		let sn = seen.clone();
		let r = c.install_module(&pkg, Some(Rc::new(move |step| sn.borrow_mut().push(step)))).await;
		let r = r.expect("installed");
		assert!(r.tag.as_deref().is_some_and(|t| !t.is_empty()), "the board's image tag");
		// the bytes it had, growing, every 4 KB before the last; then the slot it writes, once
		let seen = seen.borrow().clone();
		let (last, received) = seen.split_last().expect("progress");
		let bytes: Vec<usize> = received
			.iter()
			.map(|s| match s {
				InstallStep::Received { bytes, total } if *total == pkg.len() => *bytes,
				other => panic!("{other:?} before the write"),
			})
			.collect();
		assert_eq!(bytes.len(), (pkg.len() - 1) / 4096);
		assert!(bytes.windows(2).all(|w| w[1] > w[0]));
		let d = r.done.clone();
		assert_eq!(*last, InstallStep::Writing { slot: d.slot });
		assert_eq!(d.slot, slots[0].slot, "the first free slot");
		let listed = c.list_module_slots().await.unwrap().slots.into_iter().find(|s| s.slot == d.slot).expect("listed");
		assert_eq!(
			(listed.state, listed.id.clone(), listed.version.clone(), listed.abi),
			(SlotState::Ok, Some(d.id.clone()), Some(d.version.clone()), Some(d.abi))
		);
		assert!(listed.bytes.unwrap_or(0) > 0);
		assert_eq!(c.list_voices().await.expect("the voices").len(), own, "a new module loads at the next start");
		// refused: bytes that are no package; a slot past the last
		let junk = c.install_module(&[1, 2, 3], None).await;
		assert!(matches!(&junk, Err(ClientError::Refused(why)) if !why.is_empty()), "{junk:?}");
		let past = slots.last().unwrap().slot + 1;
		assert!(matches!(c.erase_module_slot(past).await, Err(ClientError::Refused(why)) if why.contains(&past.to_string())));
		assert_eq!(c.erase_module_slot(d.slot).await, Ok(()));
		assert!(!c.list_module_slots().await.unwrap().slots.iter().any(|s| s.holds_engine()));
		drop(s);
	});
}
