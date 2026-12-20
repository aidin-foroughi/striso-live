//! Harmony: scales, chord names, roman numerals and functions, key finding.
use std::collections::BTreeSet;

use live_core::harmony::*;

fn key(s: &str) -> MusicKey {
	let (tonic, rest) = s.split_once(' ').unwrap();
	let t = match rest {
		"major" => "major",
		"minor" => "minor",
		"harmonic minor" => "harmonic",
		"melodic minor" => "melodic",
		"dorian" => "dorian",
		_ => panic!("no key type {rest}"),
	};
	make_key(pc_of(parse_note(tonic).unwrap().tpc), t).unwrap()
}

/// notes without octave numbers are placed upwards from octave 4 in the order given
fn placed(s: &str) -> Vec<SNote> {
	let mut last = i32::MIN;
	s.split_whitespace()
		.map(|x| {
			if x.ends_with(|c: char| c.is_ascii_digit()) {
				let n = parse_note(x).unwrap();
				last = n.midi.unwrap();
				return n;
			}
			let n = parse_note(&format!("{x}4")).unwrap();
			let mut midi = n.midi.unwrap();
			while midi <= last {
				midi += 12;
			}
			last = midi;
			SNote::new(n.tpc, Some(midi))
		})
		.collect()
}

#[allow(non_snake_case)]
fn A(s: &str, k: Option<&str>) -> Harmony {
	let k = k.map(key);
	analyze(&placed(s), k.as_ref()).unwrap()
}

fn name(s: &str, k: Option<&str>) -> String {
	A(s, k).name
}

fn roman(s: &str, k: &str) -> String {
	A(s, Some(k)).roman.unwrap().text()
}

const ROOTS: [&str; 12] = ["C", "G", "D", "A", "E", "B", "F#", "Db", "Ab", "Eb", "Bb", "F"];
const QUALITIES: [(&str, &[i32]); 11] = [
	("maj", &[0, 4, 1]),
	("min", &[0, -3, 1]),
	("dim", &[0, -3, -6]),
	("aug", &[0, 4, 8]),
	("7", &[0, 4, 1, -2]),
	("maj7", &[0, 4, 1, 5]),
	("m7", &[0, -3, 1, -2]),
	("m7b5", &[0, -3, -6, -2]),
	("dim7", &[0, -3, -6, -9]),
	("mmaj7", &[0, -3, 1, 5]),
	("aug7", &[0, 4, 8, -2]),
];

fn semi(f: i32) -> i32 {
	(f * 7).rem_euclid(12)
}

fn build(root_tpc: i32, fifths: &[i32], inversion: usize) -> Vec<SNote> {
	let root = 60 + semi(root_tpc) - 12;
	fifths.iter().enumerate().map(|(k, &f)| SNote::new(root_tpc + f, Some(root + semi(f) + if k < inversion { 12 } else { 0 }))).collect()
}

#[test]
fn spelling_on_the_line_of_fifths() {
	assert_eq!(tpc_name(0), "C");
	assert_eq!(tpc_name(6), "F♯");
	assert_eq!(tpc_name(-2), "B♭");
	assert_eq!(tpc_name(-9), "B♭♭");
	assert_eq!(tpc_name(-10), "E♭♭");
	assert_eq!(tpc_name(13), "F𝄪");
	let bb = parse_note("Bb3").unwrap();
	assert_eq!((bb.tpc, bb.midi), (-2, Some(58)));
	let cs = parse_note("C#4").unwrap();
	assert_eq!((cs.tpc, cs.midi), (7, Some(61)));
	let ebb = parse_note("Ebb4").unwrap();
	assert_eq!((ebb.tpc, ebb.midi), (-10, Some(62)));
	assert_eq!(pc_of(-2), 10);
}

#[test]
fn key_spelling_follows_the_smaller_signature() {
	let sp = |pc: i32, t: &str| tpc_name(spell_tonic(pc, t));
	assert_eq!(sp(10, "major"), "B♭");
	assert_eq!(sp(3, "major"), "E♭");
	assert_eq!(sp(8, "major"), "A♭");
	assert_eq!(sp(11, "major"), "B");
	assert_eq!(sp(1, "minor"), "C♯");
	assert_eq!(sp(8, "minor"), "G♯");
	assert_eq!(sp(10, "minor"), "B♭");
	assert_eq!(sp(6, "minor"), "F♯");
	assert_eq!(sp(2, "dorian"), "D");
	assert_eq!(sp(1, "mixolydian"), "D♭");
	assert_eq!(key("Bb major").name, "B♭ major");
}

#[test]
fn scales_every_type_spells_5_to_8_distinct_pitch_classes_relations_and_degrees() {
	for t in &scale_order()[1..] {
		let k = make_key(0, t).unwrap();
		assert_eq!(k.pcs.len(), scale_def(t).unwrap().fifths.as_ref().unwrap().len(), "{t}");
	}
	let bb = key("Bb major");
	assert_eq!(key_relation(Some(&bb), -2), KeyRelation::Root);
	assert_eq!(key_relation(Some(&bb), -3), KeyRelation::InScale);
	assert_eq!(key_relation(Some(&bb), 9), KeyRelation::Enharmonic);
	assert_eq!(key_relation(Some(&bb), 4), KeyRelation::Out);
	let c = key("C major");
	assert_eq!(degree_label(&c, -3), "♭3");
	assert_eq!(degree_label(&c, 6), "♯4");
	assert_eq!(degree_label(&c, 1), "5");
	assert_eq!(
		[0, 2, 4, -1, 1, 3, 5, -3, 6, -2].iter().map(|&t| solfege(&c, t)).collect::<Vec<_>>(),
		vec!["do", "re", "mi", "fa", "sol", "la", "ti", "me", "fi", "te"]
	);
}

#[test]
fn all_triad_and_seventh_qualities_all_roots_all_inversions_names() {
	let mut n = 0;
	for r in ROOTS {
		let rt = parse_note(r).unwrap().tpc;
		for (q, fifths) in QUALITIES {
			let sym = CHORD_TYPES.iter().find(|t| t.id == q).unwrap().sym;
			for inv in 0..fifths.len() {
				let ch = analyze(&build(rt, fifths, inv), None).unwrap();
				let bass = tpc_name(rt + fifths[inv]);
				let mut want = format!("{}{sym}{}", tpc_name(rt), if inv > 0 { format!("/{bass}") } else { String::new() });
				if inv == 1 && q == "m7" {
					want = format!("{bass}6");
				}
				if inv == 1 && q == "m7b5" {
					want = format!("{bass}m6");
				}
				assert_eq!(ch.name, want, "{r} {q} inversion {inv}");
				if want.starts_with(&tpc_name(rt)) {
					assert_eq!(ch.inversion, inv as i32, "{r} {q} inversion {inv}");
				}
				n += 1;
			}
		}
	}
	assert_eq!(n, 12 * (4 * 3 + 7 * 4));
}

#[test]
fn figured_bass_for_triads_and_sevenths_in_c_major() {
	let cases = [
		("C E G", "I"),
		("E G C", "I6"),
		("G C E", "I6/4"),
		("G B D F", "V7"),
		("B D F G", "V6/5"),
		("D F G B", "V4/3"),
		("F G B D", "V4/2"),
		("B D F A", "viiø7"),
		("D F A B", "viiø6/5"),
		("F A B D", "viiø4/3"),
		("F A C E", "IVmaj7"),
		("A C E F", "IVmaj6/5"),
		("C E G B", "Imaj7"),
		("D F A C", "ii7"),
	];
	for (ch, want) in cases {
		assert_eq!(roman(ch, "C major"), want, "{ch}");
	}
}

#[test]
fn diatonic_triads_and_functions_in_major_and_minor() {
	let maj: Vec<Harmony> = ["C E G", "D F A", "E G B", "F A C", "G B D", "A C E", "B D F"].iter().map(|c| A(c, Some("C major"))).collect();
	assert_eq!(maj.iter().map(|c| c.roman.as_ref().unwrap().text()).collect::<Vec<_>>(), vec!["I", "ii", "iii", "IV", "V", "vi", "vii°"]);
	assert_eq!(maj.iter().map(|c| c.func.unwrap().letter()).collect::<Vec<_>>(), vec!["T", "S", "T", "S", "D", "T", "D"]);
	let min: Vec<String> = ["A C E", "B D F", "C E G", "D F A", "E G B", "E G# B", "F A C", "G B D", "G# B D", "D F# A"]
		.iter()
		.map(|c| roman(c, "A minor"))
		.collect();
	assert_eq!(min, vec!["i", "ii°", "III", "iv", "v", "V", "VI", "VII", "vii°", "IV"]);
	assert_eq!(roman("E G# B D", "A minor"), "V7");
	assert_eq!(roman("G# B D F", "A minor"), "vii°7");
	assert_eq!(roman("B D F G#", "A minor"), "vii°6/5");
	assert_eq!(roman("B D F A", "A minor"), "iiø7");
	assert_eq!(roman("F# A C", "A minor"), "♯vi°");
	assert_eq!(A("E G# B D", Some("A minor")).func, Some(TonalFunction::Dominant));
	assert_eq!(roman("B D F#", "D dorian"), "vi");
	assert_eq!(roman("G B D", "D dorian"), "IV");
}

#[test]
fn every_minor_variant_reads_against_natural_minor_with_the_raised_6th_and_7th_diatonic() {
	for k in ["A minor", "A harmonic minor", "A melodic minor"] {
		let got: Vec<String> =
			["A C E", "C E G", "G B D F", "E G# B D", "G# B D F", "E G B", "F A C", "D F A", "C E G#", "B D# F# A", "C E G Bb", "D F# A"]
				.iter()
				.map(|c| roman(c, k))
				.collect();
		assert_eq!(got, vec!["i", "III", "VII7", "V7", "vii°7", "v", "VI", "iv", "III+", "V7/V", "V7/VI", "IV"], "{k}");
	}
}

#[test]
fn secondary_dominants_and_leading_tone_chords() {
	let c = [
		("D F# A", "V/V"),
		("D F# A C", "V7/V"),
		("F# A C D", "V6/5/V"),
		("A C# E G", "V7/ii"),
		("E G# B D", "V7/vi"),
		("B D# F# A", "V7/iii"),
		("C E G Bb", "V7/IV"),
		("E G# B", "V/vi"),
		("F# A C Eb", "vii°7/V"),
		("F# A C E", "viiø7/V"),
		("C# E G Bb", "vii°7/ii"),
		("G# B D F", "vii°7/vi"),
		("D F# A C E", "V9/V"),
	];
	for (ch, want) in c {
		let r = A(ch, Some("C major"));
		assert_eq!(r.roman.as_ref().unwrap().text(), want, "{ch}");
		assert_eq!(r.func, Some(TonalFunction::Dominant), "{ch}");
	}
	assert_eq!(A("D F# A C", Some("C major")).func_label.as_deref(), Some("Dominant of V"));
	let m = [("B D# F# A", "V7/V"), ("A C# E G", "V7/iv"), ("C E G Bb", "V7/VI"), ("D# F# A C", "vii°7/V"), ("G B D F", "VII7")];
	for (ch, want) in m {
		assert_eq!(roman(ch, "A minor"), want, "{ch}");
	}
	assert_eq!(roman("D F# A C", "A minor"), "IV7");
	assert_ne!(roman("F# A# C#", "C major"), "V/vii°");
	assert_eq!(roman("G B D F Ab", "C major"), "V7♭9");
	assert_eq!(A("G B D F Ab", Some("C major")).func, Some(TonalFunction::Dominant));
}

#[test]
fn modal_mixture_neapolitan_and_augmented_sixths() {
	let k = "C major";
	assert_eq!(roman("Ab C Eb", k), "♭VI");
	assert_eq!(roman("Bb D F", k), "♭VII");
	assert_eq!(roman("Eb G Bb", k), "♭III");
	assert_eq!(roman("F Ab C", k), "iv");
	assert_eq!(roman("D F Ab", k), "ii°");
	assert_eq!(A("Ab C Eb", Some(k)).tag, Some(ChordTag::Borrowed));
	assert_eq!(A("Ab C Eb", Some(k)).func, Some(TonalFunction::Subdominant));
	assert_eq!(A("Eb G Bb", Some(k)).func, Some(TonalFunction::Tonic));
	assert_eq!(roman("C E G", "A minor"), "III");
	assert_eq!(roman("A C# E", "A minor"), "I");
	assert_eq!(A("A C# E", Some("A minor")).tag, Some(ChordTag::Borrowed));
	assert_eq!(roman("F Ab Db", k), "N6");
	assert_eq!(A("F Ab Db", Some(k)).func, Some(TonalFunction::Subdominant));
	assert_eq!(roman("Db F Ab", k), "♭II");
	assert_eq!(roman("C# E# G#", k), "♯I", "spelled C#: not a Neapolitan");
	assert_eq!(roman("Ab C Eb F#", k), "Ger+6");
	assert_eq!(name("Ab C Eb F#", Some(k)), "A♭ Ger+6");
	assert_eq!(roman("Ab C F#", k), "It+6");
	assert_eq!(roman("Ab C D F#", k), "Fr+6");
	assert_eq!(roman("F A C D#", "A minor"), "Ger+6");
	assert_eq!(roman("F A D#", "A minor"), "It+6");
	assert_eq!(name("Ab C Eb Gb", Some(k)), "A♭7");
	assert_eq!(roman("Ab C Eb Gb", k), "♭VI7");
	assert_ne!(roman("Ab C Eb F#", k), roman("Ab C Eb Gb", k));
}

#[test]
fn omitted_fifths_doubled_notes_wide_voicings() {
	assert_eq!(name("C E Bb", None), "C7");
	assert_eq!(name("C E B", None), "Cmaj7");
	assert_eq!(name("C Eb Bb", None), "Cm7");
	assert_eq!(name("G3 B3 F4", Some("C major")), "G7");
	assert_eq!(roman("G3 B3 F4", "C major"), "V7");
	assert_eq!(name("C3 C4 E4 G4 C5 E5", None), "C");
	assert_eq!(name("E2 C4 G4 C5", None), "C/E");
	assert_eq!(roman("E2 C4 G4 C5", "C major"), "I6");
	assert_eq!(name("G2 D4 B4 F5 G5", None), "G7");
	assert_eq!(A("C E Bb", None).long, "root position");
}

#[test]
fn ambiguous_sets_the_bass_then_the_key_decides() {
	assert_eq!(name("C E G A", None), "C6");
	assert_eq!(name("A3 C4 E4 G4", None), "Am7");
	assert_eq!(name("C E G A", Some("C major")), "C6");
	assert_eq!(roman("C E G A", "C major"), "Iadd6");
	assert_eq!(name("C E G A", Some("A minor")), "Am7/C");
	assert_eq!(roman("C E G A", "A minor"), "i6/5");
	assert_eq!(name("F A C D", None), "F6");
	assert_eq!(roman("F A C D", "C major"), "ii6/5");
	assert_eq!(roman("D F A B", "A minor"), "iiø6/5");
	assert_eq!(name("D F A B", Some("A minor")), "Bm7♭5/D");
	assert_eq!(name("B D F Ab", None), "Bdim7");
	assert_eq!(name("D F Ab B", None), "Bdim7/D");
	assert_eq!(name("D F Ab Cb", None), "Ddim7");
	assert_eq!(name("C E G#", None), "Caug");
	assert_eq!(name("E G# C", None), "Caug/E");
	assert_eq!(name("E G# B#", None), "Eaug");
	assert_eq!(roman("G# B D F", "A minor"), "vii°7");
	assert_eq!(roman("B D F G#", "A minor"), "vii°6/5");
}

#[test]
fn suspended_added_extended_and_altered_chords() {
	let want = [
		("C D G", "Csus2"),
		("C F G", "Csus4"),
		("C F G Bb", "C7sus4"),
		("C F Bb", "C7sus4"),
		("C E G A", "C6"),
		("C Eb G A", "Cm6"),
		("C E G D5", "Cadd9"),
		("C Eb G D5", "Cm(add9)"),
		("C E G A D5", "C6/9"),
		("C E G Bb D5", "C9"),
		("C E G B D5", "Cmaj9"),
		("C Eb G Bb D5", "Cm9"),
		("C E G Bb Db5", "C7♭9"),
		("C E G Bb D#5", "C7♯9"),
		("C E G Bb F#5", "C7♯11"),
		("C E G Bb Ab5", "C7♭13"),
		("C E Bb D5 F5", "C11"),
		("C Eb G Bb F5", "Cm11"),
		("C E G Bb A5", "C13"),
		("C E G B A5", "Cmaj13"),
		("C E G# Bb", "C7♯5"),
		("C E Gb Bb", "C7♭5"),
		("C E G# B", "Cmaj7♯5"),
		("C Eb G B", "Cm(maj7)"),
		("C Eb Gb Bbb", "Cdim7"),
		("C Eb Gb", "Cdim"),
		("C Eb Gb Bb", "Cm7♭5"),
	];
	for (ch, n) in want {
		assert_eq!(name(ch, None), n, "{ch}");
	}
	assert_eq!(A("C Eb Gb Bb", None).alt.as_deref(), Some("Cø7"));
	assert_eq!(roman("C E G Bb D5", "F major"), "V9");
}

#[test]
fn one_and_two_notes() {
	let one = A("D4", Some("C major"));
	assert_eq!(
		(one.kind, one.name.as_str(), one.degree.as_deref(), one.solfege_name.as_deref()),
		(HarmonyKind::Note, "D", Some("2"), Some("re"))
	);
	assert_eq!(A("D3 D4", None).kind, HarmonyKind::Note, "octaves are one pitch class");
	let iv = |s: &str| {
		let r = A(s, None);
		(r.name, r.long)
	};
	assert_eq!(iv("C4 E4"), ("M3".into(), "major third".into()));
	assert_eq!(iv("C4 Eb4"), ("m3".into(), "minor third".into()));
	assert_eq!(iv("C4 D#4"), ("A2".into(), "augmented second".into()));
	assert_eq!(iv("C4 G4"), ("C5".into(), "perfect fifth".into()));
	assert_eq!(iv("G3 C4"), ("P4".into(), "perfect fourth".into()));
	assert_eq!(iv("B3 F4"), ("d5".into(), "tritone (diminished fifth)".into()));
	assert_eq!(iv("F4 B4"), ("A4".into(), "tritone (augmented fourth)".into()));
	assert_eq!(iv("C4 E5"), ("M3".into(), "major third (compound)".into()));
}

#[test]
fn clusters_with_no_common_name_say_so() {
	let r = A("C Db D Eb", None);
	assert_eq!(r.kind, HarmonyKind::Cluster);
	assert_eq!(r.notes, vec!["C", "D♭", "D", "E♭"]);
}

#[test]
fn key_finding_with_krumhansl_profiles() {
	let mut kf = KeyFinder::new(10.0);
	let feed = |kf: &mut KeyFinder, s: &str| {
		for n in s.split(' ') {
			kf.add(&[(pc_of(parse_note(n).unwrap().tpc), 1.0)], 0.5);
		}
	};
	for _ in 0..6 {
		feed(&mut kf, "C D E F G A B C E G C");
	}
	assert_eq!(kf.estimate().unwrap().name, "C major");
	kf.clear();
	for _ in 0..6 {
		feed(&mut kf, "A B C D E F G# A C E A E");
	}
	assert_eq!(kf.estimate().unwrap().name, "A minor");
	kf.clear();
	for _ in 0..6 {
		feed(&mut kf, "Bb C D Eb F G A Bb D F Bb");
	}
	assert_eq!(kf.estimate().unwrap().name, "B♭ major");
	assert!(KeyFinder::default().estimate().is_none());
}

// scale library -----------------------------------------------------------------------------------

fn spelled(id: &str, pc: i32) -> String {
	let k = make_key(pc, id).unwrap();
	scale_def(id).unwrap().fifths.as_ref().unwrap().iter().map(|f| tpc_name(k.tonic + f)).collect::<Vec<_>>().join(" ")
}

#[test]
fn scale_library_spellings_in_their_keys_sharps_or_flats_by_the_smaller_signature() {
	assert_eq!(spelled("phrygdom", 6), "F♯ G A♯ B C♯ D E");
	assert_eq!(spelled("neapmin", 3), "E♭ F♭ G♭ A♭ B♭ C♭ D");
	assert_eq!(spelled("altered", 2), "D E♭ F G♭ A♭ B♭ C");
	assert_eq!(spelled("bebopdom", 0), "C D E F G A B♭ B");
	assert_eq!(spelled("hungmin", 9), "A B C D♯ E F G♯");
	assert_eq!(spelled("lyddom", 7), "G A B C♯ D E F");
	assert_eq!(spelled("harmmajor", 10), "B♭ C D E♭ F G♭ A");
	assert_eq!(spelled("bh6dim", 0), "C D E F G A♭ A B");
	assert_eq!(spelled("hirajoshi", 4), "E F♯ G B C");
	assert_eq!(spelled("ultralocrian", 2), "D E♭ F G♭ A♭ B♭ C♭");
	assert_eq!(spelled("enigmatic", 0), "C D♭ E F♯ G♯ A♯ B");
	assert_eq!(spelled("dorian4", 2), "D E F G♯ A B C");
	assert_eq!(spelled("neapmaj", 7), "G A♭ B♭ C D E F♯");
	assert_eq!(spelled("bebopdor", 2), "D E F F♯ G A B C");
	assert_eq!(spelled("insen", 4), "E F A B D");
	assert_eq!(spelled("augmented", 0), "C E♭ E G G♯ B");
	assert_eq!(spelled("dblharm", 4), "E F G♯ A B C D♯");
	assert_eq!(spelled("chromatic", 0).split(' ').count(), 12);
}

#[test]
fn scale_library_formulas_groups_and_every_scale_distinct_and_numbered() {
	assert_eq!(scale_formula("harmonic"), "1 2 ♭3 4 5 ♭6 ♮7");
	assert_eq!(scale_formula("lydaug"), "1 2 3 ♯4 ♯5 6 7");
	assert_eq!(scale_formula("ultralocrian"), "1 ♭2 ♭3 ♭4 ♭5 ♭6 𝄫7");
	assert_eq!(scale_formula("bh7b5dim"), "1 2 3 4 ♭5 ♭6 ♭7 ♮7");
	assert!(scales().len() >= 60);
	for (g, ids) in SCALE_GROUPS {
		for id in ids {
			assert!(scale_def(id).is_some(), "{g}: {id}");
		}
	}
	for id in &scale_order()[1..] {
		let f = scale_def(id).unwrap().fifths.as_ref().unwrap();
		let pcs: BTreeSet<i32> = f.iter().map(|x| (x * 7).rem_euclid(12)).collect();
		assert_eq!(pcs.len(), f.len(), "{id} has two notes on one pitch");
		assert_eq!(f[0], 0, "{id}");
		for pc in 0..12 {
			let k = make_key(pc, id).unwrap();
			assert_eq!(k.degree_fifths.len(), 7, "{id}");
		}
	}
}

#[test]
fn scale_library_every_chord_in_every_scale_and_key_gets_a_reading_never_a_crash() {
	let chords = ["C E G", "D F A C", "G B D F", "F A C", "B D F", "E G# B", "Db F Ab", "Ab C Eb F#", "C Eb Gb Bbb", "C D"];
	for id in &scale_order()[1..] {
		for pc in [0, 3, 6, 9, 10] {
			let k = make_key(pc, id).unwrap();
			for ch in chords {
				let a = analyze(&placed(ch), Some(&k));
				assert!(a.is_some(), "{id} {pc} {ch}");
				let a = a.unwrap();
				if a.kind == HarmonyKind::Chord {
					assert!(a.roman.is_some(), "{id} {pc} {ch}");
				}
			}
		}
	}
}

#[test]
fn scale_library_barry_harris_alternate_tones_of_the_sixth_chord_and_the_diminished_chord() {
	let c = make_key(0, "bh6dim").unwrap();
	assert_eq!(barry_harris_text(Some(&c)).as_deref(), Some("C6 (C E G A) + B°7 (B D F A♭)"));
	assert_eq!(barry_harris_role(Some(&c), parse_note("E").unwrap().tpc), Some(BarryHarrisRole::Chord));
	assert_eq!(barry_harris_role(Some(&c), parse_note("Ab").unwrap().tpc), Some(BarryHarrisRole::Dim));
	assert_eq!(barry_harris_role(Some(&c), parse_note("F#").unwrap().tpc), None);
	assert_eq!(barry_harris_text(make_key(9, "bhm6dim").as_ref()).as_deref(), Some("Am6 (A C E F♯) + G♯°7 (G♯ B D F)"));
	assert_eq!(barry_harris_text(make_key(7, "bh7dim").as_ref()).as_deref(), Some("G7 (G B D F) + F♯°7 (F♯ A C E♭)"));
	assert_eq!(barry_harris_text(make_key(0, "bh7b5dim").as_ref()).as_deref(), Some("C7♭5 (C E G♭ B♭) + B°7 (B D F A♭)"));
	assert_eq!(barry_harris_text(make_key(0, "major").as_ref()), None);
	// a C6 chord in C major 6th diminished is still I
	assert_eq!(roman("C E G A", "C major"), "Iadd6");
	assert_eq!(analyze(&placed("C E G A"), Some(&c)).unwrap().roman.unwrap().text(), "Iadd6");
}
