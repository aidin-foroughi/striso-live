// GENERATED from design/tokens.json by crates/live-gen: do not edit.
use crate::theme::TypeToken;

// colours, 0xAARRGGBB
pub const BG0: u32 = 0xFF0E0E11;
pub const BG1: u32 = 0xFF151518;
pub const BG2: u32 = 0xFF1D1D22;
pub const BG3: u32 = 0xFF26262C;
pub const HAIRLINE: u32 = 0xFF2B2B33;
pub const TEXT1: u32 = 0xFFF2EEE6;
pub const TEXT2: u32 = 0xFFA5A19A;
pub const TEXT3: u32 = 0xFF66635E;
pub const ACCENT: u32 = 0xFFF0C75E;
pub const ACCENT_INK: u32 = 0xFF1A1507;
pub const OK: u32 = 0xFF6FD98A;
pub const WARN: u32 = 0xFFF0C75E;
pub const ERROR: u32 = 0xFFFF6B6B;
pub const DEMO: u32 = 0xFF7FB2FF;
pub const SHADOW: u32 = 0x8C000000;
pub const SCRIM: u32 = 0xB30E0E11;
pub const WHITE: u32 = 0xFFFFFFFF;

/// the engines' colours (near-equal lightness), by engine
pub const ENGINES: &[(&str, u32)] = &[
    ("strisy", 0xFFB9B9C2),
    ("va", 0xFFFF8A3D),
    ("modal", 0xFF5CA8FF),
    ("bowed", 0xFFFF5A5A),
    ("wind", 0xFF5FD37A),
    ("reed", 0xFF5FD37A),
    ("ep", 0xFFB48CFF),
    ("epiano", 0xFFB48CFF),
    ("brass", 0xFFE9A23B),
];

// the board: plate, keys, rings
pub const BOARD_PLATE: u32 = 0xFF151518;
pub const BOARD_NATURAL: u32 = 0xFF222227;
pub const BOARD_ACCIDENTAL: u32 = 0xFF19191D;
pub const BOARD_STRIKE: u32 = 0xFFFFF1E6;
pub const BOARD_TILT_DOT: u32 = 0xFFFFFAF0;
pub const BOARD_LED_OFF: u32 = 0xFF66635E;
pub const BOARD_HEAT_MID: u32 = 0xFFFF8A4C;
/// the pressure heat, p = 0..1 (sRGB interpolation)
pub const HEAT: &[(f32, u32)] = &[(0.0, 0xFFF0C75E), (0.5, 0xFFFF8A4C), (0.85, 0xFFFF5C6C), (1.0, 0xFFFFF1F3)];

// tonal colouring (rims only): the functions, the degrees 1..7, the chord tones
pub const FUNCTION_TONIC: u32 = 0xFFF0C75E;
pub const FUNCTION_SUBDOMINANT: u32 = 0xFF6FA0E6;
pub const FUNCTION_DOMINANT: u32 = 0xFFE0708C;
pub const DEGREES: [u32; 7] = [0xFFF0C75E, 0xFF6FA0E6, 0xFFE8D9B4, 0xFF8ED6E3, 0xFFE0708C, 0xFFA3955A, 0xFFC58AC9];
pub const CHORD_ROOT: u32 = 0xFFF0C75E;
pub const CHORD_THIRD: u32 = 0xFFE0708C;
pub const CHORD_FIFTH: u32 = 0xFF6FA0E6;
pub const CHORD_SEVENTH: u32 = 0xFF8ED6E3;
pub const CHORD_EXTENSION: u32 = 0xFFA3955A;

// type
pub const FAMILY: &str = "Inter";
pub const SERIF: &str = "Georgia";
pub const MONO: &str = "Cascadia Mono";
pub const MONO_MAC: &str = "Menlo";
pub const MICRO: TypeToken = TypeToken { size: 11.0, line: 14.0, weight: 500, spacing: 0.88 };
pub const SMALL: TypeToken = TypeToken { size: 12.0, line: 16.0, weight: 400, spacing: 0.0 };
pub const BODY: TypeToken = TypeToken { size: 13.0, line: 18.0, weight: 400, spacing: 0.0 };
pub const TITLE: TypeToken = TypeToken { size: 15.0, line: 20.0, weight: 600, spacing: 0.0 };
pub const SOUND: TypeToken = TypeToken { size: 20.0, line: 24.0, weight: 500, spacing: 0.0 };
pub const CHORD: TypeToken = TypeToken { size: 36.0, line: 40.0, weight: 500, spacing: 0.0 };
pub const ROMAN: TypeToken = TypeToken { size: 32.0, line: 35.2, weight: 400, spacing: 0.0 };
pub const STAGE: TypeToken = TypeToken { size: 48.0, line: 52.0, weight: 500, spacing: 0.0 };

// sizes and spacing (px)
pub const XXS: f32 = 2.0;
pub const XS: f32 = 4.0;
pub const S: f32 = 8.0;
pub const M: f32 = 12.0;
pub const L: f32 = 16.0;
pub const XL: f32 = 24.0;
pub const XXL: f32 = 32.0;
pub const XXXL: f32 = 48.0;
pub const GUTTER: f32 = 16.0;
pub const COLUMN: f32 = 24.0;
pub const CONTROL_GAP: f32 = 8.0;
pub const RADIUS_SMALL: f32 = 4.0;
pub const RADIUS_POPOVER: f32 = 8.0;
pub const RADIUS_DIALOG: f32 = 12.0;
pub const HEADER: f32 = 48.0;
pub const TOOLBAR: f32 = 36.0;
pub const ROW: f32 = 28.0;
pub const CONTROL: f32 = 28.0;
pub const STAGE_STRIP: f32 = 24.0;
pub const LEFT: f32 = 220.0;
pub const LEFT_NARROW: f32 = 180.0;
pub const RIGHT: f32 = 260.0;
pub const RIGHT_NARROW: f32 = 220.0;
pub const FX_COLUMN: f32 = 300.0;
pub const SETUP_RIGHT: f32 = 360.0;
pub const KNOB_HERO: f32 = 56.0;
pub const KNOB: f32 = 44.0;
pub const KNOB_STRIP: f32 = 44.0;
pub const KNOB_INLINE: f32 = 36.0;
pub const HARMONY: f32 = 96.0;
pub const CONSOLE: f32 = 240.0;
pub const MORPH: f32 = 260.0;
pub const MORPH_PAD: f32 = 220.0;
pub const MOTION: f32 = 120.0;
pub const MIN_WIDTH: f32 = 1000.0;
pub const MIN_HEIGHT: f32 = 700.0;

// motion (ms)
pub const QUICK_MS: u64 = 120;
pub const TAB_MS: u64 = 180;
pub const OPEN_MS: u64 = 240;
pub const STAGE_MS: u64 = 320;
pub const STRIKE_MS: u64 = 450;
pub const TOAST_IN_MS: u64 = 180;
pub const TOAST_MS: u64 = 2600;
pub const PULSE_MS: u64 = 1000;
pub const SWEEP_MS: u64 = 600;
pub const REDUCED_MS: u64 = 80;
pub const TOOLTIP_WAIT_MS: u64 = 500;
