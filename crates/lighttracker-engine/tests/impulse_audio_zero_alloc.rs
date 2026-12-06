use std::hint::black_box;
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use cap::Cap;
use lighttracker_engine::{
    EngineView, INTERPOLATION_MODES, InterpolationMode, PlaybackMode, Song, parse_it,
    restore_snapshot, snapshot_of,
};

#[global_allocator]
static ALLOCATOR: Cap<std::alloc::System> = Cap::new(std::alloc::System, usize::MAX);

const RATE: f64 = 48_000.0;
const BLOCK: usize = 8_192;
// ~70 s at 48 kHz; enough to fill the NNA voice pool.
const MOST_BLOCKS: u64 = 400;

#[derive(Clone, Copy, Default)]
struct Cell {
    note: Option<u8>,
    instrument: Option<u8>,
    volume: Option<u8>,
    effect: Option<(u8, u8)>,
}

const fn note(note: u8, instrument: u8) -> Cell {
    Cell {
        note: Some(note),
        instrument: Some(instrument),
        volume: None,
        effect: None,
    }
}

const fn command(letter: u8, parameter: u8) -> Cell {
    Cell {
        note: None,
        instrument: None,
        volume: None,
        effect: Some((letter, parameter)),
    }
}

impl Cell {
    const fn with(self, letter: u8, parameter: u8) -> Self {
        Self {
            effect: Some((letter, parameter)),
            ..self
        }
    }
}

fn put(bytes: &mut [u8], at: usize, value: &[u8]) {
    for (slot, &byte) in bytes.iter_mut().skip(at).zip(value) {
        *slot = byte;
    }
}

fn word(value: usize) -> [u8; 4] {
    u32::try_from(value).unwrap_or(0).to_le_bytes()
}

fn packed(rows: &[Vec<Cell>]) -> Vec<u8> {
    let mut out = Vec::new();
    for row in rows {
        for (channel, cell) in (1_u8..).zip(row) {
            let mask = u8::from(cell.note.is_some())
                | u8::from(cell.instrument.is_some()) << 1
                | u8::from(cell.volume.is_some()) << 2
                | u8::from(cell.effect.is_some()) << 3;
            if mask == 0 {
                continue;
            }
            out.extend([0x80 | channel, mask]);
            out.extend(
                cell.note
                    .into_iter()
                    .chain(cell.instrument)
                    .chain(cell.volume),
            );
            if let Some((letter, parameter)) = cell.effect {
                out.extend([letter - b'A' + 1, parameter]);
            }
        }
        out.push(0);
    }
    out
}

// (flags, [loop_start, loop_end, sustain_start, sustain_end], &[(value, tick)])
type EnvelopeBytes<'a> = (u8, [u8; 4], &'a [(i8, u16)]);

// IMPI record: actions = [NNA, DCT, DCA], all 120 keys -> sample 1.
fn instrument(
    actions: [u8; 3],
    fadeout: u16,
    swings: [u8; 2],
    filter: [u8; 2],
    envelopes: [EnvelopeBytes<'_>; 3],
) -> Vec<u8> {
    let mut record = vec![0_u8; 554];
    put(&mut record, 0, b"IMPI");
    put(&mut record, 0x11, &actions);
    put(&mut record, 0x14, &fadeout.to_le_bytes());
    put(&mut record, 0x16, &[8, 60, 128, 0x80]);
    put(&mut record, 0x1a, &swings);
    put(&mut record, 0x3a, &filter);
    for (at, key) in (0x40..).step_by(2).zip(0_u8..120) {
        put(&mut record, at, &[key, 1]);
    }
    for (at, (flags, loops, nodes)) in [0x130, 0x182, 0x1d4].into_iter().zip(envelopes) {
        put(
            &mut record,
            at,
            &[flags, u8::try_from(nodes.len()).unwrap_or(0)],
        );
        put(&mut record, at + 2, &loops);
        for (offset, &(value, tick)) in (at + 6..).step_by(3).zip(nodes) {
            let [low, high] = tick.to_le_bytes();
            put(&mut record, offset, &[value.to_le_bytes()[0], low, high]);
        }
    }
    record
}

fn file(speed: u8, orders: &[u8], patterns: &[Vec<Vec<Cell>>], instruments: &[Vec<u8>]) -> Vec<u8> {
    let frames = 256;
    let count = |items: usize| u16::try_from(items).unwrap_or(0).to_le_bytes();
    let mut bytes = vec![0_u8; 192];
    put(&mut bytes, 0, b"IMPM");
    put(&mut bytes, 0x20, &count(orders.len()));
    put(&mut bytes, 0x22, &count(instruments.len()));
    put(&mut bytes, 0x24, &[1]);
    put(&mut bytes, 0x26, &count(patterns.len()));
    put(&mut bytes, 0x28, &[0x14, 0x02, 0x14, 0x02]);
    put(&mut bytes, 0x2c, &(0x04_u16 | 0x08 | 0x01).to_le_bytes());
    put(&mut bytes, 0x30, &[128, 128, speed, 125, 128]);
    put(&mut bytes, 0x40, &[32; 64]);
    put(&mut bytes, 0x80, &[64; 64]);
    bytes.extend_from_slice(orders);
    let pointers = bytes.len();
    bytes.resize(pointers + 4 * (instruments.len() + 1 + patterns.len()), 0);
    let mut slots = (pointers..).step_by(4);
    for (record, slot) in instruments.iter().zip(slots.by_ref()) {
        let at = bytes.len();
        put(&mut bytes, slot, &word(at));
        bytes.extend_from_slice(record);
    }
    let sample = bytes.len();
    if let Some(slot) = slots.next() {
        put(&mut bytes, slot, &word(sample));
    }
    bytes.resize(sample + 80, 0);
    put(&mut bytes, sample, b"IMPS");
    put(&mut bytes, sample + 0x11, &[64, 0x01 | 0x10 | 0x20, 64]);
    put(&mut bytes, sample + 0x2e, &[0x01]);
    for (at, value) in [
        (0x30, frames),
        (0x34, 0),
        (0x38, frames),
        (0x3c, 8_363),
        (0x40, 32),
        (0x44, 160),
        (0x48, sample + 80),
    ] {
        put(&mut bytes, sample + at, &word(value));
    }
    put(&mut bytes, sample + 0x4c, &[16, 24, 64, 3]);
    bytes.extend((0..frames).map(|frame| if frame % 32 < 16 { 0x40_u8 } else { 0xc0 }));
    for (slot, rows) in slots.zip(patterns) {
        let at = bytes.len();
        put(&mut bytes, slot, &word(at));
        let data = packed(rows);
        bytes.extend(u16::try_from(data.len()).unwrap_or(0).to_le_bytes());
        bytes.extend(u16::try_from(rows.len()).unwrap_or(0).to_le_bytes());
        bytes.extend([0; 4]);
        bytes.extend(data);
    }
    bytes
}

// Exercises NNA continue/fade, voice stealing, filters, envelopes, Zxx, S70-S72, surround, random vibrato/panbrello.
fn crafted() -> Vec<u8> {
    let continuing = instrument(
        [1, 0, 0],
        32,
        [40, 24],
        [0x80 | 100, 0x80 | 40],
        [
            (
                0x07,
                [1, 2, 1, 2],
                &[(64, 0), (40, 6), (56, 12), (20, 30), (0, 48)],
            ),
            (0x0b, [0, 3, 0, 0], &[(0, 0), (24, 8), (-24, 16), (0, 24)]),
            (0x83, [0, 2, 0, 0], &[(32, 0), (-16, 20), (16, 40)]),
        ],
    );
    let fading = instrument(
        [3, 1, 1],
        128,
        [100, 64],
        [0x80 | 127, 0x80 | 20],
        [
            (0, [0; 4], &[(64, 0)]),
            (0, [0; 4], &[(0, 0)]),
            (0x03, [0, 3, 0, 0], &[(0, 0), (8, 10), (-8, 20), (0, 30)]),
        ],
    );
    let opening = vec![
        vec![note(59, 1).with(b'Z', 0x50), note(66, 2).with(b'H', 0x46)],
        vec![Cell::default(), command(b'S', 0x33)],
        vec![note(63, 1), command(b'H', 0x00)],
        vec![command(b'S', 0xb0), command(b'Y', 0x86)],
        vec![note(66, 1).with(b'Z', 0x30), command(b'S', 0x53)],
        vec![command(b'D', 0x02), note(71, 2).with(b'Y', 0x48)],
        vec![
            Cell {
                note: Some(255),
                ..Cell::default()
            },
            Cell::default(),
        ],
        vec![command(b'S', 0xb2), command(b'J', 0x47)],
        vec![note(61, 1).with(b'W', 0x01), note(62, 2)],
        vec![command(b'S', 0x71), command(b'R', 0x44)],
        vec![note(68, 1).with(b'X', 0x40), command(b'S', 0x91)],
        vec![
            Cell {
                note: Some(250),
                ..Cell::default()
            },
            note(64, 2).with(b'Q', 0x03),
        ],
        vec![note(70, 1).with(b'Z', 0x7f), command(b'S', 0x90)],
        vec![command(b'S', 0x70), note(64, 2)],
    ];
    let crowd: Vec<Vec<Cell>> = (0_u16..80)
        .map(|row| {
            let small = |value: u16| u8::try_from(value).unwrap_or(0);
            let first = if row % 10 == 9 {
                command(b'S', 0x71)
            } else {
                note(small(47 + row * 5 % 36), 1).with(b'Z', small(row * 11 % 128))
            };
            let other = if row % 2 == 0 {
                note(small(59 + row * 7 % 24), 2)
            } else if row % 5 == 0 {
                command(b'S', 0x72)
            } else {
                Cell::default()
            };
            vec![first, other]
        })
        .collect();
    file(3, &[0, 1, 1, 255], &[opening, crowd], &[continuing, fading])
}

fn allocated_by(run: impl FnOnce() -> Result<(), String>) -> Result<usize, String> {
    let before = ALLOCATOR.total_allocated();
    run()?;
    Ok(ALLOCATOR.total_allocated().saturating_sub(before))
}

fn audio_allocations(name: &str, bytes: &[u8]) -> Result<usize, String> {
    let song = Song::from_parsed(parse_it(bytes).map_err(|err| format!("{name}: {err:?}"))?);
    let pass = song.measure_pass(RATE);
    let mut engine = song.engine(RATE, PlaybackMode::Pass, Some(&pass));
    let mut view = EngineView::empty(song.module().channels());
    let (mut left, mut right) = (vec![0.0_f32; BLOCK], vec![0.0_f32; BLOCK]);
    let snapshots: Vec<_> = pass.snapshots().to_vec();
    let snapshot = snapshots
        .get(snapshots.len() / 2)
        .cloned()
        .unwrap_or_else(|| snapshot_of(engine.state()));
    let last_order = song.module().orders().len().saturating_sub(1);
    let frames = pass.frames();
    let half = f64::from(u32::try_from(frames / 2).unwrap_or(0));
    let quarter = f64::from(u32::try_from(frames / 4).unwrap_or(0));
    let past_end = f64::from(u32::try_from(frames + 48_000).unwrap_or(u32::MAX));
    let render = |engine: &mut lighttracker_engine::Engine,
                  left: &mut [f32],
                  right: &mut [f32],
                  count: usize|
     -> Result<(), String> {
        engine
            .render(left, right, count, 0)
            .map_err(|err| format!("{name}: {err:?}"))
    };
    render(&mut engine, &mut left, &mut right, 128)?;
    engine.view_into(&mut view);
    let mut most_pooled = 0_usize;
    let allocated = allocated_by(|| {
        for _ in 0..MOST_BLOCKS {
            if engine.ended() {
                break;
            }
            render(&mut engine, &mut left, &mut right, BLOCK)?;
            engine.view_into(&mut view);
            let pattern = usize::from(engine.state().module.channels().get());
            most_pooled = most_pooled.max(
                engine
                    .state()
                    .channels
                    .iter()
                    .skip(pattern)
                    .filter(|channel| channel.active)
                    .count(),
            );
        }
        engine.seek(0, 0);
        render(&mut engine, &mut left, &mut right, BLOCK)?;
        engine.seek(last_order, 0);
        render(&mut engine, &mut left, &mut right, 128)?;
        engine.seek_frame(half);
        render(&mut engine, &mut left, &mut right, BLOCK)?;
        engine
            .render_mono(&mut left, 128, 0)
            .map_err(|err| format!("{name}: {err:?}"))?;
        restore_snapshot(engine.state_mut(), &pass, &snapshot);
        render(&mut engine, &mut left, &mut right, BLOCK)?;
        engine.seek_frame(past_end);
        engine.set_muted(0, true);
        engine.seek_frame(quarter);
        render(&mut engine, &mut left, &mut right, BLOCK)?;
        engine.set_muted(0, false);
        engine.set_mode(PlaybackMode::Loop);
        engine.seek_frame(half);
        for _ in 0..(frames / u64::try_from(BLOCK).unwrap_or(1) + 2).min(MOST_BLOCKS) {
            render(&mut engine, &mut left, &mut right, BLOCK)?;
        }
        for mode in INTERPOLATION_MODES {
            engine.set_interpolation(mode);
            render(&mut engine, &mut left, &mut right, 1_024)?;
            engine
                .render_mono(&mut left, 1_024, 0)
                .map_err(|err| format!("{name}: {err:?}"))?;
        }
        engine.set_interpolation(InterpolationMode::Linear);
        engine.set_gain_db(-6.0).map_err(|err| format!("{err:?}"))?;
        render(&mut engine, &mut left, &mut right, 1_024)?;
        engine.view_into(&mut view);
        Ok(())
    })?;
    if most_pooled == 0 {
        return Err(format!(
            "{name}: no background voice sounded during the pass"
        ));
    }
    Ok(allocated)
}

// harness = false avoids concurrent test-harness allocations.
fn main() -> ExitCode {
    let mut out = std::io::stdout().lock();
    match run_suite() {
        Ok(songs) => {
            let _ = writeln!(out, "IMPULSE_AUDIO_ZERO_ALLOC songs={songs} allocated=0");
            ExitCode::SUCCESS
        }
        Err(err) => {
            let _ = writeln!(out, "IMPULSE_AUDIO_ZERO_ALLOC_ERROR {err}");
            ExitCode::FAILURE
        }
    }
}

fn run_suite() -> Result<usize, String> {
    let control = allocated_by(|| {
        black_box(Vec::<u8>::with_capacity(64));
        Ok(())
    })?;
    if control < 64 {
        return Err(format!("the allocator does not count: {control}"));
    }
    let mut songs = vec![(String::from("crafted"), crafted())];
    if let Ok(dir) = std::env::var("LIGHTTRACKER_IT_DIR") {
        let mut paths: Vec<_> = std::fs::read_dir(Path::new(&dir))
            .map_err(|err| format!("{dir}: {err}"))?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("it"))
            })
            .collect();
        paths.sort();
        for path in paths {
            let bytes = std::fs::read(&path).map_err(|err| format!("{}: {err}", path.display()))?;
            songs.push((path.display().to_string(), bytes));
        }
    }
    let mut allocating = Vec::new();
    for (name, bytes) in &songs {
        let allocated = audio_allocations(name, bytes)?;
        if allocated != 0 {
            allocating.push((name.clone(), allocated));
        }
    }
    if allocating.is_empty() {
        Ok(songs.len())
    } else {
        Err(format!(
            "bytes allocated by audio operations over {} songs: {allocating:?}",
            songs.len()
        ))
    }
}
