use alloc::vec::Vec;

// x^8 + x^2 + x + 1
const CRC8_POLY: usize = 0x07;
// x^16 + x^15 + x^2 + 1
const CRC16_POLY: usize = 0x8005;

#[expect(
    clippy::indexing_slicing,
    reason = "const table construction: `byte` runs over the table's own 0..256"
)]
const fn crc8_table() -> [u8; 256] {
    let mut table = [0_u8; 256];
    let mut byte = 0_usize;
    while byte < 256 {
        let mut crc = byte;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 0x80 != 0 {
                ((crc << 1) ^ CRC8_POLY) & 0xff
            } else {
                (crc << 1) & 0xff
            };
            bit += 1;
        }
        table[byte] = crc.to_le_bytes()[0];
        byte += 1;
    }
    table
}

#[expect(
    clippy::indexing_slicing,
    reason = "const table construction: `byte` runs over the table's own 0..256"
)]
const fn crc16_table() -> [u16; 256] {
    let mut table = [0_u16; 256];
    let mut byte = 0_usize;
    while byte < 256 {
        let mut crc = byte << 8;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 0x8000 != 0 {
                ((crc << 1) ^ CRC16_POLY) & 0xffff
            } else {
                (crc << 1) & 0xffff
            };
            bit += 1;
        }
        let bytes = crc.to_le_bytes();
        table[byte] = u16::from_le_bytes([bytes[0], bytes[1]]);
        byte += 1;
    }
    table
}

const CRC8: [u8; 256] = crc8_table();
const CRC16: [u16; 256] = crc16_table();

const fn low_byte(value: u32) -> u8 {
    value.to_le_bytes()[0]
}

#[derive(Debug, Default)]
pub(crate) struct BitWriter {
    bytes: Vec<u8>,
    pending: u32,
    pending_bits: u32,
}

impl BitWriter {
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(capacity),
            pending: 0,
            pending_bits: 0,
        }
    }

    // Whole bytes only; callers must be on a byte boundary.
    #[must_use]
    pub fn byte_position(&self) -> usize {
        self.bytes.len()
    }

    #[cfg(test)]
    #[must_use]
    pub fn bit_position(&self) -> usize {
        self.bytes.len() * 8 + usize::try_from(self.pending_bits).unwrap_or(0)
    }

    // Low `bits` of `value`; `bits` in 0..=24.
    pub fn put(&mut self, value: u32, bits: u32) {
        self.pending = (self.pending << bits) | value;
        self.pending_bits += bits;
        while self.pending_bits >= 8 {
            self.pending_bits -= 8;
            self.bytes.push(low_byte(self.pending >> self.pending_bits));
        }
        self.pending &= (1 << self.pending_bits) - 1;
    }

    // `bits` in 1..=24.
    pub fn put_signed(&mut self, value: i32, bits: u32) {
        self.put(value.cast_unsigned() & ((1 << bits) - 1), bits);
    }

    pub fn put_rice(&mut self, folded: u32, k: u32) {
        let mut quotient = folded >> k;
        let low = folded & ((1 << k) - 1); // k <= 30
        if quotient + 1 + k <= 24 {
            self.put((1 << k) | low, quotient + 1 + k);
            return;
        }
        while quotient >= 24 {
            self.put(0, 24);
            quotient -= 24;
        }
        self.put(1, quotient + 1);
        if k > 16 {
            self.put(low >> 16, k - 16);
            self.put(low & 0xffff, 16);
        } else {
            self.put(low, k);
        }
    }

    pub fn pad_to_byte(&mut self) {
        if self.pending_bits > 0 {
            self.put(0, 8 - self.pending_bits);
        }
    }

    #[must_use]
    pub fn crc8(&self, from: usize) -> u8 {
        self.bytes
            .get(from..)
            .unwrap_or_default()
            .iter()
            .fold(0_u8, |crc, &byte| {
                CRC8.get(usize::from(crc ^ byte)).copied().unwrap_or(0)
            })
    }

    #[must_use]
    pub fn crc16(&self, from: usize) -> u16 {
        self.bytes
            .get(from..)
            .unwrap_or_default()
            .iter()
            .fold(0_u16, |crc, &byte| {
                let index = usize::from(crc >> 8) ^ usize::from(byte);
                (crc << 8) ^ CRC16.get(index).copied().unwrap_or(0)
            })
    }

    // Callers must be on a byte boundary.
    pub fn take_into(&mut self, out: &mut Vec<u8>) {
        out.append(&mut self.bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_pack_most_significant_bit_first_and_rice_codes_split_long_quotients() {
        let mut writer = BitWriter::default();
        writer.put(0b101, 3);
        writer.put(0x1f_ffff, 21);
        writer.put_signed(-2, 4);
        writer.put_rice(5, 1);
        writer.put_rice(100, 0);
        writer.pad_to_byte();
        let mut out = Vec::new();
        writer.take_into(&mut out);
        assert_eq!(
            out.get(..4),
            Some(&[0b1011_1111, 0xff, 0xff, 0b1110_0011][..])
        );
        assert_eq!(out.len(), 4 + 13, "101 bits of Rice code pad to 13 bytes");
        assert_eq!(out.get(16), Some(&0b0000_1000));
    }

    #[test]
    fn the_crcs_match_their_polynomials_and_rfc_9639s_example_frame() {
        // RFC 9639 Appendix D.1: a one-sample 16-bit stereo frame at 44.1 kHz, its header ending in CRC-8 0xbf.
        let mut writer = BitWriter::default();
        for byte in [0xff, 0xf8, 0x69, 0x18, 0x00, 0x00] {
            writer.put(byte, 8);
        }
        assert_eq!(writer.crc8(0), 0xbf);
        let mut state = 0x1234_5678_u32;
        let bytes: Vec<u8> = (0..1000)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                low_byte(state)
            })
            .collect();
        let mut writer = BitWriter::default();
        for &byte in &bytes {
            writer.put(u32::from(byte), 8);
        }
        assert_eq!(
            u32::from(writer.crc8(3)),
            crc_reference(bytes.get(3..).unwrap_or_default(), 8, 0x07)
        );
        assert_eq!(
            u32::from(writer.crc16(3)),
            crc_reference(bytes.get(3..).unwrap_or_default(), 16, 0x8005)
        );
    }

    fn crc_reference(bytes: &[u8], width: u32, poly: u32) -> u32 {
        let top = 1_u32 << (width - 1);
        let mask = (1_u32 << width) - 1;
        bytes.iter().fold(0_u32, |mut crc, &byte| {
            crc ^= u32::from(byte) << (width - 8);
            for _ in 0..8 {
                crc = if crc & top != 0 {
                    ((crc << 1) ^ poly) & mask
                } else {
                    (crc << 1) & mask
                };
            }
            crc
        })
    }
}
