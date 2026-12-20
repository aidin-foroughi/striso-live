//! The mapping behind the board's colouring: scale degree per spelled note, tonal function per
//! degree and scale, the role of each pitch class in a recognised chord.
use std::collections::BTreeMap;

use live_core::harmony::*;

const T: TonalFunction = TonalFunction::Tonic;
const S: TonalFunction = TonalFunction::Subdominant;
const D: TonalFunction = TonalFunction::Dominant;

/// Functions of a key's scale notes in scale order, as 'T S D' letters.
fn functions(pc: i32, scale: &str) -> String {
	let k = make_key(pc, scale).unwrap();
	let f = scale_def(scale).unwrap().fifths.as_ref().unwrap();
	f.iter().map(|x| tonal_function(Some(&k), k.tonic + x).unwrap().name()[..1].to_uppercase()).collect::<Vec<_>>().join(" ")
}

fn tpc(n: &str) -> i32 {
	parse_note(n).unwrap().tpc
}

#[test]
fn scale_degrees_by_letter_step_accidentals_do_not_change_the_number() {
	let c = make_key(0, "major").unwrap();
	assert_eq!(scale_degree(&c, tpc("E")), ScaleDegree { deg: 3, acc: 0 });
	assert_eq!(scale_degree(&c, tpc("Eb")), ScaleDegree { deg: 3, acc: -1 });
	assert_eq!(scale_degree(&c, tpc("F#")), ScaleDegree { deg: 4, acc: 1 });
	assert_eq!(scale_degree(&c, tpc("Bb")), ScaleDegree { deg: 7, acc: -1 });
	let a = make_key(9, "minor").unwrap();
	assert_eq!(scale_degree(&a, tpc("C")), ScaleDegree { deg: 3, acc: -1 }); // against the major grid, like the degree labels
	assert_eq!(scale_degree(&a, tpc("G#")), ScaleDegree { deg: 7, acc: 0 }); // the major grid's seventh
	assert_eq!(scale_degree(&a, tpc("G")), ScaleDegree { deg: 7, acc: -1 }); // the subtonic
}

#[test]
fn functions_1_3_6_tonic_2_4_subdominant_5_7_dominant_a_lowered_seventh_is_subdominant() {
	assert_eq!(functions(0, "major"), "T S T S D T D");
	assert_eq!(functions(9, "minor"), "T S T S D T S"); // natural minor: the subtonic G is subdominant
	assert_eq!(functions(9, "harmonic"), "T S T S D T D"); // G♯ leads: dominant
	assert_eq!(functions(9, "melodic"), "T S T S D T D");
	assert_eq!(functions(7, "mixolydian"), "T S T S D T S"); // ♭7
	assert_eq!(functions(2, "dorian"), "T S T S D T S");
	assert_eq!(functions(4, "phrygian"), "T S T S D T S"); // ♭2 is still subdominant (Neapolitan side)
	assert_eq!(functions(5, "lydian"), "T S T S D T D"); // ♯4 stays with 4
	assert_eq!(functions(0, "majpent"), "T S T D T"); // 1 2 3 5 6
	assert_eq!(functions(9, "minpent"), "T T S D S"); // 1 ♭3 4 5 ♭7
	// Barry Harris major 6th diminished: 1 2 3 4 5 ♭6 6 7 (both sixths tonic)
	assert_eq!(functions(0, "bh6dim"), "T S T S D T T D");
	// dominant bebop: ♭7 subdominant, ♮7 dominant
	assert_eq!(functions(7, "bebopdom"), "T S T S D T S D");
}

#[test]
fn the_degree_function_alone_and_notes_outside_the_scale_have_none() {
	assert_eq!(function_of_degree(7, -1), S);
	assert_eq!(function_of_degree(7, 0), D);
	assert_eq!(function_of_degree(7, 1), D);
	assert_eq!(function_of_degree(6, -1), T);
	assert_eq!(function_of_degree(2, -1), S);
	assert_eq!(function_of_degree(5, -1), D);
	let c = make_key(0, "major").unwrap();
	assert_eq!(tonal_function(Some(&c), tpc("F#")), None);
	assert_eq!(tonal_function(Some(&c), tpc("Bb")), None);
	assert_eq!(tonal_function(None, 0), None);
}

fn roles(held: &str, ask: &str) -> BTreeMap<String, Option<ChordRole>> {
	let h = analyze(&notes(held).unwrap(), None).unwrap();
	notes(ask).unwrap().iter().map(|n| (tpc_name(n.tpc), chord_role(&h, pc_of(n.tpc)))).collect()
}

fn want(pairs: &[(&str, Option<ChordRole>)]) -> BTreeMap<String, Option<ChordRole>> {
	pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
}

use ChordRole::{Extension, Fifth, Root, Seventh, Third};

#[test]
fn chord_roles_triads_and_sevenths() {
	assert_eq!(roles("C4 E4 G4", "C E G F#"), want(&[("C", Some(Root)), ("E", Some(Third)), ("G", Some(Fifth)), ("F♯", None)]));
	assert_eq!(roles("G3 B3 D4 F4", "G B D F"), want(&[("G", Some(Root)), ("B", Some(Third)), ("D", Some(Fifth)), ("F", Some(Seventh))]));
	assert_eq!(roles("B3 D4 F4 A4", "B D F A"), want(&[("B", Some(Root)), ("D", Some(Third)), ("F", Some(Fifth)), ("A", Some(Seventh))]));
	assert_eq!(roles("B3 D4 F4 Ab4", "Ab"), want(&[("A♭", Some(Seventh))])); // diminished seventh
	assert_eq!(roles("C4 E4 G#4", "G#"), want(&[("G♯", Some(Fifth))])); // augmented fifth
	// inversions keep the roles
	assert_eq!(roles("E3 G3 C4", "C E G"), want(&[("C", Some(Root)), ("E", Some(Third)), ("G", Some(Fifth))]));
	// the enharmonic pitch class counts too (D# key over an Eb chord tone)
	assert_eq!(roles("C4 Eb4 G4", "D#"), want(&[("D♯", Some(Third))]));
}

#[test]
fn chord_roles_sus_added_sixth_and_extensions() {
	assert_eq!(roles("C4 F4 G4", "F"), want(&[("F", Some(Third))])); // sus4: the 4 stands in for the third
	assert_eq!(roles("C4 D4 G4", "D"), want(&[("D", Some(Third))]));
	assert_eq!(roles("C4 E4 G4 A4", "A"), want(&[("A", Some(Extension))])); // C6
	assert_eq!(roles("C4 E4 G4 Bb4 D5", "D"), want(&[("D", Some(Extension))])); // C9
	assert_eq!(roles("C4 E4 G4 Bb4 F#5", "F#"), want(&[("F♯", Some(Extension))])); // 7♯11
	assert_eq!(roles("C4 E4 Gb4 Bb4", "Gb"), want(&[("G♭", Some(Fifth))])); // 7♭5
	assert_eq!(roles("C4 E4 G4 Bb4 Db5", "Db"), want(&[("D♭", Some(Extension))])); // 7♭9
}

#[test]
fn chord_roles_not_a_chord_no_roles() {
	let one = analyze(&notes("C4").unwrap(), None).unwrap();
	assert_eq!(chord_role(&one, 0), None);
	let two = analyze(&notes("C4 G4").unwrap(), None).unwrap();
	assert_eq!(chord_role(&two, 0), None);
}
