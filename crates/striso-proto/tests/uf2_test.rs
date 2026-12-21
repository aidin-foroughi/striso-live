//! UF2 blocks as the Striso's bootloader takes them (uf2.rs): the one check for the firmware tool's
//! flash and Save to Striso's config.
use striso_proto::uf2::*;

const LO: u32 = 0x0804_0000;
const HI: u32 = 0x0810_0000;

/// A UF2 block at `addr` with `payload` (number `n` of `total`).
fn block(addr: u32, payload: &[u8], n: u32, total: u32, family: u32) -> Vec<u8> {
	let mut b = Vec::with_capacity(512);
	for w in [MAGIC0, MAGIC1, FLAG_FAMILY, addr, payload.len() as u32, n, total, family] {
		b.extend_from_slice(&w.to_le_bytes());
	}
	b.extend_from_slice(payload);
	b.resize(508, 0);
	b.extend_from_slice(&MAGIC_END.to_le_bytes());
	b
}

fn one(addr: u32, payload: &[u8]) -> Vec<u8> {
	block(addr, payload, 0, 1, FAMILY)
}

fn check(d: &[u8]) -> Result<(), Refusal> {
	check_blocks(d, LO, HI, None)
}

#[test]
fn every_block_whole_in_order_of_the_striso_family_inside_the_region() {
	let a = one(LO, b"striso_control_x");
	assert_eq!(check(&a), Ok(()));
	assert_eq!(header(&a, 0)[3], LO);
	assert_eq!(check(&one(0x0800_0000, b"x")), Err(Refusal::Outside { block: 0, addr: 0x0800_0000, lo: LO, hi: HI }));
	assert!(matches!(check(&one(HI - 128, &[b'x'; 256])), Err(Refusal::Outside { .. })), "across the region's end");
	assert!(matches!(check(&one(0xFFFF_FF00, &[b'x'; 256])), Err(Refusal::Outside { .. })), "an address that wraps");
	assert_eq!(check(&block(LO, b"x", 0, 1, 0x1234_5678)), Err(Refusal::NotStriso { block: 0 }), "another family");
	assert_eq!(check(&a[..100]), Err(Refusal::NotUf2), "a truncated file");
	assert_eq!(check(&[]), Err(Refusal::NotUf2));
	let two = [block(LO, b"x", 0, 2, FAMILY), block(LO + 256, b"y", 1, 2, FAMILY)].concat();
	assert_eq!(check(&two), Ok(()));
	assert_eq!(check(&two[..512]), Err(Refusal::OutOfOrder { block: 0, number: 0, count: 2, total: 1 }), "cut at a block's end");
	assert!(matches!(check(&[two[512..].to_vec(), two[..512].to_vec()].concat()), Err(Refusal::OutOfOrder { .. })));
	let mut end = a.clone();
	end[508] ^= 1;
	assert_eq!(check(&end), Err(Refusal::NotStriso { block: 0 }), "the end magic");
	let mut no_flag = a.clone();
	no_flag[9] &= !0x20;
	assert_eq!(check(&no_flag), Err(Refusal::NotStriso { block: 0 }), "no family flag");
	let mut not_main = a.clone();
	not_main[8] |= 1;
	assert_eq!(check(&not_main), Err(Refusal::NotMainFlash { block: 0 }));
	let mut long = a.clone();
	long[16..20].copy_from_slice(&(MAX_PAYLOAD + 1).to_le_bytes());
	assert_eq!(check(&long), Err(Refusal::NotMainFlash { block: 0 }), "a payload past the block's room");
	assert_eq!(check_blocks(&a, LO, HI, Some(256)), Err(Refusal::NotMainFlash { block: 0 }), "not the size asked");
}

#[test]
fn a_refusal_says_which_block_and_why() {
	assert_eq!(Refusal::NotUf2.text("config "), "REFUSED: not a config UF2 file (its size is not a whole number of 512-byte blocks)");
	assert_eq!(
		Refusal::Outside { block: 3, addr: 0x0800_0000, lo: LO, hi: HI }.to_string(),
		"REFUSED: block 3 writes 0x08000000, outside 0x08040000-0x08100000"
	);
	assert_eq!(
		Refusal::OutOfOrder { block: 0, number: 1, count: 1, total: 1 }.text("config "),
		"REFUSED: config block 0 is out of order (block 1 of 1, in a file of 1)"
	);
}
