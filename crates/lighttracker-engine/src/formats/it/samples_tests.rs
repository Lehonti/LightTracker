use alloc::vec;
use alloc::vec::Vec;
use core::num::{NonZeroU8, NonZeroU32};

use crate::formats::charset::Charset;
use crate::formats::it::decompress::streams::{blocks, packed};
use crate::formats::it::header::ItHeader;
use crate::formats::it::samples::{read_samples, sample_at};
use crate::model::diagnostics::{
    DiagnosticsModelError, FilePart, InstrumentPart, InvalidSampleLoopLength, LoopName,
    OutOfRangeImpulseValue, OutOfRangeSampleCount, OutOfRangeSampleRate, OutOfRangeSampleVolume,
    ParseWarning, SampleIndex, SamplePart,
};
use crate::model::impulse::{
    AutoVibrato, ImpulseField, ImpulsePan, ImpulseSample, ImpulseVibratoWave,
};
use crate::model::instrument::{
    Instrument, InstrumentModelError, Sample, SampleLoop, SampleVolume, Tuning,
};

const SAMPLE_HEADER_BYTES: usize = 80;

type Case<'a> = (u8, u8, u32, &'a [u8], Vec<f32>);
const SAMPLE_SIGNATURE: &[u8; 4] = b"IMPS";
const NAME_AT: usize = 0x14;
const SIXTEEN_BIT: u8 = 0x02;
const STEREO: u8 = 0x04;
const COMPRESSED: u8 = 0x08;
const LOOP: u8 = 0x10;
const SUSTAIN_LOOP: u8 = 0x20;
const PING_PONG_LOOP: u8 = 0x40;
const PING_PONG_SUSTAIN_LOOP: u8 = 0x80;
const SIGNED: u8 = 0x01;
const BIG_ENDIAN: u8 = 0x02;
const DELTA: u8 = 0x04;
const BYTE_DELTA: u8 = 0x08;
const ADPCM: u8 = 0xff;
const OPL_PATCH: u8 = 0x40;
const EXTERNAL: u8 = 0x80;

const AT: usize = 16;

struct Spec {
    magic: &'static [u8; 4],
    flags: u8,
    convert: u8,
    volume: u8,
    global_volume: u8,
    pan: u8,
    length: u32,
    loop_bounds: (u32, u32),
    sustain_bounds: (u32, u32),
    c5_speed: u32,
    vibrato: [u8; 4],
}

const fn spec(flags: u8, convert: u8, length: u32) -> Spec {
    Spec {
        magic: SAMPLE_SIGNATURE,
        flags,
        convert,
        volume: 64,
        global_volume: 64,
        pan: 0,
        length,
        loop_bounds: (0, 0),
        sustain_bounds: (0, 0),
        c5_speed: 8_363,
        vibrato: [0; 4],
    }
}

fn file_of(spec: &Spec, data: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0_u8; AT + SAMPLE_HEADER_BYTES];
    let data_at = u32::try_from(bytes.len()).unwrap_or(0);
    let mut put = |offset: usize, value: &[u8]| {
        for (slot, &byte) in bytes.iter_mut().skip(AT + offset).zip(value) {
            *slot = byte;
        }
    };
    put(0, spec.magic);
    put(0x11, &[spec.global_volume, spec.flags, spec.volume]);
    put(NAME_AT, b"\0Bass drum");
    put(0x2e, &[spec.convert, spec.pan]);
    put(0x30, &spec.length.to_le_bytes());
    put(0x34, &spec.loop_bounds.0.to_le_bytes());
    put(0x38, &spec.loop_bounds.1.to_le_bytes());
    put(0x3c, &spec.c5_speed.to_le_bytes());
    put(0x40, &spec.sustain_bounds.0.to_le_bytes());
    put(0x44, &spec.sustain_bounds.1.to_le_bytes());
    put(0x48, &data_at.to_le_bytes());
    put(0x4c, &spec.vibrato);
    bytes.extend_from_slice(data);
    bytes
}

fn read(
    spec: &Spec,
    data: &[u8],
    created_with: u16,
) -> (Instrument, ImpulseSample, Vec<ParseWarning>) {
    let mut warnings = Vec::new();
    let mut budget = usize::MAX;
    let (instrument, impulse) = sample_at(
        &file_of(spec, data),
        AT,
        NonZeroU8::MIN,
        (created_with, Charset::Cp437),
        &mut budget,
        &mut warnings,
    );
    (instrument, impulse, warnings)
}

fn sample(instrument: &Instrument) -> Option<&Sample> {
    instrument.samples().first()
}

fn frames(instrument: &Instrument) -> Vec<f32> {
    sample(instrument)
        .map(|s| s.data().to_vec())
        .unwrap_or_default()
}

const PART: SamplePart = SamplePart {
    instrument: InstrumentPart(NonZeroU8::MIN),
    sample: SampleIndex::ONE,
};

#[test]
fn pcm_reads_as_the_conversion_flags_say() {
    let cases: [Case<'_>; 8] = [
        (
            0,
            SIGNED,
            4,
            &[0, 64, 0xc0, 127],
            vec![0.0, 0.5, -0.5, 127.0 / 128.0],
        ),
        (
            0,
            0,
            4,
            &[0x80, 0xc0, 0x40, 0xff],
            vec![0.0, 0.5, -0.5, 127.0 / 128.0],
        ),
        (
            0,
            DELTA,
            4,
            &[1, 1, 0xfe, 0],
            vec![1.0 / 128.0, 2.0 / 128.0, 0.0, 0.0],
        ),
        (
            SIXTEEN_BIT,
            SIGNED,
            2,
            &[0x00, 0x40, 0x00, 0xc0],
            vec![0.5, -0.5],
        ),
        (
            SIXTEEN_BIT,
            SIGNED | BIG_ENDIAN,
            2,
            &[0x40, 0x00, 0xc0, 0x00],
            vec![0.5, -0.5],
        ),
        (
            SIXTEEN_BIT,
            0,
            2,
            &[0x00, 0xc0, 0x00, 0x40],
            vec![0.5, -0.5],
        ),
        (
            SIXTEEN_BIT,
            SIGNED | DELTA,
            2,
            &[0x00, 0x20, 0x00, 0x20],
            vec![0.25, 0.5],
        ),
        (
            SIXTEEN_BIT,
            SIGNED | BYTE_DELTA,
            1,
            &[0x10, 0x30],
            vec![0.5 + 16.0 / 32_768.0],
        ),
    ];
    for (flags, convert, length, data, expected) in cases {
        let (instrument, _, warnings) = read(&spec(flags, convert, length), data, 0x0214);
        assert_eq!(
            frames(&instrument),
            expected,
            "flags {flags:02x}, convert {convert:02x}"
        );
        assert!(warnings.is_empty());
    }
    let mut adpcm: Vec<u8> = (0..16).collect();
    adpcm.extend_from_slice(&[0x21, 0x03]);
    let (instrument, _, _) = read(&spec(0, ADPCM, 3), &adpcm, 0x0214);
    assert_eq!(frames(&instrument), [1.0 / 128.0, 3.0 / 128.0, 6.0 / 128.0]);
}

#[test]
fn only_conversions_0x40_and_0x80_carry_no_frames_and_other_high_bits_are_ignored() {
    let (stray_bit, _, _) = read(&spec(0, SIGNED | 0x80, 2), &[64, 0xc0], 0x0214);
    assert_eq!(frames(&stray_bit), [0.5, -0.5]);
    let (byte_deltas, _, _) = read(&spec(SIXTEEN_BIT, 0xff, 2), &[0, 0x40, 0xc0, 0x20], 0x0214);
    assert_eq!(frames(&byte_deltas), [0.5, 0.25]);
    let (fm, _, warnings) = read(&spec(COMPRESSED, OPL_PATCH, 12), &[0; 12], 0x0214);
    assert!(frames(&fm).is_empty());
    assert_eq!(warnings, [ParseWarning::SamplePacked { what: PART }]);
    let (external, _, quiet) = read(&spec(COMPRESSED, EXTERNAL, 4), &[1, 2, 3, 4], 0x0214);
    assert!(frames(&external).is_empty() && quiet.is_empty());
}

#[test]
fn stereo_splits_into_two_channels_from_impulse_tracker_2_14_on() {
    let data = [64, 64, 0xc0, 0xc0];
    let (stereo, _, _) = read(&spec(STEREO, SIGNED, 2), &data, 0x0214);
    assert_eq!(frames(&stereo), [0.5, 0.5]);
    assert_eq!(
        sample(&stereo)
            .and_then(Sample::right_data)
            .map(<[f32]>::to_vec),
        Some(vec![-0.5, -0.5])
    );
    let (mono, _, _) = read(&spec(STEREO, SIGNED, 2), &data, 0x0213);
    assert_eq!(frames(&mono), [0.5, 0.5]);
    assert!(sample(&mono).and_then(Sample::right_data).is_none());
}

#[test]
fn a_stereo_sample_cut_short_reads_its_right_channel_where_the_left_one_ends() {
    let level = |values: &[i8]| {
        values
            .iter()
            .map(|&v| f32::from(v) / 128.0)
            .collect::<Vec<_>>()
    };
    let right_of = |instrument: &Instrument| {
        sample(instrument)
            .and_then(Sample::right_data)
            .map(<[f32]>::to_vec)
    };
    let (cut, _, warnings) = read(&spec(STEREO, SIGNED, 4), &[10, 20, 30, 40, 50, 60], 0x0214);
    assert_eq!(frames(&cut), level(&[10, 20, 30, 40]));
    assert_eq!(right_of(&cut), Some(level(&[50, 60, 0, 0])));
    assert_eq!(
        warnings,
        [ParseWarning::Truncated {
            what: FilePart::Sample(PART)
        }]
    );
    let (left_only, _, _) = read(&spec(STEREO, SIGNED, 4), &[10, 20], 0x0214);
    assert_eq!(frames(&left_only), level(&[10, 20]));
    assert_eq!(right_of(&left_only), Some(level(&[0, 0])));
    let (wide, _, _) = read(
        &spec(STEREO | SIXTEEN_BIT, SIGNED, 2),
        &[0, 0x40, 0, 0x20, 0, 0xc0],
        0x0214,
    );
    assert_eq!(frames(&wide), [0.5, 0.25]);
    assert_eq!(right_of(&wide), Some(vec![-0.5, 0.0]));
}

#[test]
fn loops_are_cut_to_the_sample_and_dropped_when_nothing_is_left() -> Result<(), InstrumentModelError>
{
    let data = [0_u8; 4];
    let with = |flags: u8, loop_bounds: (u32, u32), sustain_bounds: (u32, u32)| {
        read(
            &Spec {
                loop_bounds,
                sustain_bounds,
                ..spec(flags, SIGNED, 4)
            },
            &data,
            0x0214,
        )
    };
    let two = NonZeroU32::MIN.saturating_add(1);
    let three = NonZeroU32::MIN.saturating_add(2);
    let (forward, _, quiet) = with(LOOP, (1, 3), (0, 0));
    assert_eq!(
        sample(&forward).map(Sample::loop_),
        Some(SampleLoop::forward(1, two)?)
    );
    assert!(quiet.is_empty());
    let (ping_pong, _, _) = with(LOOP | PING_PONG_LOOP, (1, 3), (0, 0));
    assert_eq!(
        sample(&ping_pong).map(Sample::loop_),
        Some(SampleLoop::ping_pong(1, two)?)
    );
    let (cut, _, cut_warnings) = with(LOOP, (1, 9), (0, 0));
    assert_eq!(
        sample(&cut).map(Sample::loop_),
        Some(SampleLoop::forward(1, three)?)
    );
    let past_end = InvalidSampleLoopLength::new(8).ok();
    assert_eq!(
        cut_warnings,
        past_end
            .map(|loop_length| ParseWarning::SampleLoopOutOfRange {
                what: PART,
                loop_name: LoopName::Loop,
                loop_start: 1,
                loop_length,
            })
            .into_iter()
            .collect::<Vec<_>>()
    );
    let (_, sustain_cut, sustain_warnings) = with(SUSTAIN_LOOP, (0, 0), (1, 9));
    assert_eq!(
        sustain_cut.parts().sustain_loop,
        SampleLoop::forward(1, three)?
    );
    assert_eq!(
        sustain_warnings,
        past_end
            .map(|loop_length| ParseWarning::SampleLoopOutOfRange {
                what: PART,
                loop_name: LoopName::Sustain,
                loop_start: 1,
                loop_length,
            })
            .into_iter()
            .collect::<Vec<_>>()
    );
    let (empty, _, empty_warnings) = with(LOOP, (3, 3), (0, 0));
    assert_eq!(sample(&empty).map(Sample::loop_), Some(SampleLoop::None));
    assert_eq!(empty_warnings.len(), 1);
    let (_, sustained, _) = with(SUSTAIN_LOOP | PING_PONG_SUSTAIN_LOOP, (0, 0), (0, 2));
    assert_eq!(
        sustained.parts().sustain_loop,
        SampleLoop::ping_pong(0, two)?
    );
    Ok(())
}

#[test]
fn header_values_keep_impulse_trackers_bounds() -> Result<(), DiagnosticsModelError> {
    let data = [0_u8; 2];
    let with = |change: &dyn Fn(&mut Spec)| {
        let mut each = spec(0, SIGNED, 2);
        change(&mut each);
        read(&each, &data, 0x0214)
    };
    let (loud, louder, repaired) = with(&|s| {
        s.volume = 70;
        s.global_volume = 80;
    });
    assert_eq!(
        repaired,
        [
            ParseWarning::ImpulseValueOutOfRange {
                what: FilePart::Sample(PART),
                value: OutOfRangeImpulseValue::new(ImpulseField::SampleGlobalVolume, 80)?
            },
            ParseWarning::SampleVolumeOutOfRange {
                what: PART,
                volume: OutOfRangeSampleVolume::new(70)?
            }
        ]
    );
    assert!(sample(&loud).is_some_and(|s| {
        s.volume()
            .bit_eq(SampleVolume::new(64.0).unwrap_or_else(|_| unreachable!()))
    }));
    assert_eq!(louder.parts().global_volume, 64);
    for (c5_speed, rate, repaired) in [
        (0, 8_363.0, true),
        (100, 256.0, true),
        (256, 256.0, false),
        (44_100, 44_100.0, false),
    ] {
        let (tuned, _, warnings) = with(&|s| s.c5_speed = c5_speed);
        let Some(Tuning::MiddleC { rate: got }) = sample(&tuned).map(Sample::tuning) else {
            unreachable!("an IT sample is tuned by its C5Speed")
        };
        assert_eq!(got.to_bits(), f64::to_bits(rate), "C5Speed {c5_speed}");
        let expected = if repaired {
            vec![ParseWarning::SampleRateOutOfRange {
                what: PART,
                rate: OutOfRangeSampleRate::new(c5_speed)?,
            }]
        } else {
            Vec::new()
        };
        assert_eq!(warnings, expected, "C5Speed {c5_speed}");
    }
    for (pan, expected) in [
        (0x80 | 32, Some(32)),
        (0x80 | 100, Some(100)),
        (0x80 | 90, Some(64)),
        (32, None),
    ] {
        let (_, panned, _) = with(&|s| s.pan = pan);
        assert_eq!(
            panned.parts().pan.map(ImpulsePan::get),
            expected,
            "DfP {pan:02x}"
        );
    }
    let (_, vibrating, _) = with(&|s| s.vibrato = [64, 0x8f, 255, 3]);
    assert_eq!(
        vibrating.parts().auto_vibrato,
        AutoVibrato {
            wave: ImpulseVibratoWave::Random,
            speed: 64,
            depth: 0x0f,
            rate: 255
        }
    );
    let (_, rising, _) = with(&|s| s.vibrato = [1, 2, 3, 4]);
    assert_eq!(rising.parts().auto_vibrato.wave, ImpulseVibratoWave::RampUp);
    let (_, plain, _) = with(&|s| s.vibrato = [1, 2, 3, 5]);
    assert_eq!(plain.parts().auto_vibrato.wave, ImpulseVibratoWave::Sine);
    let (named, _, _) = with(&|_| {});
    assert_eq!(named.name(), " Bass drum");
    Ok(())
}

#[test]
fn a_missing_signature_keeps_the_name_and_short_data_cuts_the_frames() {
    let (unsigned_header, _, _) = read(
        &Spec {
            magic: b"XXXX",
            ..spec(0, SIGNED, 4)
        },
        &[1, 2, 3, 4],
        0x0214,
    );
    assert_eq!(unsigned_header.name(), " Bass drum");
    assert!(frames(&unsigned_header).is_empty());
    let (short, _, warnings) = read(&spec(0, SIGNED, 8), &[64, 64, 64], 0x0214);
    assert_eq!(frames(&short), [0.5, 0.5, 0.5]);
    assert_eq!(
        warnings,
        [ParseWarning::Truncated {
            what: FilePart::Sample(PART)
        }]
    );
    let mut none = Vec::new();
    let mut budget = usize::MAX;
    let (empty, _) = sample_at(
        &[0; 4],
        0,
        NonZeroU8::MIN,
        (0x0214, Charset::Cp437),
        &mut budget,
        &mut none,
    );
    assert!(empty.name().is_empty() && frames(&empty).is_empty() && none.is_empty());
    for (bytes, at) in [(40, 16), (4, 10)] {
        let mut cut_header = Vec::new();
        let (unheaded, _) = sample_at(
            &vec![0; bytes],
            at,
            NonZeroU8::MIN,
            (0x0214, Charset::Cp437),
            &mut budget,
            &mut cut_header,
        );
        assert!(unheaded.name().is_empty() && frames(&unheaded).is_empty());
        assert_eq!(
            cut_header,
            [ParseWarning::Truncated {
                what: FilePart::Sample(PART)
            }],
            "a header at {at} of {bytes} bytes"
        );
    }
    let mut past_the_end = file_of(&spec(0, SIGNED, 4), &[]);
    let beyond = u32::try_from(past_the_end.len() + 1).unwrap_or(0);
    if let Some(data_at) = past_the_end.get_mut(AT + 0x48..AT + 0x4c) {
        data_at.copy_from_slice(&beyond.to_le_bytes());
    }
    let mut cut = Vec::new();
    let (unread, _) = sample_at(
        &past_the_end,
        AT,
        NonZeroU8::MIN,
        (0x0214, Charset::Cp437),
        &mut budget,
        &mut cut,
    );
    assert!(frames(&unread).is_empty());
    assert_eq!(
        cut,
        [ParseWarning::Truncated {
            what: FilePart::Sample(PART)
        }]
    );
}

#[test]
fn compressed_samples_decode_and_warn_when_the_stream_ends_early() {
    let data = blocks(&[packed(&[(5, 9), (5, 9), (253, 9)])]);
    let (once, _, quiet) = read(&spec(COMPRESSED, SIGNED, 3), &data, 0x0214);
    assert_eq!(frames(&once), [5.0 / 128.0, 10.0 / 128.0, 7.0 / 128.0]);
    assert!(quiet.is_empty());
    let (twice, _, _) = read(&spec(COMPRESSED, SIGNED | DELTA, 3), &data, 0x0214);
    assert_eq!(frames(&twice), [5.0 / 128.0, 15.0 / 128.0, 22.0 / 128.0]);
    let (short, _, warnings) = read(&spec(COMPRESSED, SIGNED, 4), &data, 0x0214);
    assert_eq!(
        frames(&short),
        [5.0 / 128.0, 10.0 / 128.0, 7.0 / 128.0, 0.0]
    );
    assert_eq!(
        warnings,
        [ParseWarning::Truncated {
            what: FilePart::Sample(PART)
        }]
    );
}

#[test]
fn the_samples_read_are_the_first_255_with_empty_pointers_left_silent() {
    let file = file_of(&spec(0, SIGNED, 2), &[64, 64]);
    let at = u32::try_from(AT).unwrap_or(0);
    let header = |samples: Vec<u32>| ItHeader {
        samples,
        ..ItHeader::for_tests()
    };
    let mut warnings = Vec::new();
    let (instruments, parts) = read_samples(&file, &header(vec![0, at]), &mut warnings);
    assert_eq!(instruments.len(), 2);
    assert_eq!(parts.len(), 2);
    assert!(
        instruments
            .first()
            .is_some_and(|i| i.name().is_empty() && frames(i).is_empty())
    );
    assert!(
        instruments
            .get(1)
            .is_some_and(|i| i.name() == " Bass drum" && frames(i) == [0.5, 0.5])
    );
    assert!(warnings.is_empty());
    let (many, _) = read_samples(&file, &header(vec![at; 300]), &mut warnings);
    assert_eq!(many.len(), 255);
    assert_eq!(
        warnings,
        OutOfRangeSampleCount::new(300)
            .map(|samples| ParseWarning::SampleCountOutOfRange { samples })
            .into_iter()
            .collect::<Vec<_>>()
    );
}

#[test]
fn shared_sample_data_holds_eight_frames_per_file_byte_and_no_more() {
    let file = file_of(&spec(COMPRESSED, SIGNED, 0x1000_0000), &[0; 4_096]);
    let at = u32::try_from(AT).unwrap_or(0);
    let header = ItHeader {
        samples: vec![at; 255],
        ..ItHeader::for_tests()
    };
    let mut warnings = Vec::new();
    let (instruments, _) = read_samples(&file, &header, &mut warnings);
    let held: usize = instruments
        .iter()
        .filter_map(sample)
        .map(|s| s.data().len() + s.right_data().map_or(0, <[f32]>::len))
        .sum();
    assert_eq!(
        held,
        8 * file.len(),
        "{held} frames from {} bytes",
        file.len()
    );
    assert_eq!(warnings.len(), 255);
}
