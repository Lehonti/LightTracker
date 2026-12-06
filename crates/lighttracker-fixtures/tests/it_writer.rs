#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::f64::consts::PI;
use std::num::NonZeroU32;

use lighttracker_engine::{
    CELL_BYTES, Impulse, Module, ModuleFormat, Parsed, SampleLoop, Tuning, f64_to_f32, parse_it,
    parse_module,
};
use lighttracker_fixtures::it_writer::{
    IT_AT_INSTRUMENT_COUNT, IT_AT_ORDER_COUNT, IT_AT_PATTERN_COUNT, IT_AT_SAMPLE_COUNT,
    IT_HEADER_BYTES, IT_ORDER_END, IT_ORDER_MARKER, IT_SIGNATURE, ItBits, ItCell, ItEnvelope,
    ItFlags, ItInstrument, ItLoop, ItPattern, ItSample, ItSong, ItVibrato, command_of,
    compress_it214, it_keyboard, pack_pattern, write_it,
};
use lighttracker_fixtures::libopenmpt::{
    COMPARE_RATE, COMPARE_RATE_F64, engine_render, engine_render_format_bytes, rendered_frames_at,
};
use lighttracker_fixtures::primitives::{XorShift32, low_u8_usize, round_i32, usize_to_f64};

const NOTE_FADE: u8 = 0xfd;
const NOTE_CUT: u8 = 0xfe;
const NOTE_OFF: u8 = 0xff;

const LETTERS: [char; 26] = [
    'A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'I', 'J', 'K', 'L', 'M', 'N', 'O', 'P', 'Q', 'R', 'S',
    'T', 'U', 'V', 'W', 'X', 'Y', 'Z',
];

fn read_cell(cell: Option<&ItCell>) -> [u8; 5] {
    let Some(cell) = cell else {
        return [0; 5];
    };
    let shown = match cell.note {
        None => 0,
        Some(note) => {
            if note < 120 {
                note + 1
            } else if note == 254 {
                NOTE_CUT
            } else if note == 255 {
                NOTE_OFF
            } else {
                NOTE_FADE
            }
        }
    };
    [
        shown,
        cell.instrument.unwrap_or(0),
        cell.volume.map_or(0, |v| v + 1),
        cell.command.map_or(0, |(letter, _)| command_of(letter)),
        cell.command.map_or(0, |(_, param)| param),
    ]
}

fn read_back(song: &ItSong) -> Result<Parsed, String> {
    parse_it(&write_it(song)).map_err(|err| format!("the written song is refused: {err:?}"))
}

fn assert_cells(module: &Module, song: &ItSong) -> Result<(), String> {
    let channels = usize::from(module.channels().get());
    for (index, pattern) in song.patterns.iter().enumerate() {
        let read = module
            .patterns()
            .get(index)
            .ok_or_else(|| format!("missing pattern {index}"))?;
        assert_eq!(read.rows().get(), pattern.rows, "pattern {index}'s rows");
        for row in 0..usize::from(pattern.rows) {
            for channel in 0..channels {
                let at = (row * channels + channel) * CELL_BYTES;
                let actual = read
                    .cells()
                    .get(at..at + CELL_BYTES)
                    .ok_or_else(|| format!("cell ({index}, {row}, {channel}) out of bounds"))?;
                let expected = pattern
                    .cells
                    .get(row)
                    .and_then(|r| r.get(channel))
                    .and_then(Option::as_ref);
                assert_eq!(
                    actual,
                    read_cell(expected).as_slice(),
                    "pattern {index} row {row} channel {channel}"
                );
            }
        }
    }
    Ok(())
}

fn make_frames(rng: &mut XorShift32, count: usize, bits: ItBits) -> Vec<f32> {
    let scale: u32 = match bits {
        ItBits::Eight => 128,
        ItBits::Sixteen => 32_768,
    };
    let scale_i32 = i32::try_from(scale).unwrap_or(128);
    let scale_f64 = f64::from(scale);
    (0..count)
        .map(|_| {
            let drawn = i32::try_from(rng.next_bounded(2 * scale)).unwrap_or(0);
            f64_to_f32(f64::from(drawn - scale_i32) / scale_f64)
        })
        .collect()
}

fn every_kind_of_cell() -> Vec<Vec<Option<ItCell>>> {
    let vol_ranges: [u8; 9] = [65, 75, 85, 95, 105, 115, 193, 203, 212];
    let mut rows = Vec::with_capacity(LETTERS.len() * 2);
    for (index, &letter) in LETTERS.iter().enumerate() {
        let idx = low_u8_usize(index);
        let vol_pick = vol_ranges.get(index % 9).copied().unwrap_or(65);
        let first = ItCell {
            note: Some(idx * 4),
            instrument: Some(1 + (idx % 2)),
            volume: Some(idx * 2),
            command: Some((letter, idx * 9)),
        };
        let second = ItCell {
            note: Some(254 + (idx % 2)),
            command: Some((letter, 0x10)),
            ..ItCell::default()
        };
        rows.push(vec![
            Some(first),
            Some(second),
            Some(ItCell {
                note: Some(130),
                instrument: Some(2),
                volume: Some(128 + idx),
                ..ItCell::default()
            }),
            Some(ItCell {
                volume: Some(vol_pick),
                ..ItCell::default()
            }),
        ]);
        rows.push(vec![
            Some(first),
            Some(second),
            Some(ItCell::default()),
            Some(ItCell {
                volume: Some(64),
                ..ItCell::default()
            }),
        ]);
    }
    rows
}

#[test]
fn write_it_cells_read_back_in_it_words_through_fresh_and_repeated_masks() -> Result<(), String> {
    let mut pat1_cells: Vec<Vec<Option<ItCell>>> = vec![
        Vec::new(),
        vec![
            None,
            Some(ItCell {
                note: Some(60),
                instrument: Some(1),
                ..ItCell::default()
            }),
        ],
    ];
    pat1_cells.extend((0_u8..40).map(|row| {
        vec![Some(ItCell {
            command: Some(('H', row)),
            ..ItCell::default()
        })]
    }));

    let song = ItSong {
        title: Some(String::from("every cell")),
        orders: vec![0, 1, 255],
        patterns: vec![
            ItPattern {
                rows: 52,
                cells: every_kind_of_cell(),
            },
            ItPattern {
                rows: 64,
                cells: pat1_cells,
            },
        ],
        samples: vec![
            ItSample {
                frames: vec![0.0, 0.5, 0.0, -0.5],
                bits: ItBits::Eight,
                c5_speed: 8_363,
                volume: 64,
                ..ItSample::default()
            },
            ItSample {
                frames: vec![0.25],
                bits: ItBits::Eight,
                c5_speed: 8_363,
                volume: 32,
                ..ItSample::default()
            },
        ],
        ..ItSong::default()
    };

    let read = read_back(&song)?;
    assert!(
        read.warnings().is_empty(),
        "unexpected warnings: {:?}",
        read.warnings()
    );
    assert_eq!(read.module().channels().get(), 4);
    assert_cells(read.module(), &song)?;

    let first_pattern = song
        .patterns
        .first()
        .ok_or_else(|| String::from("missing pattern 0"))?;
    let packed = pack_pattern(first_pattern);
    let mut masks = BTreeSet::new();
    for pair in packed.windows(2) {
        if let [first, second] = *pair
            && (first & 0x80) != 0
            && second != 0
        {
            masks.insert(second);
        }
    }
    assert!(
        masks.iter().any(|&m| (m & 0xf0) != 0) && masks.iter().any(|&m| (m & 0x0f) != 0),
        "fresh fields and last values both packed"
    );
    Ok(())
}

#[test]
fn write_it_random_cells_over_16_channels_read_back_exactly() -> Result<(), String> {
    let mut rng = XorShift32::new(0x17);
    let special_notes: [u8; 3] = [120, 254, 255];
    let mut cells = Vec::with_capacity(64);
    for _ in 0..64 {
        let mut row = Vec::with_capacity(16);
        for _ in 0..16 {
            if rng.next_bounded(3) == 0 {
                row.push(None);
                continue;
            }
            let raw_note = if rng.next_bounded(4) == 0 {
                special_notes.get(rng.next_usize(3)).copied().unwrap_or(255)
            } else {
                low_u8_usize(rng.next_usize(120))
            };
            let note = (rng.next_bounded(3) != 0).then_some(raw_note);
            let raw_inst = 1 + low_u8_usize(rng.next_usize(3));
            let instrument = (rng.next_bounded(3) != 0).then_some(raw_inst);
            let raw_vol = low_u8_usize(rng.next_usize(4)) * 64;
            let volume = (rng.next_bounded(3) != 0).then_some(raw_vol);
            let raw_letter = LETTERS.get(rng.next_usize(26)).copied().unwrap_or('A');
            let raw_param = low_u8_usize(rng.next_usize(4)) * 0x40;
            let command = (rng.next_bounded(3) != 0).then_some((raw_letter, raw_param));
            row.push(Some(ItCell {
                note,
                instrument,
                volume,
                command,
            }));
        }
        cells.push(row);
    }

    let song = ItSong {
        orders: vec![0, 255],
        patterns: vec![ItPattern { rows: 64, cells }],
        samples: vec![ItSample {
            frames: vec![0.5, -0.5],
            bits: ItBits::Eight,
            c5_speed: 8_363,
            volume: 64,
            ..ItSample::default()
        }],
        ..ItSong::default()
    };
    let read = read_back(&song)?;
    assert_cells(read.module(), &song)
}

#[test]
fn write_it_samples_read_back_frame_for_frame() -> Result<(), String> {
    let mut rng = XorShift32::new(0x214);
    let samples = vec![
        ItSample {
            frames: make_frames(&mut rng, 3_000, ItBits::Eight),
            bits: ItBits::Eight,
            c5_speed: 8_363,
            volume: 64,
            loop_: Some(ItLoop {
                start: 100,
                end: 2_900,
                ping_pong: false,
            }),
            ..ItSample::default()
        },
        ItSample {
            frames: make_frames(&mut rng, 2_000, ItBits::Sixteen),
            bits: ItBits::Sixteen,
            c5_speed: 22_050,
            volume: 40,
            loop_: Some(ItLoop {
                start: 0,
                end: 2_000,
                ping_pong: true,
            }),
            ..ItSample::default()
        },
        ItSample {
            frames: make_frames(&mut rng, 0x8000 + 777, ItBits::Eight),
            bits: ItBits::Eight,
            c5_speed: 16_726,
            volume: 48,
            compressed: true,
            sustain: Some(ItLoop {
                start: 10,
                end: 500,
                ping_pong: false,
            }),
            ..ItSample::default()
        },
        ItSample {
            frames: make_frames(&mut rng, 0x4000 + 333, ItBits::Sixteen),
            bits: ItBits::Sixteen,
            c5_speed: 44_100,
            volume: 20,
            compressed: true,
            loop_: Some(ItLoop {
                start: 5,
                end: 9_000,
                ping_pong: true,
            }),
            ..ItSample::default()
        },
    ];
    let song = ItSong {
        orders: vec![0, 255],
        patterns: vec![ItPattern {
            rows: 1,
            cells: vec![vec![Some(ItCell {
                note: Some(60),
                instrument: Some(1),
                ..ItCell::default()
            })]],
        }],
        samples: samples.clone(),
        ..ItSong::default()
    };

    let read = read_back(&song)?;
    assert!(
        read.warnings().is_empty(),
        "unexpected warnings: {:?}",
        read.warnings()
    );
    for (index, sample) in samples.iter().enumerate() {
        let got = read
            .module()
            .instruments()
            .get(index)
            .and_then(|i| i.samples().first())
            .ok_or_else(|| format!("sample {} missing", index + 1))?;
        let got_bits: Vec<u32> = got.data().iter().copied().map(f32::to_bits).collect();
        let exp_bits: Vec<u32> = sample.frames.iter().copied().map(f32::to_bits).collect();
        assert_eq!(got_bits, exp_bits, "sample {}'s frames", index + 1);
        assert_eq!(
            got.volume().get().to_bits(),
            f64::from(sample.volume).to_bits()
        );
        assert!(matches!(
            got.tuning(),
            Tuning::MiddleC { rate } if rate.get().to_bits() == f64::from(sample.c5_speed).to_bits()
        ));
        let expected_loop = match sample.loop_ {
            None => SampleLoop::None,
            Some(l) => {
                let len = NonZeroU32::new(l.end - l.start).ok_or("loop length > 0")?;
                if l.ping_pong {
                    SampleLoop::ping_pong(l.start, len).map_err(|e| e.to_string())?
                } else {
                    SampleLoop::forward(l.start, len).map_err(|e| e.to_string())?
                }
            }
        };
        assert_eq!(got.loop_(), expected_loop, "sample {}'s loop", index + 1);
    }

    let sample2 = samples
        .get(2)
        .ok_or_else(|| String::from("missing sample 2"))?;
    let compressed = compress_it214(&sample2.frames, ItBits::Eight);
    assert!(
        usize_to_f64(compressed.len()) < usize_to_f64(sample2.frames.len()) * 9.0 / 8.0 + 8.0
            && compressed.len() > 0x8000,
        "two 8-bit blocks of 9-bit deltas"
    );
    Ok(())
}

#[test]
fn write_it_song_values_message_and_instrument_mode_read_back() -> Result<(), String> {
    let song = ItSong {
        title: Some(String::from("Values")),
        flags: ItFlags {
            instruments: true,
            linear_slides: false,
            old_effects: true,
            ..ItFlags::default()
        },
        global_volume: 96,
        speed: 4,
        tempo: 150,
        orders: vec![1, 254, 0, 255, 1],
        patterns: vec![
            ItPattern {
                rows: 16,
                cells: vec![vec![Some(ItCell {
                    note: Some(48),
                    instrument: Some(1),
                    ..ItCell::default()
                })]],
            },
            ItPattern {
                rows: 32,
                cells: vec![vec![Some(ItCell {
                    note: Some(50),
                    instrument: Some(2),
                    ..ItCell::default()
                })]],
            },
        ],
        samples: vec![ItSample {
            frames: vec![0.5, -0.5],
            bits: ItBits::Eight,
            c5_speed: 8_363,
            volume: 64,
            ..ItSample::default()
        }],
        instruments: vec![
            ItInstrument {
                fadeout: 256,
                volume_envelope: Some(ItEnvelope {
                    nodes: vec![(64, 0), (32, 10), (0, 20)],
                    sustain: Some((1, 1)),
                    ..ItEnvelope::default()
                }),
                ..ItInstrument::default()
            },
            ItInstrument {
                new_note_action: 1,
                duplicate_check: 1,
                duplicate_action: 2,
                pan_envelope: Some(ItEnvelope {
                    nodes: vec![(-32, 0), (32, 8)],
                    loop_: Some((0, 1)),
                    ..ItEnvelope::default()
                }),
                ..ItInstrument::default()
            },
        ],
        message: Some(vec![
            String::from("first line"),
            String::from("second line"),
        ]),
        ..ItSong::default()
    };

    let read = read_back(&song)?;
    let module = read.module();
    assert!(
        read.warnings().is_empty(),
        "unexpected warnings: {:?}",
        read.warnings()
    );
    assert_eq!(module.title(), "Values");
    assert_eq!(module.tracker(), "Impulse Tracker 2.14");
    assert_eq!(module.default_speed().get(), 4);
    assert_eq!(module.default_tempo().get().to_bits(), 150.0_f64.to_bits());
    assert_eq!(module.global_volume().get(), 48);
    assert_eq!(module.orders(), &[1, 0]);
    let message_lines: Option<Vec<&str>> = module
        .message()
        .map(|lines| lines.iter().map(Box::as_ref).collect());
    assert_eq!(
        message_lines.as_deref(),
        Some(["first line", "second line"].as_slice())
    );
    let rows: Vec<u16> = module.patterns().iter().map(|p| p.rows().get()).collect();
    assert_eq!(rows, [16, 32]);
    Ok(())
}

#[test]
fn it_layout_counts_and_order_codes() -> Result<(), String> {
    let sample_template = ItSample {
        frames: vec![0.5, -0.5],
        bits: ItBits::Eight,
        c5_speed: 8_363,
        volume: 64,
        ..ItSample::default()
    };
    let song = ItSong {
        orders: vec![1, IT_ORDER_MARKER, 0, IT_ORDER_END, 1],
        patterns: vec![
            ItPattern {
                rows: 4,
                cells: vec![vec![Some(ItCell {
                    note: Some(48),
                    instrument: Some(1),
                    ..ItCell::default()
                })]],
            },
            ItPattern {
                rows: 8,
                cells: vec![vec![Some(ItCell {
                    note: Some(50),
                    instrument: Some(2),
                    ..ItCell::default()
                })]],
            },
            ItPattern {
                rows: 2,
                cells: Vec::new(),
            },
        ],
        samples: vec![
            sample_template.clone(),
            sample_template.clone(),
            sample_template.clone(),
            sample_template,
        ],
        instruments: vec![ItInstrument::default(), ItInstrument::default()],
        flags: ItFlags {
            instruments: true,
            ..ItFlags::default()
        },
        ..ItSong::default()
    };

    let bytes = write_it(&song);
    let u16_at = |offset: usize| -> Result<u16, String> {
        let pair: [u8; 2] = bytes
            .get(offset..offset + 2)
            .and_then(|s| s.try_into().ok())
            .ok_or_else(|| format!("u16 offset {offset} out of bounds"))?;
        Ok(u16::from_le_bytes(pair))
    };
    assert_eq!(
        bytes.get(..IT_SIGNATURE.len()),
        Some(IT_SIGNATURE.as_slice())
    );
    assert_eq!(
        [
            u16_at(IT_AT_ORDER_COUNT)?,
            u16_at(IT_AT_INSTRUMENT_COUNT)?,
            u16_at(IT_AT_SAMPLE_COUNT)?,
            u16_at(IT_AT_PATTERN_COUNT)?,
        ],
        [5, 2, 4, 3]
    );
    assert_eq!(
        bytes.get(IT_HEADER_BYTES..IT_HEADER_BYTES + song.orders.len()),
        Some(song.orders.as_slice())
    );
    assert_eq!(read_back(&song)?.module().orders(), &[1, 0]);

    let mut ends_read = Vec::new();
    for code in 200_u8..=255 {
        let mut probe = song.clone();
        probe.orders = vec![0, code, 1];
        if read_back(&probe)?.module().orders().len() == 1 {
            ends_read.push(code);
        }
    }
    let expected_ends: Vec<u8> = (200_u8..=253)
        .chain(std::iter::once(IT_ORDER_END))
        .collect();
    assert_eq!(ends_read, expected_ends);
    Ok(())
}

#[test]
fn it_module_own_parts_cross_wire_whole_and_render_identically() -> Result<(), String> {
    let tone: Vec<f32> = (0..64_usize)
        .map(|at| {
            let v = round_i32(120.0 * ((2.0 * PI * usize_to_f64(at)) / 32.0).sin());
            f64_to_f32(f64::from(v) / 128.0)
        })
        .collect();
    let song = ItSong {
        flags: ItFlags {
            instruments: true,
            compatible_gxx: true,
            ..ItFlags::default()
        },
        global_volume: 112,
        mix_volume: 64,
        channel_pans: vec![0, 64, 100, 20],
        channel_volumes: vec![64, 48, 32, 60],
        orders: vec![0, 255],
        patterns: vec![ItPattern {
            rows: 12,
            cells: vec![
                vec![
                    Some(ItCell {
                        note: Some(60),
                        instrument: Some(1),
                        volume: Some(64),
                        ..ItCell::default()
                    }),
                    Some(ItCell {
                        note: Some(64),
                        instrument: Some(2),
                        ..ItCell::default()
                    }),
                    Some(ItCell {
                        note: Some(48),
                        instrument: Some(1),
                        command: Some(('Z', 0x30)),
                        ..ItCell::default()
                    }),
                ],
                Vec::new(),
                vec![
                    Some(ItCell {
                        note: Some(62),
                        instrument: Some(1),
                        ..ItCell::default()
                    }),
                    None,
                    None,
                    Some(ItCell {
                        note: Some(72),
                        instrument: Some(2),
                        command: Some(('X', 0x10)),
                        ..ItCell::default()
                    }),
                ],
                Vec::new(),
                vec![
                    Some(ItCell {
                        note: Some(255),
                        ..ItCell::default()
                    }),
                    Some(ItCell {
                        note: Some(254),
                        ..ItCell::default()
                    }),
                ],
                vec![Some(ItCell {
                    note: Some(65),
                    instrument: Some(1),
                    command: Some(('S', 0x77)),
                    ..ItCell::default()
                })],
            ],
        }],
        samples: vec![
            ItSample {
                frames: tone.clone(),
                bits: ItBits::Eight,
                c5_speed: 8_363,
                volume: 64,
                global_volume: Some(48),
                pan: Some(20),
                loop_: Some(ItLoop {
                    start: 0,
                    end: 64,
                    ping_pong: false,
                }),
                sustain: Some(ItLoop {
                    start: 0,
                    end: 32,
                    ping_pong: true,
                }),
                vibrato: Some(ItVibrato {
                    speed: 8,
                    depth: 4,
                    rate: 16,
                    wave: 2,
                }),
                ..ItSample::default()
            },
            ItSample {
                frames: tone,
                bits: ItBits::Sixteen,
                c5_speed: 16_726,
                volume: 40,
                loop_: Some(ItLoop {
                    start: 16,
                    end: 48,
                    ping_pong: false,
                }),
                compressed: true,
                ..ItSample::default()
            },
        ],
        instruments: vec![
            ItInstrument {
                name: Some(String::from("filtered")),
                new_note_action: 1,
                duplicate_check: 1,
                duplicate_action: 2,
                fadeout: 512,
                filter_cutoff: Some(100),
                filter_resonance: Some(40),
                random_volume: 20,
                volume_envelope: Some(ItEnvelope {
                    nodes: vec![(64, 0), (32, 8), (0, 24)],
                    sustain: Some((1, 1)),
                    ..ItEnvelope::default()
                }),
                pan_envelope: Some(ItEnvelope {
                    nodes: vec![(-16, 0), (16, 12)],
                    loop_: Some((0, 1)),
                    carry: true,
                    ..ItEnvelope::default()
                }),
                pitch_envelope: Some(ItEnvelope {
                    nodes: vec![(32, 0), (0, 16)],
                    filter: true,
                    ..ItEnvelope::default()
                }),
                ..ItInstrument::default()
            },
            ItInstrument {
                name: Some(String::from("keyed")),
                keyboard: Some(it_keyboard(|key| (key, 2))),
                pitch_pan_separation: -8,
                pitch_pan_center: 60,
                pan: Some(48),
                random_pan: 8,
                ..ItInstrument::default()
            },
        ],
        ..ItSong::default()
    };

    let bytes = write_it(&song);
    let read = parse_it(&bytes).map_err(|e| format!("parse_it refused: {e:?}"))?;
    let module = read.module();
    assert_eq!(
        module
            .impulse()
            .and_then(Impulse::instruments)
            .map(<[_]>::len),
        Some(2),
        "the facts carry the instruments"
    );
    assert_eq!(
        module.impulse().map(|imp| imp.samples().len()),
        Some(2),
        "and the samples' own parts"
    );

    let shipped =
        parse_module(&bytes).map_err(|e| format!("the shipped build refuses the song: {e:?}"))?;
    assert!(
        shipped.module().bit_eq(module),
        "the page's reader reads the parts the tests' reader reads"
    );

    let from_file = engine_render_format_bytes(&bytes, ModuleFormat::It, COMPARE_RATE_F64)?;
    let from_wire = engine_render(module, COMPARE_RATE_F64)?;
    assert!(
        from_file.left.len() > 4_800,
        "premise: the song plays a tenth of a second at least"
    );
    for (side, wire, file) in [
        ("left", &from_wire.left, &from_file.left),
        ("right", &from_wire.right, &from_file.right),
    ] {
        assert_eq!(wire.len(), file.len(), "{side}");
        let parted = wire
            .iter()
            .zip(file.iter())
            .position(|(&a, &b)| a.to_bits() != b.to_bits());
        assert_eq!(parted, None, "{side} first parts at frame {parted:?}");
    }
    Ok(())
}

#[test]
fn libopenmpt_opens_every_song_write_it_lays_out() -> Result<(), String> {
    let sine: Vec<f32> = (0..64_usize)
        .map(|at| {
            let v = round_i32(127.0 * ((2.0 * PI * usize_to_f64(at)) / 64.0).sin());
            f64_to_f32(f64::from(v) / 128.0)
        })
        .collect();
    let song = ItSong {
        orders: vec![0, 255],
        patterns: vec![ItPattern {
            rows: 8,
            cells: vec![vec![Some(ItCell {
                note: Some(60),
                instrument: Some(1),
                volume: Some(64),
                command: Some(('A', 3)),
            })]],
        }],
        samples: vec![ItSample {
            frames: sine,
            bits: ItBits::Eight,
            c5_speed: 8_363,
            volume: 64,
            loop_: Some(ItLoop {
                start: 0,
                end: 64,
                ping_pong: false,
            }),
            compressed: true,
            ..ItSample::default()
        }],
        instruments: vec![ItInstrument {
            volume_envelope: Some(ItEnvelope {
                nodes: vec![(64, 0), (0, 16)],
                ..ItEnvelope::default()
            }),
            ..ItInstrument::default()
        }],
        flags: ItFlags {
            instruments: true,
            ..ItFlags::default()
        },
        ..ItSong::default()
    };
    assert!(rendered_frames_at(&write_it(&song), COMPARE_RATE)? > 0);
    Ok(())
}
