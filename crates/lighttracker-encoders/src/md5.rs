// RFC 1321 3.4: `T[i] = floor(2^32 * |sin(i)|)`.
const T: [u32; 64] = [
    0xd76a_a478,
    0xe8c7_b756,
    0x2420_70db,
    0xc1bd_ceee,
    0xf57c_0faf,
    0x4787_c62a,
    0xa830_4613,
    0xfd46_9501,
    0x6980_98d8,
    0x8b44_f7af,
    0xffff_5bb1,
    0x895c_d7be,
    0x6b90_1122,
    0xfd98_7193,
    0xa679_438e,
    0x49b4_0821,
    0xf61e_2562,
    0xc040_b340,
    0x265e_5a51,
    0xe9b6_c7aa,
    0xd62f_105d,
    0x0244_1453,
    0xd8a1_e681,
    0xe7d3_fbc8,
    0x21e1_cde6,
    0xc337_07d6,
    0xf4d5_0d87,
    0x455a_14ed,
    0xa9e3_e905,
    0xfcef_a3f8,
    0x676f_02d9,
    0x8d2a_4c8a,
    0xfffa_3942,
    0x8771_f681,
    0x6d9d_6122,
    0xfde5_380c,
    0xa4be_ea44,
    0x4bde_cfa9,
    0xf6bb_4b60,
    0xbebf_bc70,
    0x289b_7ec6,
    0xeaa1_27fa,
    0xd4ef_3085,
    0x0488_1d05,
    0xd9d4_d039,
    0xe6db_99e5,
    0x1fa2_7cf8,
    0xc4ac_5665,
    0xf429_2244,
    0x432a_ff97,
    0xab94_23a7,
    0xfc93_a039,
    0x655b_59c3,
    0x8f0c_cc92,
    0xffef_f47d,
    0x8584_5dd1,
    0x6fa8_7e4f,
    0xfe2c_e6e0,
    0xa301_4314,
    0x4e08_11a1,
    0xf753_7e82,
    0xbd3a_f235,
    0x2ad7_d2bb,
    0xeb86_d391,
];

const ROTATE: [u32; 16] = [7, 12, 17, 22, 5, 9, 14, 20, 4, 11, 16, 23, 6, 10, 15, 21];

const BLOCK_BYTES: usize = 64;

#[derive(Debug, Clone)]
pub(crate) struct Md5 {
    state: [u32; 4],
    pending: [u8; BLOCK_BYTES],
    pending_bytes: usize,
    total_bytes: u64,
}

impl Default for Md5 {
    fn default() -> Self {
        Self {
            state: [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476],
            pending: [0; BLOCK_BYTES],
            pending_bytes: 0,
            total_bytes: 0,
        }
    }
}

impl Md5 {
    fn transform(&mut self, block: &[u8; BLOCK_BYTES]) {
        let mut words = [0_u32; 16];
        for (word, bytes) in words.iter_mut().zip(block.chunks_exact(4)) {
            *word = bytes
                .iter()
                .rev()
                .fold(0, |acc, &byte| (acc << 8) | u32::from(byte));
        }
        let [mut a, mut b, mut c, mut d] = self.state;
        for (step, &t) in T.iter().enumerate() {
            let round = step >> 4;
            let (mixed, word) = match round {
                0 => ((b & c) | (!b & d), step),
                1 => ((b & d) | (c & !d), (5 * step + 1) & 15),
                2 => (b ^ c ^ d, (3 * step + 5) & 15),
                _ => (c ^ (b | !d), (7 * step) & 15),
            };
            let sum = a
                .wrapping_add(mixed)
                .wrapping_add(t)
                .wrapping_add(words.get(word).copied().unwrap_or(0));
            let rotate = ROTATE.get((round << 2) | (step & 3)).copied().unwrap_or(0);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(sum.rotate_left(rotate));
        }
        for (held, value) in self.state.iter_mut().zip([a, b, c, d]) {
            *held = held.wrapping_add(value);
        }
    }

    pub fn update(&mut self, bytes: &[u8]) {
        self.total_bytes = self
            .total_bytes
            .wrapping_add(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
        let mut rest = bytes;
        if self.pending_bytes > 0 {
            let take = (BLOCK_BYTES - self.pending_bytes).min(rest.len());
            let (head, tail) = rest.split_at(take);
            if let Some(slot) = self
                .pending
                .get_mut(self.pending_bytes..self.pending_bytes + take)
            {
                slot.copy_from_slice(head);
            }
            self.pending_bytes += take;
            rest = tail;
            if self.pending_bytes < BLOCK_BYTES {
                return;
            }
            let block = self.pending;
            self.transform(&block);
            self.pending_bytes = 0;
        }
        let mut blocks = rest.chunks_exact(BLOCK_BYTES);
        for block in blocks.by_ref() {
            if let Ok(block) = <&[u8; BLOCK_BYTES]>::try_from(block) {
                self.transform(block);
            }
        }
        let remainder = blocks.remainder();
        if let Some(slot) = self.pending.get_mut(..remainder.len()) {
            slot.copy_from_slice(remainder);
        }
        self.pending_bytes = remainder.len();
    }

    #[must_use]
    pub fn digest(mut self) -> [u8; 16] {
        let bits = self.total_bytes.wrapping_mul(8);
        let pad_zeros = if self.pending_bytes < 56 {
            55 - self.pending_bytes
        } else {
            119 - self.pending_bytes
        };
        self.update(&[0x80]);
        for _ in 0..pad_zeros {
            self.update(&[0]);
        }
        self.update(&bits.to_le_bytes());
        let mut out = [0_u8; 16];
        for (bytes, word) in out.chunks_exact_mut(4).zip(self.state) {
            bytes.copy_from_slice(&word.to_le_bytes());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(digest: [u8; 16]) -> alloc::string::String {
        use core::fmt::Write;
        digest
            .iter()
            .fold(alloc::string::String::new(), |mut out, byte| {
                let _ = write!(out, "{byte:02x}");
                out
            })
    }

    #[test]
    fn rfc_1321_test_suite() {
        for (message, expected) in [
            ("", "d41d8cd98f00b204e9800998ecf8427e"),
            ("a", "0cc175b9c0f1b6a831c399e269772661"),
            ("abc", "900150983cd24fb0d6963f7d28e17f72"),
            ("message digest", "f96b697d7cb7938d525a2f31aaf161d0"),
            (
                "abcdefghijklmnopqrstuvwxyz",
                "c3fcd3d76192e4007dfb496cca67e13b",
            ),
            (
                "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
                "d174ab98d277d9f5a5611c2c9f419d9f",
            ),
            (
                "12345678901234567890123456789012345678901234567890123456789012345678901234567890",
                "57edf4a22be3c955ac49da2e2107b67a",
            ),
        ] {
            let mut whole = Md5::default();
            whole.update(message.as_bytes());
            assert_eq!(hex(whole.digest()), expected, "{message:?}");
            let mut pieces = Md5::default();
            for byte in message.as_bytes().chunks(7) {
                pieces.update(byte);
            }
            assert_eq!(hex(pieces.digest()), expected, "{message:?} in pieces");
        }
    }
}
