use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;

use lighttracker_wav::{Xorshift32, interleave_little_endian, quantize_stereo};

use crate::bit_writer::BitWriter;
use crate::encoder::{EncodeError, StreamEncoder, check_write_chunk};
use crate::flac_subframe::{BLOCK, LPC_PRECISION, SubframeAnalyzer, SubframeKind, SubframePlan};
use crate::md5::Md5;

const BITS: u32 = 16;
const FLAC_FIXED_BLOCK_SYNC: u32 = 0b1111_1111_1111_1000;
const SAMPLE_SIZE_16_BIT_CODE: u32 = 0b100;
const LAST_METADATA_STREAMINFO: u32 = 0x80;
// RFC 9639 8.2: 36-bit STREAMINFO sample count and 20-bit sample rate.
const FLAC_MAX_FRAMES: u64 = (1 << 36) - 1;
pub(crate) const FLAC_HEAD_BYTES: usize = 42;
pub(crate) const FLAC_MAX_SAMPLE_RATE: u32 = 0xf_ffff;

// RFC 9639 9.1.1 block size codes (0 = out-of-band).
const BLOCK_SIZES: [usize; 16] = [
    0, 192, 576, 1152, 2304, 4608, 0, 0, 256, 512, 1024, 2048, 4096, 8192, 16384, 32768,
];
// RFC 9639 9.1.2 sample rate codes (0 = STREAMINFO).
const SAMPLE_RATES: [u32; 12] = [
    0, 88200, 176_400, 192_000, 8000, 16000, 22050, 24000, 32000, 44100, 48000, 96000,
];

const LEFT: usize = 0;
const RIGHT: usize = 1;
const MID: usize = 2;
const SIDE: usize = 3;
// Side channel is 1 bit wider (17-bit).
const CHANNEL_BITS: [u32; 4] = [BITS, BITS, BITS, BITS + 1];

// RFC 9639 9.1.3 channel assignments: (code, first, second).
const LAYOUTS: [(u32, usize, usize); 4] = [
    (0b0001, LEFT, RIGHT),
    (0b1000, LEFT, SIDE),
    (0b1001, SIDE, RIGHT),
    (0b1010, MID, SIDE),
];

fn block_size_code(frames: usize) -> u32 {
    match BLOCK_SIZES.iter().position(|&size| size == frames) {
        Some(code) if code > 0 => u32::try_from(code).unwrap_or(0),
        _ if frames <= 256 => 0b0110,
        _ => 0b0111,
    }
}

#[derive(Debug, Clone, Copy)]
struct RateCode {
    code: u32,
    extra: u32,
    extra_bits: u32,
}

fn sample_rate_code(rate: u32) -> RateCode {
    let plain = |code| RateCode {
        code,
        extra: 0,
        extra_bits: 0,
    };
    match SAMPLE_RATES.iter().position(|&known| known == rate) {
        Some(code) if code > 0 => plain(u32::try_from(code).unwrap_or(0)),
        _ if rate <= 0xffff => RateCode {
            code: 0b1101,
            extra: rate,
            extra_bits: 16,
        },
        _ if rate.is_multiple_of(10) && rate / 10 <= 0xffff => RateCode {
            code: 0b1110,
            extra: rate / 10,
            extra_bits: 16,
        },
        _ if rate.is_multiple_of(1000) && rate / 1000 <= 0xff => RateCode {
            code: 0b1100,
            extra: rate / 1000,
            extra_bits: 8,
        },
        _ => plain(0b0000), // read it from STREAMINFO
    }
}

// RFC 9639 9.1.5 UTF-8-like frame number (up to 31 bits).
fn put_coded_number(writer: &mut BitWriter, value: u32) {
    if value < 0x80 {
        writer.put(value, 8);
        return;
    }
    let mut continuation = 1;
    while u64::from(value) >= 1 << (6 + 5 * continuation) {
        continuation += 1;
    }
    let lead = (0xff00_u32 >> (continuation + 1)) & 0xff;
    writer.put(lead | (value >> (6 * continuation)), 8);
    for byte in (0..continuation).rev() {
        writer.put(0x80 | ((value >> (6 * byte)) & 0x3f), 8);
    }
}

#[derive(Debug)]
pub(crate) struct FlacEncoder {
    sample_rate: u32,
    rate: RateCode,
    random: Xorshift32,
    left16: Box<[i16]>,
    right16: Box<[i16]>,
    channels: [Box<[i32]>; 4],
    plans: [SubframePlan; 4],
    md5: Md5,
    md5_bytes: Box<[u8]>,
    analyzer: Box<SubframeAnalyzer>,
    writer: BitWriter,
    fill: usize,
    total_frames: u64,
    frame_number: u32,
    frame_bytes: Option<(usize, usize)>,
    finished: bool,
}

impl FlacEncoder {
    pub fn with_seed(sample_rate: u32, seed: u32) -> Result<Self, EncodeError> {
        if !(1..=FLAC_MAX_SAMPLE_RATE).contains(&sample_rate) {
            return Err(EncodeError::InvalidSampleRate(sample_rate));
        }
        Ok(Self {
            sample_rate,
            rate: sample_rate_code(sample_rate),
            random: Xorshift32::new(seed).map_err(|_| EncodeError::InvalidSeed(seed))?,
            left16: vec![0; BLOCK].into_boxed_slice(),
            right16: vec![0; BLOCK].into_boxed_slice(),
            channels: core::array::from_fn(|_| vec![0; BLOCK].into_boxed_slice()),
            plans: [SubframePlan::default(); 4],
            md5: Md5::default(),
            md5_bytes: vec![0; 4 * BLOCK].into_boxed_slice(),
            analyzer: Box::default(),
            writer: BitWriter::with_capacity(4 * BLOCK),
            fill: 0,
            total_frames: 0,
            frame_number: 0,
            frame_bytes: None,
            finished: false,
        })
    }

    fn plan_bits(&self, channel: usize) -> i64 {
        self.plans.get(channel).map_or(i64::MAX, |plan| plan.bits)
    }

    fn encode_block(&mut self, length: usize) -> Result<(), EncodeError> {
        interleave_little_endian(&self.left16, &self.right16, length, &mut self.md5_bytes, 0)?;
        self.md5
            .update(self.md5_bytes.get(..4 * length).unwrap_or_default());
        let [left, right, mid, side] = &mut self.channels;
        let quantized = self.left16.iter().zip(self.right16.iter()).take(length);
        for (frame, (&l, &r)) in quantized.enumerate() {
            let (l, r) = (i32::from(l), i32::from(r));
            for (channel, value) in [
                (&mut *left, l),
                (&mut *right, r),
                (&mut *mid, (l + r) >> 1),
                (&mut *side, l - r),
            ] {
                if let Some(slot) = channel.get_mut(frame) {
                    *slot = value; // mid drops the bit that is side's lowest (RFC 9639 4.2)
                }
            }
        }
        for ((samples, plan), &bits) in self
            .channels
            .iter()
            .zip(self.plans.iter_mut())
            .zip(&CHANNEL_BITS)
        {
            self.analyzer
                .analyze(samples.get(..length).unwrap_or_default(), bits, plan);
        }
        let mut layout = LAYOUTS[0];
        for candidate in LAYOUTS {
            let size = |(_, first, second): (u32, usize, usize)| {
                self.plan_bits(first).saturating_add(self.plan_bits(second))
            };
            if size(candidate) < size(layout) {
                layout = candidate;
            }
        }

        let (code, first, second) = layout;
        let frame_start = self.writer.byte_position();
        let size_code = block_size_code(length);
        let block_minus_one = u32::try_from(length - 1).unwrap_or(0);
        self.writer.put(FLAC_FIXED_BLOCK_SYNC, 16);
        self.writer.put((size_code << 4) | self.rate.code, 8);
        self.writer
            .put((code << 4) | (SAMPLE_SIZE_16_BIT_CODE << 1), 8);
        put_coded_number(&mut self.writer, self.frame_number);
        if size_code == 0b0110 {
            self.writer.put(block_minus_one, 8);
        }
        if size_code == 0b0111 {
            self.writer.put(block_minus_one, 16);
        }
        if self.rate.extra_bits > 0 {
            self.writer.put(self.rate.extra, self.rate.extra_bits);
        }
        let crc8 = self.writer.crc8(frame_start);
        self.writer.put(u32::from(crc8), 8);
        self.write_subframe(first, length);
        self.write_subframe(second, length);
        self.writer.pad_to_byte();
        let crc16 = self.writer.crc16(frame_start);
        self.writer.put(u32::from(crc16), 16);
        let bytes = self.writer.byte_position() - frame_start;
        self.frame_bytes = Some(self.frame_bytes.map_or((bytes, bytes), |(least, most)| {
            (least.min(bytes), most.max(bytes))
        }));
        self.frame_number += 1;
        Ok(())
    }

    fn write_subframe(&mut self, channel: usize, length: usize) {
        let (Some(plan), Some(&bits), Some(samples)) = (
            self.plans.get(channel),
            CHANNEL_BITS.get(channel),
            self.channels.get(channel),
        ) else {
            return;
        };
        let samples = samples.get(..length).unwrap_or_default();
        let order = u32::try_from(plan.order).unwrap_or(0);
        let writer = &mut self.writer;
        match plan.kind {
            SubframeKind::Constant => {
                writer.put(0, 8);
                writer.put_signed(samples.first().copied().unwrap_or(0), bits);
            }
            SubframeKind::Verbatim => {
                writer.put(0b00_0001 << 1, 8);
                samples
                    .iter()
                    .for_each(|&sample| writer.put_signed(sample, bits));
            }
            SubframeKind::Fixed | SubframeKind::Lpc => {
                if plan.kind == SubframeKind::Fixed {
                    writer.put((0b00_1000 | order) << 1, 8);
                } else {
                    writer.put((0b10_0000 | (order - 1)) << 1, 8);
                }
                samples
                    .iter()
                    .take(plan.order)
                    .for_each(|&sample| writer.put_signed(sample, bits));
                if plan.kind == SubframeKind::Lpc {
                    writer.put(LPC_PRECISION - 1, 4);
                    writer.put_signed(plan.shift, 5);
                    plan.coefficients
                        .iter()
                        .take(plan.order)
                        .for_each(|&c| writer.put_signed(c, LPC_PRECISION));
                }
                let folded = self.analyzer.residual(samples, plan);
                write_residual(writer, folded, plan, length);
            }
        }
    }

    fn stream_info(&self) -> Vec<u8> {
        let mut head = BitWriter::with_capacity(FLAC_HEAD_BYTES);
        for byte in *b"fLaC" {
            head.put(u32::from(byte), 8);
        }
        head.put(LAST_METADATA_STREAMINFO, 8);
        head.put(34, 24);
        let block = u32::try_from(BLOCK).unwrap_or(0);
        head.put(block, 16);
        head.put(block, 16);
        let (least, most) = self.frame_bytes.unwrap_or((0, 0)); // 0 = unknown (empty stream)
        head.put(u32::try_from(least).unwrap_or(0), 24);
        head.put(u32::try_from(most).unwrap_or(0), 24);
        head.put(self.sample_rate >> 4, 16);
        head.put(
            ((self.sample_rate & 0xf) << 4) | (1 << 1) | ((BITS - 1) >> 4),
            8,
        );
        let total = self.total_frames;
        let high = u32::try_from(total >> 32).unwrap_or(0);
        head.put((((BITS - 1) & 0xf) << 4) | high, 8);
        head.put(u32::try_from((total >> 16) & 0xffff).unwrap_or(0), 16);
        head.put(u32::try_from(total & 0xffff).unwrap_or(0), 16);
        for byte in self.md5.clone().digest() {
            head.put(u32::from(byte), 8);
        }
        let mut out = Vec::with_capacity(FLAC_HEAD_BYTES);
        head.take_into(&mut out);
        out
    }
}

fn write_residual(writer: &mut BitWriter, folded: &[u32], plan: &SubframePlan, length: usize) {
    let rice = &plan.rice;
    writer.put(if rice.parameter_bits == 4 { 0b00 } else { 0b01 }, 2);
    writer.put(rice.partition_order, 4);
    let size = length >> rice.partition_order;
    for (p, &k) in rice
        .parameters
        .iter()
        .take(1 << rice.partition_order)
        .enumerate()
    {
        writer.put(k, rice.parameter_bits);
        let start = if p == 0 { plan.order } else { p * size };
        for &residual in folded.get(start..(p + 1) * size).unwrap_or_default() {
            writer.put_rice(residual, k);
        }
    }
}

impl StreamEncoder for FlacEncoder {
    fn head_len(&self) -> usize {
        FLAC_HEAD_BYTES
    }

    fn write_into(
        &mut self,
        left: &[f32],
        right: &[f32],
        out: &mut Vec<u8>,
    ) -> Result<(), EncodeError> {
        check_write_chunk(self.finished, left, right, false)?;
        let frames = u64::try_from(left.len()).unwrap_or(u64::MAX);
        if self.total_frames.saturating_add(frames) > FLAC_MAX_FRAMES {
            return Err(EncodeError::FrameLimitExceeded {
                frames: self.total_frames.saturating_add(frames),
                max_frames: FLAC_MAX_FRAMES,
            });
        }
        let mut from = 0;
        while from < left.len() {
            let count = (BLOCK - self.fill).min(left.len() - from);
            quantize_stereo(
                left,
                right,
                from,
                count,
                &mut self.random,
                &mut self.left16,
                &mut self.right16,
                self.fill,
            )?;
            self.fill += count;
            from += count;
            if self.fill == BLOCK {
                self.encode_block(BLOCK)?;
                self.fill = 0;
            }
        }
        self.total_frames += frames;
        self.writer.take_into(out);
        Ok(())
    }

    fn finish_into(&mut self, out: &mut Vec<u8>) -> Result<Vec<u8>, EncodeError> {
        if self.finished {
            return Err(EncodeError::AlreadyFinished);
        }
        self.finished = true;
        if self.fill > 0 {
            self.encode_block(self.fill)?;
            self.fill = 0;
        }
        self.writer.take_into(out);
        Ok(self.stream_info())
    }
}
