use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::f64::consts::FRAC_1_SQRT_2;

use crate::bit_writer::BitWriter;
use crate::encoder::{EncodeError, StreamEncoder, check_write_chunk};
use crate::mp3_filterbank::{AnalysisFilterbank, FilterbankTables};
use crate::mp3_huffman::{GranuleCode, HuffmanCoder};
use crate::mp3_mdct::{MdctTables, mdct_granule};
use crate::mp3_quantize::{FRAME_GRANULES, QuantizerTables, RateControl};
use crate::mp3_tables::{
    BITRATE, BITRATE_INDEX_320, FRAME_SAMPLES, GRANULE_LINES, RATE_PARAMETERS, SUBBAND_SAMPLES,
    SUBBANDS,
};

const HEADER_BYTES: usize = 4;
const SIDE_INFO_BYTES: usize = 32;
const MP3_FRAME_SYNCWORD: u32 = 0xfff;
const XING_INFO_REV0_CBR: u32 = 0x01;
// Analysis + synthesis filterbanks (481) + MDCT overlap (576).
const CODEC_DELAY: u64 = 481 + 576;
// Decoder synthesis delay (528 + 1) added to LAME start_pad and subtracted from end_pad.
const GAPLESS_DELAY: u64 = 529;
const FIRST_GAIN: i64 = 180;
// (1152 / 8) * bitrate = bytes per frame * sample_rate.
const FRAME_SLOTS: u64 = 144 * BITRATE;
const _: () = assert!(
    FRAME_SAMPLES == 8 * 144,
    "FRAME_SLOTS follows FRAME_SAMPLES"
);

// Reflected CRC-16/IBM (0xA001, init 0) for LAME MusicCRC and Info tag CRC.
const CRC16_IBM: [u16; 256] = crc16_ibm_table();

#[expect(
    clippy::indexing_slicing,
    reason = "const table construction: `byte` runs over the table's own 0..256"
)]
const fn crc16_ibm_table() -> [u16; 256] {
    let mut table = [0_u16; 256];
    let mut byte = 0_usize;
    while byte < 256 {
        let mut crc = byte;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xa001
            } else {
                crc >> 1
            };
            bit += 1;
        }
        let bytes = crc.to_le_bytes();
        table[byte] = u16::from_le_bytes([bytes[0], bytes[1]]);
        byte += 1;
    }
    table
}

fn crc16_ibm(bytes: &[u8], initial: u16) -> u16 {
    bytes.iter().fold(initial, |crc, &byte| {
        let index = usize::from((crc ^ u16::from(byte)) & 0xff);
        (crc >> 8) ^ CRC16_IBM.get(index).copied().unwrap_or(0)
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChannelMode {
    LeftRight,
    MidSide,
}

// Upper bound: Info frame + audio frames + 1 spare.
pub(crate) fn max_stream_bytes(frames: u64, sample_rate: u32) -> u64 {
    let rate = u64::from(sample_rate.max(1));
    let frame_samples = u64::try_from(FRAME_SAMPLES).unwrap_or(1);
    let audio = frames
        .saturating_add(CODEC_DELAY)
        .div_ceil(frame_samples)
        .max(2)
        .saturating_add(1);
    (FRAME_SLOTS / rate).saturating_add(audio.saturating_mul(FRAME_SLOTS) / rate)
}

// Exact frame size including fractional padding byte at 44.1 kHz.
fn frame_bytes(sample_rate: u64, index: u64) -> usize {
    let bytes = ((index + 1) * FRAME_SLOTS) / sample_rate - (index * FRAME_SLOTS) / sample_rate;
    usize::try_from(bytes).unwrap_or(0)
}

fn is_padded(sample_rate: u64, index: u64) -> bool {
    u64::try_from(frame_bytes(sample_rate, index)).unwrap_or(0) > FRAME_SLOTS / sample_rate
}

// MPEG-1 Layer III, no CRC, 320 kbit/s, joint stereo (MS toggled per frame).
fn write_header(writer: &mut BitWriter, rate_index: u32, padded: bool, mode: ChannelMode) {
    writer.put(MP3_FRAME_SYNCWORD, 12);
    writer.put(1, 1); // MPEG-1
    writer.put(0b01, 2); // Layer III
    writer.put(1, 1); // no CRC
    writer.put(BITRATE_INDEX_320, 4);
    writer.put(rate_index, 2);
    writer.put(u32::from(padded), 1);
    writer.put(0, 1); // private
    writer.put(0b01, 2); // joint stereo
    writer.put(
        if mode == ChannelMode::MidSide {
            0b10
        } else {
            0b00
        },
        2,
    );
    writer.put(0, 1); // copyright
    writer.put(1, 1); // original
    writer.put(0b00, 2); // emphasis: none
}

// No reservoir, no scalefactors, long blocks only.
fn write_side_info(writer: &mut BitWriter, granules: &[GranuleCode; FRAME_GRANULES]) {
    writer.put(0, 9); // main_data_begin
    writer.put(0, 3); // private_bits
    writer.put(0, 8); // scfsi
    let field = |value: usize| u32::try_from(value).unwrap_or(0);
    for granule in granules {
        writer.put(u32::try_from(granule.part23_length).unwrap_or(0), 12);
        writer.put(field(granule.big_values), 9);
        writer.put(u32::try_from(granule.global_gain).unwrap_or(0), 8);
        writer.put(0, 4); // scalefac_compress
        writer.put(0, 1); // window_switching_flag
        for &table in &granule.table_select {
            writer.put(table, 5);
        }
        writer.put(field(granule.region0_count), 4);
        writer.put(field(granule.region1_count), 3);
        writer.put(0, 1); // preflag
        writer.put(0, 1); // scalefac_scale
        writer.put(granule.count1_table, 1);
    }
}

fn put_u32(writer: &mut BitWriter, value: u64) {
    let value = u32::try_from(value).unwrap_or(0);
    writer.put(value >> 16, 16);
    writer.put(value & 0xffff, 16);
}

#[derive(Debug)]
pub(crate) struct Mp3Encoder {
    sample_rate: u64,
    rate_index: u32,
    huffman: HuffmanCoder,
    quantizer: QuantizerTables,
    filterbank: FilterbankTables,
    mdct: MdctTables,
    left_right: RateControl,
    mid_side: RateControl,
    filters: [AnalysisFilterbank; 2],
    // 36 samples per subband: previous granule's 18 then current granule's 18.
    subbands: [Box<[f64]>; 2],
    pending: [Box<[f64]>; 2],
    filled: usize,
    consumed: u64,
    frames: u64,
    audio_bytes: u64,
    music_crc: u16,
    codes: Box<[GranuleCode; FRAME_GRANULES]>,
    writer: BitWriter,
    mode: ChannelMode,
    gain: i64,
    finished: bool,
}

impl Mp3Encoder {
    pub fn new(sample_rate: u32) -> Result<Self, EncodeError> {
        let rate = RATE_PARAMETERS
            .iter()
            .find(|rate| rate.sample_rate == sample_rate)
            .ok_or(EncodeError::InvalidSampleRate(sample_rate))?;
        Ok(Self {
            sample_rate: u64::from(sample_rate),
            rate_index: rate.header_index,
            huffman: HuffmanCoder::new(rate.sfb_long),
            quantizer: QuantizerTables::default(),
            filterbank: FilterbankTables::default(),
            mdct: MdctTables::default(),
            left_right: RateControl::default(),
            mid_side: RateControl::default(),
            filters: [AnalysisFilterbank::default(), AnalysisFilterbank::default()],
            subbands: core::array::from_fn(|_| {
                vec![0.0; SUBBANDS * 2 * SUBBAND_SAMPLES].into_boxed_slice()
            }),
            pending: core::array::from_fn(|_| vec![0.0; FRAME_SAMPLES].into_boxed_slice()),
            filled: 0,
            consumed: 0,
            frames: 0,
            audio_bytes: 0,
            music_crc: 0,
            codes: Box::default(),
            writer: BitWriter::with_capacity(2 * frame_bytes(u64::from(sample_rate), 0)),
            mode: ChannelMode::MidSide,
            gain: FIRST_GAIN,
            finished: false,
        })
    }

    fn encode_frame(&mut self) -> Result<(), EncodeError> {
        let bytes = frame_bytes(self.sample_rate, self.frames);
        for granule in 0..2 {
            for channel in 0..2 {
                self.transform(channel, granule, (2 * granule + channel) * GRANULE_LINES);
            }
        }
        for granule in 0..2 {
            let first = 2 * granule * GRANULE_LINES;
            let second = first + GRANULE_LINES;
            for line in 0..GRANULE_LINES {
                let left = self
                    .left_right
                    .spectra
                    .get(first + line)
                    .copied()
                    .unwrap_or(0.0);
                let right = self
                    .left_right
                    .spectra
                    .get(second + line)
                    .copied()
                    .unwrap_or(0.0);
                if let Some(slot) = self.mid_side.spectra.get_mut(first + line) {
                    *slot = (left + right) * FRAC_1_SQRT_2;
                }
                if let Some(slot) = self.mid_side.spectra.get_mut(second + line) {
                    *slot = (left - right) * FRAC_1_SQRT_2;
                }
            }
        }
        self.left_right.prepare();
        self.mid_side.prepare();

        // Try prior frame's mode first; switch only if the other mode needs fewer bits at that gain.
        let budget = i64::try_from((bytes - HEADER_BYTES - SIDE_INFO_BYTES) * 8).unwrap_or(0);
        let mut mode = self.mode;
        let (mut control, mut other) = match mode {
            ChannelMode::MidSide => (&mut self.mid_side, &mut self.left_right),
            ChannelMode::LeftRight => (&mut self.left_right, &mut self.mid_side),
        };
        let (quantizer, huffman) = (&self.quantizer, &mut self.huffman);
        let mut gain = control.common_gain(quantizer, huffman, budget, self.gain)?;
        let control_bits = control.frame_bits(quantizer, huffman, gain, budget)?;
        if control_bits > 0
            && other.frame_bits(quantizer, huffman, gain, control_bits - 1)? < control_bits
        {
            mode = if mode == ChannelMode::MidSide {
                ChannelMode::LeftRight
            } else {
                ChannelMode::MidSide
            };
            core::mem::swap(&mut control, &mut other);
            gain = control.common_gain(quantizer, huffman, budget, gain)?;
        }
        control.allocate(quantizer, huffman, budget, gain, &mut self.codes)?;
        self.mode = mode;
        self.gain = gain;

        let end = self.writer.byte_position() + bytes;
        write_header(
            &mut self.writer,
            self.rate_index,
            is_padded(self.sample_rate, self.frames),
            mode,
        );
        write_side_info(&mut self.writer, &self.codes);
        for code in self.codes.iter() {
            self.huffman.write(&mut self.writer, code);
        }
        self.writer.pad_to_byte();
        while self.writer.byte_position() < end {
            self.writer.put(0, 8);
        }
        self.frames += 1;
        self.audio_bytes += u64::try_from(bytes).unwrap_or(0);
        self.filled = 0;
        Ok(())
    }

    fn transform(&mut self, channel: usize, granule: usize, spectrum: usize) {
        let (Some(filter), Some(input), Some(subbands)) = (
            self.filters.get_mut(channel),
            self.pending.get(channel),
            self.subbands.get_mut(channel),
        ) else {
            return;
        };
        for step in 0..SUBBAND_SAMPLES {
            let start = granule * GRANULE_LINES + step * SUBBANDS;
            filter.analyze(
                &self.filterbank,
                input.get(start..).unwrap_or_default(),
                subbands,
                SUBBAND_SAMPLES + step,
                2 * SUBBAND_SAMPLES,
            );
        }
        if let Some(out) = self
            .left_right
            .spectra
            .get_mut(spectrum..spectrum + GRANULE_LINES)
        {
            mdct_granule(&self.mdct, subbands, out);
        }
        for subband in 0..SUBBANDS {
            let start = subband * 2 * SUBBAND_SAMPLES;
            subbands.copy_within(start + SUBBAND_SAMPLES..start + 2 * SUBBAND_SAMPLES, start);
        }
    }

    // Unpadded silent frame carrying Xing `Info` + `LAME3.100` gapless header and CRCs.
    fn info_frame(&self) -> Vec<u8> {
        let head_bytes = frame_bytes(self.sample_rate, 0);
        let mut writer = BitWriter::with_capacity(head_bytes);
        write_header(&mut writer, self.rate_index, false, ChannelMode::LeftRight);
        for _ in 0..SIDE_INFO_BYTES {
            writer.put(0, 8);
        }
        for byte in *b"Info" {
            writer.put(u32::from(byte), 8);
        }
        let total_bytes = u64::try_from(head_bytes).unwrap_or(0) + self.audio_bytes;
        let has_frames = self.frames <= 0xffff_ffff;
        let has_bytes = total_bytes <= 0xffff_ffff;
        writer.put(0, 16);
        writer.put(
            u32::from(has_frames) | (u32::from(has_bytes) << 1) | 4 | 8,
            16,
        );
        if has_frames {
            put_u32(&mut writer, self.frames);
        }
        if has_bytes {
            put_u32(&mut writer, total_bytes);
        }
        for index in 0..100_u32 {
            writer.put((index * 256 / 100).min(255), 8);
        }
        put_u32(&mut writer, 0);
        let lame_end = writer.byte_position() + 36;
        for byte in *b"LAME3.100" {
            writer.put(u32::from(byte), 8);
        }
        writer.put(XING_INFO_REV0_CBR, 8);
        for _ in 0..11 {
            writer.put(0, 8); // lowpass, ReplayGain, flags, bitrate
        }
        let start_delay = CODEC_DELAY - GAPLESS_DELAY;
        let end_pad = (self.frames * u64::try_from(FRAME_SAMPLES).unwrap_or(0) + GAPLESS_DELAY)
            .wrapping_sub(self.consumed + CODEC_DELAY);
        let delays = u32::try_from(((start_delay & 0xfff) << 12) | (end_pad & 0xfff)).unwrap_or(0);
        writer.put((delays >> 16) & 0xff, 8);
        writer.put((delays >> 8) & 0xff, 8);
        writer.put(delays & 0xff, 8);
        put_u32(&mut writer, 0); // misc, MP3 gain, surround/preset
        put_u32(&mut writer, if has_bytes { total_bytes } else { 0 });
        writer.put(u32::from(self.music_crc), 16);
        while writer.byte_position() < head_bytes {
            writer.put(0, 8);
        }
        let mut head = Vec::with_capacity(head_bytes);
        writer.take_into(&mut head);
        let tag_crc = crc16_ibm(head.get(..lame_end - 2).unwrap_or_default(), 0).to_be_bytes();
        if let Some(slot) = head.get_mut(lame_end - 2..lame_end) {
            slot.copy_from_slice(&tag_crc);
        }
        head
    }

    fn take_into(&mut self, out: &mut Vec<u8>) {
        let from = out.len();
        self.writer.take_into(out);
        self.music_crc = crc16_ibm(out.get(from..).unwrap_or_default(), self.music_crc);
    }
}

impl StreamEncoder for Mp3Encoder {
    fn head_len(&self) -> usize {
        frame_bytes(self.sample_rate, 0)
    }

    fn write_into(
        &mut self,
        left: &[f32],
        right: &[f32],
        out: &mut Vec<u8>,
    ) -> Result<(), EncodeError> {
        check_write_chunk(self.finished, left, right, true)?;
        let mut at = 0;
        while at < left.len() {
            let take = (FRAME_SAMPLES - self.filled).min(left.len() - at);
            for (pending, source) in self.pending.iter_mut().zip([left, right]) {
                let targets = pending.iter_mut().skip(self.filled).take(take);
                for (slot, &sample) in targets.zip(source.iter().skip(at)) {
                    *slot = f64::from(sample);
                }
            }
            self.filled += take;
            at += take;
            if self.filled == FRAME_SAMPLES {
                self.encode_frame()?;
            }
        }
        self.consumed += u64::try_from(left.len()).unwrap_or(u64::MAX);
        self.take_into(out);
        Ok(())
    }

    fn finish_into(&mut self, out: &mut Vec<u8>) -> Result<Vec<u8>, EncodeError> {
        if self.finished {
            return Err(EncodeError::AlreadyFinished);
        }
        self.finished = true;
        // Demuxers require >= 2 audio frames after Info to lock sync.
        let frame_samples = u64::try_from(FRAME_SAMPLES).unwrap_or(1);
        let needed = (self.consumed + CODEC_DELAY).div_ceil(frame_samples).max(2);
        for _ in self.frames..needed {
            for pending in &mut self.pending {
                if let Some(rest) = pending.get_mut(self.filled..) {
                    rest.fill(0.0);
                }
            }
            self.encode_frame()?;
        }
        self.take_into(out);
        Ok(self.info_frame())
    }
}
