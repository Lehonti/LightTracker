#![cfg(feature = "test-api")]

use lighttracker_engine::{
    FilePart, ItError, ItField, ItRefusal, MODULE_MAX_BYTES, ModuleFormat, OutOfRangePatternRows,
    ParseWarning, Parsed, PatternCellCount, PatternPart, cell_words, parse_it, rows_of,
};

const HEADER_BYTES: usize = 192;
const INSTRUMENT_MODE: u16 = 0x04;
const STEREO_LINEAR: u16 = 0x09;

struct SampleSpec {
    name: &'static [u8],
    frames: Vec<u8>,
}

fn it_file(
    flags: u16,
    orders: &[u8],
    instruments: &[Vec<u8>],
    samples: &[SampleSpec],
    patterns: &[(u16, Vec<u8>)],
) -> Vec<u8> {
    let mut bytes = vec![0_u8; HEADER_BYTES];
    let put = |bytes: &mut Vec<u8>, at: usize, value: &[u8]| {
        for (slot, &byte) in bytes.iter_mut().skip(at).zip(value) {
            *slot = byte;
        }
    };
    let count = |n: usize| u16::try_from(n).unwrap_or(0).to_le_bytes();
    put(&mut bytes, 0, b"IMPM");
    put(&mut bytes, 4, b"Crafted");
    put(&mut bytes, 0x20, &count(orders.len()));
    put(&mut bytes, 0x22, &count(instruments.len()));
    put(&mut bytes, 0x24, &count(samples.len()));
    put(&mut bytes, 0x26, &count(patterns.len()));
    put(&mut bytes, 0x28, &0x0214_u16.to_le_bytes());
    put(&mut bytes, 0x2a, &0x0214_u16.to_le_bytes());
    put(&mut bytes, 0x2c, &flags.to_le_bytes());
    put(&mut bytes, 0x30, &[128, 48, 6, 125, 128]);
    put(&mut bytes, 0x40, &[32; 64]);
    put(&mut bytes, 0x80, &[64; 64]);
    bytes.extend_from_slice(orders);
    let pointers = bytes.len();
    bytes.resize(
        pointers + 4 * (instruments.len() + samples.len() + patterns.len()),
        0,
    );
    let mut slot = pointers;
    let mut point = |bytes: &mut Vec<u8>| {
        let at = u32::try_from(bytes.len()).unwrap_or(0);
        put(bytes, slot, &at.to_le_bytes());
        slot += 4;
    };
    for record in instruments {
        point(&mut bytes);
        bytes.extend_from_slice(record);
    }
    for sample in samples {
        point(&mut bytes);
        let at = bytes.len();
        bytes.resize(at + 80, 0);
        put(&mut bytes, at, b"IMPS");
        put(&mut bytes, at + 0x11, &[64, 0x01, 64]);
        put(&mut bytes, at + 0x14, sample.name);
        put(&mut bytes, at + 0x2e, &[0x01]);
        put(
            &mut bytes,
            at + 0x30,
            &u32::try_from(sample.frames.len())
                .unwrap_or(0)
                .to_le_bytes(),
        );
        put(&mut bytes, at + 0x3c, &8_363_u32.to_le_bytes());
        put(
            &mut bytes,
            at + 0x48,
            &u32::try_from(at + 80).unwrap_or(0).to_le_bytes(),
        );
        bytes.extend_from_slice(&sample.frames);
    }
    for (rows, packed) in patterns {
        point(&mut bytes);
        bytes.extend_from_slice(&u16::try_from(packed.len()).unwrap_or(0).to_le_bytes());
        bytes.extend_from_slice(&rows.to_le_bytes());
        bytes.extend_from_slice(&[0; 4]);
        bytes.extend_from_slice(packed);
    }
    bytes
}

fn four_rows() -> Vec<u8> {
    vec![
        0x81, 0x0f, 60, 1, 32, 1,
        6, // channel 1: mask 0x0F, note, instrument, volume, command
        0x82, 0x01, 255, 0, // channel 2: mask 0x01, note off; end of row 0
        0x81, 0xf0, 0, // channel 1: mask 0xF0 recalls every field; end of row 1
        0x82, 0x0d, 254, 160, 20, 0x7d, 0, // channel 2: note cut, pan 32, T7D; end of row 2
        0, // row 3 empty
    ]
}

fn read(bytes: &[u8]) -> Result<Parsed, String> {
    parse_it(bytes).map_err(|err| format!("{err:?}"))
}

fn cell(parsed: &Parsed, row: usize, channel: usize) -> Option<[u8; 5]> {
    let pattern = parsed.module().patterns().first()?;
    let channels = usize::from(pattern.channels().get());
    let at = (row * channels + channel) * 5;
    <[u8; 5]>::try_from(pattern.cells().get(at..at + 5)?).ok()
}

#[test]
fn a_crafted_file_reads_whole_in_impulse_trackers_own_words() -> Result<(), String> {
    let samples = [SampleSpec {
        name: b"Kick",
        frames: vec![0, 64, 0xc0, 0],
    }];
    let parsed = read(&it_file(
        STEREO_LINEAR,
        &[0, 254, 255],
        &[],
        &samples,
        &[(4, four_rows())],
    ))?;
    let module = parsed.module();
    assert_eq!(module.format(), ModuleFormat::It);
    assert_eq!(
        (module.title(), module.tracker()),
        ("Crafted", "Impulse Tracker 2.14")
    );
    assert_eq!(module.channels().get(), 2);
    assert_eq!(module.orders(), [0]);
    assert_eq!(module.patterns().first().map(|p| p.rows().get()), Some(4));
    assert_eq!(cell(&parsed, 0, 0), Some([61, 1, 33, 1, 6]));
    assert_eq!(cell(&parsed, 0, 1), Some([0xff, 0, 0, 0, 0]));
    assert_eq!(cell(&parsed, 1, 0), Some([61, 1, 33, 1, 6]));
    assert_eq!(cell(&parsed, 2, 1), Some([0xfe, 0, 161, 20, 0x7d]));
    assert_eq!(cell(&parsed, 3, 0), Some([0; 5]));
    assert_eq!(module.instruments().len(), 1);
    assert_eq!(module.instruments().first().map(|i| i.name()), Some("Kick"));
    let impulse = module.impulse().ok_or("Impulse Tracker parts")?;
    assert!(impulse.instruments().is_none(), "sample mode");
    assert_eq!(impulse.samples().len(), 1);
    let song = impulse.song();
    assert!(song.flags.stereo && song.flags.linear_slides && !song.flags.old_effects);
    assert_eq!(
        (song.global_volume, song.mix_volume, song.separation),
        (128, 48, 128)
    );
    assert!(parsed.warnings().is_empty());

    let words = cell_words(module);
    let word = |table: &[Box<str>], at: usize| table.get(at).map(|w| String::from(w.as_ref()));
    assert_eq!(word(words.notes(), 61).as_deref(), Some("C-5"));
    assert_eq!(word(words.notes(), 120).as_deref(), Some("B-9"));
    assert_eq!(
        [0xfd, 0xfe, 0xff].map(|at| word(words.notes(), at)),
        [
            Some(String::from("~~~")),
            Some(String::from("^^^")),
            Some(String::from("==="))
        ]
    );
    assert_eq!(word(words.volumes(), 33).as_deref(), Some("v32"));
    assert_eq!(word(words.volumes(), 161).as_deref(), Some("p32"));
    assert_eq!(word(words.volumes(), 0).as_deref(), Some("..."));
    let effect = |command: u16, parameter: u16| {
        let key = (command << 8) | parameter;
        words
            .effect_keys()
            .iter()
            .position(|&k| k == key)
            .and_then(|at| words.effect_words().get(at))
            .map(|w| String::from(w.as_ref()))
    };
    assert_eq!(effect(1, 6).as_deref(), Some("A06"));
    assert_eq!(effect(20, 0x7d).as_deref(), Some("T7D"));
    Ok(())
}

#[test]
fn the_channel_table_reads_disabled_surround_untouched_and_too_wide_pans() -> Result<(), String> {
    let samples = [SampleSpec {
        name: b"",
        frames: vec![0; 2],
    }];
    let mut bytes = it_file(STEREO_LINEAR, &[0], &[], &samples, &[(4, four_rows())]);
    // Pans: disabled(16), surround(100), untouched(0xFF), >64(90), 0; vols: 64, >64(70), 10, 32, 0.
    bytes.splice(0x40..0x45, [0x80 | 16, 100, 0xff, 90, 0]);
    bytes.splice(0x80..0x85, [64, 70, 10, 32, 0]);
    let parsed = read(&bytes)?;
    let impulse = parsed.module().impulse().ok_or("Impulse Tracker parts")?;
    let read: Vec<(u8, u8, bool)> = impulse
        .song()
        .channels
        .iter()
        .take(6)
        .map(|channel| (channel.pan.get(), channel.volume, channel.enabled))
        .collect();
    assert_eq!(
        read,
        [
            (16, 64, false),
            (100, 64, true),
            (32, 64, true),
            (32, 32, true),
            (0, 0, true),
            (32, 64, true)
        ]
    );
    Ok(())
}

#[test]
fn orders_skip_254_end_at_255_and_from_200_and_missing_patterns_play_empty() -> Result<(), String> {
    let samples = [SampleSpec {
        name: b"",
        frames: vec![0; 2],
    }];
    let parsed = read(&it_file(
        STEREO_LINEAR,
        &[0, 254, 3, 200, 0],
        &[],
        &samples,
        &[(4, four_rows())],
    ))?;
    let module = parsed.module();
    assert_eq!(module.orders(), [0, 3]);
    assert_eq!(module.patterns().len(), 1);
    assert_eq!(lighttracker_engine::rows_of(module, 1), 64);
    let refused = parse_it(&it_file(
        STEREO_LINEAR,
        &[254, 255],
        &[],
        &samples,
        &[(4, four_rows())],
    ));
    assert_eq!(
        refused.map(|_| ()),
        Err(ItError::Refused(ItRefusal::InvalidHeader {
            field: ItField::Orders
        }))
    );
    assert_eq!(parse_it(b"IMPN").map(|_| ()), Err(ItError::NotIt));
    let mut oversized = it_file(STEREO_LINEAR, &[0], &[], &samples, &[(4, four_rows())]);
    oversized.resize(MODULE_MAX_BYTES + 1, 0);
    assert_eq!(parse_it(&oversized).map(|_| ()), Err(ItError::NotIt));
    oversized.truncate(MODULE_MAX_BYTES);
    assert!(parse_it(&oversized).is_ok());
    Ok(())
}

#[test]
fn the_orders_follow_impulse_trackers_own_jump_command() -> Result<(), String> {
    let samples = [SampleSpec {
        name: b"Kick",
        frames: vec![0, 64],
    }];
    let orders_with = |command: u8| -> Result<Vec<u8>, String> {
        let jumping = vec![0x81, 0x08, command, 2, 0, 0, 0, 0];
        let parsed = read(&it_file(
            STEREO_LINEAR,
            &[0, 255, 1],
            &[],
            &samples,
            &[(4, jumping), (4, vec![0; 4])],
        ))?;
        Ok(parsed.module().orders().to_vec())
    };
    assert_eq!(orders_with(2)?, [0, 1], "B02 jumps to order 2");
    assert_eq!(orders_with(11)?, [0], "K02 slides the volume");
    Ok(())
}

#[test]
fn instrument_mode_reads_the_instruments_beside_the_samples() -> Result<(), String> {
    let mut record = vec![0_u8; 554];
    for (slot, &byte) in record.iter_mut().zip(b"IMPI") {
        *slot = byte;
    }
    for key in 0..120 {
        if let Some(pair) = record.get_mut(0x40 + key * 2..0x40 + key * 2 + 2) {
            pair.copy_from_slice(&[u8::try_from(key).unwrap_or(0), 1]);
        }
    }
    if let Some(volume) = record.get_mut(0x18) {
        *volume = 100;
    }
    let samples = [SampleSpec {
        name: b"Pad",
        frames: vec![0; 2],
    }];
    let parsed = read(&it_file(
        STEREO_LINEAR | INSTRUMENT_MODE,
        &[0],
        &[record],
        &samples,
        &[(4, four_rows())],
    ))?;
    let instruments = parsed
        .module()
        .impulse()
        .and_then(|impulse| impulse.instruments())
        .ok_or("instrument mode reads the instruments")?;
    assert_eq!(instruments.len(), 1);
    let parts = instruments
        .first()
        .and_then(Option::as_ref)
        .map(|i| i.parts())
        .ok_or("one instrument")?;
    assert_eq!(parts.global_volume, 100);
    assert_eq!(
        parts.keyboard.get(60).map(|key| (key.note, key.sample)),
        Some((60, 1))
    );
    Ok(())
}

fn unplayed_rows() -> Vec<u8> {
    vec![
        0x81, 0x0c, 125, 27, 0, // channel 1: mask 0x0C, volume 125, command 27
        0x82, 0x0c, 223, 0x41, 1, // channel 2: mask 0x0C, volume 223, command 0x41
        0x83, 0x08, 0, 0x0a, // channel 3: mask 0x08, command 0 with parameter 0x0A
        0x81, 0x04, 10, 0, // channel 1 again: mask 0x04, volume 10; end of row 0
        0x02, 213, 0x1f, 0, 0, // channel 2: mask kept, volume 213, command 0x1F; end of row 1
        0x81, 0x40, 0x82, 0x80, 0, // channels 1 and 2 recall volume and command; end of row 2
    ]
}

#[test]
fn volumes_and_commands_past_z_a_tracker_plays_are_warned_of_by_cell() -> Result<(), String> {
    let samples = [SampleSpec {
        name: b"",
        frames: vec![0; 2],
    }];
    let parsed = read(&it_file(
        STEREO_LINEAR,
        &[0],
        &[],
        &samples,
        &[(3, unplayed_rows())],
    ))?;
    assert_eq!(parsed.module().channels().get(), 3);
    assert_eq!(cell(&parsed, 0, 0), Some([0, 0, 11, 27, 0]));
    assert_eq!(cell(&parsed, 0, 1), Some([0, 0, 0, 0x41, 1]));
    assert_eq!(cell(&parsed, 0, 2), Some([0, 0, 0, 0, 0x0a]));
    assert_eq!(cell(&parsed, 1, 1), Some([0, 0, 0, 0x1f, 0]));
    assert_eq!(cell(&parsed, 2, 0), Some([0, 0, 11, 0, 0]));
    assert_eq!(cell(&parsed, 2, 1), Some([0, 0, 0, 0x1f, 0]));
    let cells = |count: u32| PatternCellCount::new(count).map_err(|err| format!("{err:?}"));
    // 1 unplayed volume (ch 2 offset 223); 4 unplayed effects (27, 0x41, 0x1F, recalled 0x1F).
    assert_eq!(
        parsed.warnings(),
        [
            ParseWarning::VolumeNotPlayed {
                what: PatternPart(0),
                cells: cells(1)?
            },
            ParseWarning::EffectNotPlayed {
                what: PatternPart(0),
                cells: cells(4)?
            },
        ]
    );
    Ok(())
}

#[test]
fn only_what_impulse_tracker_or_libopenmpt_plays_is_warned_as_not_played() -> Result<(), String> {
    let samples = [SampleSpec {
        name: b"",
        frames: vec![0; 2],
    }];
    let warnings = |packed: Vec<u8>| -> Result<Vec<ParseWarning>, String> {
        Ok(
            read(&it_file(STEREO_LINEAR, &[0], &[], &samples, &[(1, packed)]))?
                .warnings()
                .to_vec(),
        )
    };
    let cells = |count: u32| PatternCellCount::new(count).map_err(|err| format!("{err:?}"));
    // IT plays `cmd & 31` in A..Z; libopenmpt plays `cmd | 0x40` in A..Z or [\]^_ (7 of 12 played).
    let commands = [
        0x21_u8, 0x41, 0x5b, 0x72, 0x81, 0x3a, 0x5a, 0x20, 0x3b, 0x40, 0x60, 0x80,
    ];
    let packed: Vec<u8> = (0x81_u8..)
        .zip(commands)
        .flat_map(|(channel, command)| [channel, 0x08, command, 1])
        .chain([0])
        .collect();
    assert_eq!(
        warnings(packed)?,
        [ParseWarning::EffectNotPlayed {
            what: PatternPart(0),
            cells: cells(7)?
        }]
    );
    // S9E/S9F: OpenMPT only; S91: both; S9A: neither.
    let packed: Vec<u8> = (0x81_u8..)
        .zip([0x9e_u8, 0x9f, 0x91, 0x9a])
        .flat_map(|(channel, parameter)| [channel, 0x08, 19, parameter])
        .chain([0])
        .collect();
    assert_eq!(
        warnings(packed)?,
        [ParseWarning::EffectNotPlayed {
            what: PatternPart(0),
            cells: cells(2)?
        }]
    );
    // 223..=232: OpenMPT offsets; 125..=127, 213..=222, 233..=255: neither.
    let volumes = [223_u8, 232, 125, 213, 222, 233, 255];
    let packed: Vec<u8> = (0x81_u8..)
        .zip(volumes)
        .flat_map(|(channel, volume)| [channel, 0x04, volume])
        .chain([0])
        .collect();
    assert_eq!(
        warnings(packed)?,
        [ParseWarning::VolumeNotPlayed {
            what: PatternPart(0),
            cells: cells(2)?
        }]
    );
    Ok(())
}

#[test]
fn volume_bytes_are_words_to_124_and_from_128_to_212_offsets_from_223_to_232_and_otherwise_keep_the_volume()
-> Result<(), String> {
    let samples = [SampleSpec {
        name: b"",
        frames: vec![0; 2],
    }];
    // Row 0 sets vol 20; row 1 recalls alongside boundary bytes; row 2 recalls again.
    let fresh = [223_u8, 232, 125, 127, 213, 222, 233, 255, 0, 124, 128, 212];
    let channels = || (0x81_u8..).take(fresh.len());
    let packed: Vec<u8> = channels()
        .flat_map(|channel| [channel, 0x04, 20])
        .chain([0])
        .chain(
            channels()
                .zip(fresh)
                .flat_map(|(channel, byte)| [channel, 0x44, byte]),
        )
        .chain([0])
        .chain(channels().flat_map(|channel| [channel, 0x40]))
        .chain([0])
        .collect();
    let parsed = read(&it_file(STEREO_LINEAR, &[0], &[], &samples, &[(3, packed)]))?;
    let volumes = |row: usize| {
        (0..fresh.len())
            .map(|channel| cell(&parsed, row, channel).map_or(u8::MAX, |c| c[2]))
            .collect::<Vec<_>>()
    };
    let played = [0, 0, 21, 21, 21, 21, 21, 21, 1, 125, 129, 213];
    assert_eq!(volumes(1), played);
    assert_eq!(volumes(2), played);
    // The two offsets of row 1 and the two row 2 recalls.
    let cells = PatternCellCount::new(4).map_err(|err| format!("{err:?}"))?;
    assert_eq!(
        parsed.warnings(),
        [ParseWarning::VolumeNotPlayed {
            what: PatternPart(0),
            cells
        }]
    );
    Ok(())
}

#[test]
fn a_volume_read_after_a_recalled_offset_plays() -> Result<(), String> {
    let samples = [SampleSpec {
        name: b"",
        frames: vec![0; 2],
    }];
    // Row 0: offset 223; row 1: recall (0x40) + fresh volume 30 (0x04).
    let packed = vec![0x81, 0x04, 223, 0, 0x81, 0x44, 30, 0];
    let parsed = read(&it_file(STEREO_LINEAR, &[0], &[], &samples, &[(2, packed)]))?;
    assert_eq!(cell(&parsed, 1, 0).map(|c| c[2]), Some(31));
    let cells = PatternCellCount::new(1).map_err(|err| format!("{err:?}"))?;
    assert_eq!(
        parsed.warnings(),
        [ParseWarning::VolumeNotPlayed {
            what: PatternPart(0),
            cells
        }]
    );
    Ok(())
}

#[test]
fn a_pattern_the_file_cuts_short_or_points_past_warns_truncated() -> Result<(), String> {
    let samples = [SampleSpec {
        name: b"Kick",
        frames: vec![0, 64],
    }];
    let whole = it_file(STEREO_LINEAR, &[0], &[], &samples, &[(4, four_rows())]);
    let truncated = [ParseWarning::Truncated {
        what: FilePart::Pattern(PatternPart(0)),
    }];
    let cut = whole.get(..whole.len() - 3).unwrap_or_default();
    assert_eq!(read(cut)?.warnings(), truncated);
    let mut past = whole.clone();
    let beyond = u32::try_from(whole.len() + 10).map_err(|err| err.to_string())?;
    if let Some(pointer) = past.get_mut(HEADER_BYTES + 1 + 4..HEADER_BYTES + 1 + 8) {
        pointer.copy_from_slice(&beyond.to_le_bytes());
    }
    let parsed = read(&past)?;
    assert_eq!(parsed.warnings(), truncated);
    assert_eq!(lighttracker_engine::rows_of(parsed.module(), 0), 64);
    assert!(read(&whole)?.warnings().is_empty());
    Ok(())
}

#[test]
fn a_pattern_pointer_of_0_is_impulse_tracker_s_own_empty_64_row_pattern() -> Result<(), String> {
    let samples = [SampleSpec {
        name: b"",
        frames: vec![0; 2],
    }];
    let mut bytes = it_file(
        STEREO_LINEAR,
        &[0, 1],
        &[],
        &samples,
        &[(4, four_rows()), (4, four_rows())],
    );
    // Offset of pattern 1 pointer after header, 2 orders, 1 sample pointer, and pattern 0 pointer.
    let pattern_1 = HEADER_BYTES + 2 + 4 + 4;
    bytes.splice(pattern_1..pattern_1 + 4, [0; 4]);
    let parsed = read(&bytes)?;
    assert_eq!(parsed.warnings(), []);
    assert_eq!(
        (rows_of(parsed.module(), 0), rows_of(parsed.module(), 1)),
        (4, 64)
    );
    Ok(())
}

fn past_the_last_channel() -> Vec<u8> {
    vec![
        0xc0, 0x01, 60, // channel 64: mask 0x01, note
        0xc1, 0x01, 60, // channel 65: note
        0xc2, 0x01, 253, // channel 66: no note
        0xc1, 0x02, 1, 0, // channel 65 again: instrument; end of row 0
        0xc1, 0x10, // channel 65: mask 0x10 recalls its note
        0xc2, 0x01, 60, 0, // channel 66: note; end of row 1
    ]
}

#[test]
fn a_pattern_s_rows_out_of_range_its_1024th_row_and_its_cells_past_channel_64_are_warned_of()
-> Result<(), String> {
    let samples = [SampleSpec {
        name: b"",
        frames: vec![0; 2],
    }];
    let patterns = [
        (0, Vec::new()),
        (1025, Vec::new()),
        (1024, Vec::new()),
        (1023, Vec::new()),
        (2, past_the_last_channel()),
    ];
    let parsed = read(&it_file(
        STEREO_LINEAR,
        &[0, 1, 2, 3, 4],
        &[],
        &samples,
        &patterns,
    ))?;
    let module = parsed.module();
    let rows: Vec<u16> = (0..5).map(|order| rows_of(module, order)).collect();
    assert_eq!(rows, [64, 64, 1023, 1023, 2]);
    assert_eq!(module.channels().get(), 64);
    let last = module.patterns().get(4).ok_or("pattern 4")?;
    assert_eq!(last.cells().get(63 * 5), Some(&61), "channel 64 is kept");
    let rows_out_of_range = |pattern, stated| {
        OutOfRangePatternRows::new(stated)
            .map(|rows| ParseWarning::PatternRowsOutOfRange {
                what: PatternPart(pattern),
                rows,
            })
            .map_err(|err| format!("{err:?}"))
    };
    assert_eq!(
        parsed.warnings(),
        [
            rows_out_of_range(0, 0)?,
            rows_out_of_range(1, 1025)?,
            ParseWarning::PatternRowLeftOut {
                what: PatternPart(2)
            },
            ParseWarning::CellsPastLastChannel {
                what: PatternPart(4),
                cells: PatternCellCount::new(3).map_err(|err| format!("{err:?}"))?,
            },
        ]
    );
    let within = it_file(
        STEREO_LINEAR,
        &[0],
        &[],
        &samples,
        &[(1023, Vec::new()), (1, vec![0xc0, 0x01, 60, 0])],
    );
    assert!(
        read(&within)?.warnings().is_empty(),
        "1023 rows and channel 64 play whole"
    );
    Ok(())
}

#[test]
fn each_volume_column_word_names_its_command_and_value_at_both_ends() -> Result<(), String> {
    let samples = [SampleSpec {
        name: b"",
        frames: vec![0; 2],
    }];
    let parsed = read(&it_file(
        STEREO_LINEAR,
        &[0],
        &[],
        &samples,
        &[(4, four_rows())],
    ))?;
    let words = cell_words(parsed.module());
    // Stored volume byte is file byte + 1.
    let ends: [(u8, &str); 20] = [
        (0, "v00"),
        (64, "v64"),
        (65, "a00"),
        (74, "a09"),
        (75, "b00"),
        (84, "b09"),
        (85, "c00"),
        (94, "c09"),
        (95, "d00"),
        (104, "d09"),
        (105, "e00"),
        (114, "e09"),
        (115, "f00"),
        (124, "f09"),
        (128, "p00"),
        (192, "p64"),
        (193, "g00"),
        (202, "g09"),
        (203, "h00"),
        (212, "h09"),
    ];
    for (byte, word) in ends {
        assert_eq!(
            words
                .volumes()
                .get(usize::from(byte) + 1)
                .map(AsRef::as_ref),
            Some(word),
            "byte {byte}"
        );
    }
    Ok(())
}

#[test]
fn a_channel_that_only_recalls_holds_no_lane() -> Result<(), String> {
    let samples = [SampleSpec {
        name: b"",
        frames: vec![0; 2],
    }];
    // Ch 1 plays C-5; ch 3 uses recall-only mask 0xF0.
    let packed = vec![0x81, 0x01, 60, 0x83, 0xf0, 0];
    let parsed = read(&it_file(STEREO_LINEAR, &[0], &[], &samples, &[(1, packed)]))?;
    assert_eq!(parsed.module().channels().get(), 1);
    Ok(())
}

struct Seeded(u64);
impl Seeded {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(bound.max(1)).unwrap_or(1)).unwrap_or(0)
    }
    fn byte(&mut self) -> u8 {
        u8::try_from(self.next() & 0xff).unwrap_or(0)
    }
}

#[test]
fn random_and_mutated_files_read_without_a_panic() {
    let mut seeded = Seeded(0x2026_1129_0031_17ea);
    let samples = [
        SampleSpec {
            name: b"One",
            frames: vec![1, 2, 3, 4, 5, 6, 7, 8],
        },
        SampleSpec {
            name: b"Two",
            frames: vec![9; 16],
        },
    ];
    let mut record = vec![0_u8; 554];
    for (slot, &byte) in record.iter_mut().zip(b"IMPI") {
        *slot = byte;
    }
    let crafted = it_file(
        STEREO_LINEAR | INSTRUMENT_MODE,
        &[0, 1, 255],
        &[record],
        &samples,
        &[(4, four_rows()), (64, four_rows())],
    );
    let (mut read_whole, mut refused) = (0_usize, 0_usize);
    for round in 0..6_000 {
        let mut bytes = if round % 2 == 0 {
            let mut random: Vec<u8> = (0..HEADER_BYTES + seeded.below(4_096))
                .map(|_| seeded.byte())
                .collect();
            for (slot, &byte) in random.iter_mut().zip(b"IMPM") {
                *slot = byte;
            }
            for at in [0x20, 0x22, 0x24, 0x26] {
                let small = u8::try_from(seeded.below(12)).unwrap_or(0);
                if let Some(count) = random.get_mut(at..at + 2) {
                    count.copy_from_slice(&[small, 0]);
                }
            }
            random
        } else {
            crafted.clone()
        };
        for _ in 0..1 + seeded.below(16) {
            let at = seeded.below(bytes.len());
            if let Some(slot) = bytes.get_mut(at) {
                *slot = seeded.byte();
            }
        }
        if seeded.below(4) == 0 {
            bytes.truncate(seeded.below(bytes.len() + 1));
        }
        match parse_it(&bytes) {
            Ok(parsed) => {
                read_whole += 1;
                for pattern in parsed.module().patterns() {
                    for cell in pattern.cells().chunks_exact(5) {
                        let (note, volume) = (cell.first().copied(), cell.get(2).copied());
                        assert!(note.is_some_and(|n| n <= 120 || n >= 0xfd), "note {note:?}");
                        assert!(
                            volume.is_some_and(|v| v <= 125 || (129..=213).contains(&v)),
                            "volume {volume:?}"
                        );
                    }
                }
            }
            Err(_) => refused += 1,
        }
    }
    assert!(
        read_whole > 1_000 && refused > 100,
        "{read_whole} read, {refused} refused"
    );
}
