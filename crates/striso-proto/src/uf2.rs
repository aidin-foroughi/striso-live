//! UF2 files as the Striso's bootloader (uf2-ChibiOS) takes them: 512-byte blocks, each with its
//! header (magics, flags, address, payload size, its number, the file's count, the family), up to
//! 476 bytes of payload and the end magic. One check of a file's blocks for every writer: the
//! firmware tool's flash (the app region) and Save to Striso's config (save_touch: the config
//! sector).
use std::fmt;

pub const MAGIC0: u32 = 0x0A32_4655;
pub const MAGIC1: u32 = 0x9E5D_5157;
pub const MAGIC_END: u32 = 0x0AB1_6F30;
/// The Striso's family id (the board's bootloader takes no other).
pub const FAMILY: u32 = 0xA21E_1295;
/// The flags' "family id present" bit.
pub const FLAG_FAMILY: u32 = 0x2000;
/// The flags' "not main flash" bit (a block the bootloader skips).
pub const FLAG_NOT_MAIN_FLASH: u32 = 0x0001;
/// A block's payload room.
pub const MAX_PAYLOAD: u32 = 476;
pub const BLOCK: usize = 512;

fn u32_at(d: &[u8], o: usize) -> u32 {
	u32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]])
}

/// Block `i`'s header: magic0, magic1, flags, address, payload size, number, count, family.
pub fn header(data: &[u8], i: usize) -> [u32; 8] {
	let o = i * BLOCK;
	std::array::from_fn(|k| u32_at(data, o + 4 * k))
}

/// Why a file is refused: the first block that is not as the bootloader takes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
	/// Empty, or not a whole number of blocks.
	NotUf2,
	/// A magic, the family or its flag is not the Striso's.
	NotStriso { block: u32 },
	/// Not main flash, or a payload of another size than the file's (or past the block's room).
	NotMainFlash { block: u32 },
	/// Its number is not its place, or its count not the file's: a file cut short or put together.
	OutOfOrder { block: u32, number: u32, count: u32, total: u32 },
	/// It writes outside `lo..hi`.
	Outside { block: u32, addr: u32, lo: u32, hi: u32 },
}

impl Refusal {
	/// The refusal for a file `what` names ("" or "config "): "REFUSED: ...".
	pub fn text(&self, what: &str) -> String {
		match *self {
			Self::NotUf2 => format!("REFUSED: not a {what}UF2 file (its size is not a whole number of 512-byte blocks)"),
			Self::NotStriso { block } => format!("REFUSED: {what}block {block} is not a Striso UF2 block"),
			Self::NotMainFlash { block } => format!("REFUSED: {what}block {block} is not a main-flash block of the size it should be"),
			Self::OutOfOrder { block, number, count, total } => {
				format!("REFUSED: {what}block {block} is out of order (block {number} of {count}, in a file of {total})")
			}
			Self::Outside { block, addr, lo, hi } => {
				format!("REFUSED: {what}block {block} writes 0x{addr:08X}, outside 0x{lo:08X}-0x{hi:08X}")
			}
		}
	}
}

impl fmt::Display for Refusal {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(&self.text(""))
	}
}

impl std::error::Error for Refusal {}

/// Every block of `data` whole, as the bootloader takes them: the magics at both ends, the Striso
/// family with its flag, main flash, its number and the file's count, a payload that fits (of
/// `payload` bytes when given), inside `lo..hi`.
pub fn check_blocks(data: &[u8], lo: u32, hi: u32, payload: Option<u32>) -> Result<(), Refusal> {
	if data.is_empty() || !data.len().is_multiple_of(BLOCK) {
		return Err(Refusal::NotUf2);
	}
	let total = (data.len() / BLOCK) as u32;
	for block in 0..total {
		let [m0, m1, flags, addr, len, number, count, family] = header(data, block as usize);
		let end = u32_at(data, block as usize * BLOCK + 508);
		if (m0, m1, end) != (MAGIC0, MAGIC1, MAGIC_END) || flags & FLAG_FAMILY == 0 || family != FAMILY {
			return Err(Refusal::NotStriso { block });
		}
		if flags & FLAG_NOT_MAIN_FLASH != 0 || len > MAX_PAYLOAD || payload.is_some_and(|p| len != p) {
			return Err(Refusal::NotMainFlash { block });
		}
		if number != block || count != total {
			return Err(Refusal::OutOfOrder { block, number, count, total });
		}
		if !(lo <= addr && u64::from(addr) + u64::from(len) <= u64::from(hi)) {
			return Err(Refusal::Outside { block, addr, lo, hi });
		}
	}
	Ok(())
}
