#![forbid(unsafe_code)]

use std::collections::HashSet;

use lighttracker_engine::{
    CELL_BYTES, CellField, CellWords, Effect, FormatCellWords, KEY_OFF_NOTE, MODULE_FORMATS,
    Module, ModuleFormat, PAN64_FIRST, PAN64_LAST, ParseWarning, PatternCellCount, PatternPart,
    Sample, SampleLoop, SampleParts, SampleVolume, Song, Tuning, UNPLAYED_LETTER_BASE,
    format_cell_words, instrument_of_sample,
};
use lighttracker_fixtures::commands::{
    FAR_DIGITS, S3M_LETTERS, SIX69_LETTERS, STM_LETTERS, far_slide_to_volume_of, far_volume_of,
    s3m_command_of_letter, six69_command_of_byte, six69_volume_of, stm_command_of_letter,
};
use lighttracker_fixtures::far_writer::{
    FarFile, FarFrames, FarPattern, FarSample, effect as far_effect,
    effect_cell as far_effect_cell, lay_out_far, note_cell as far_note_cell,
};
use lighttracker_fixtures::it_writer::{ItBits, ItCell, ItPattern, ItSample, ItSong, write_it};
use lighttracker_fixtures::mod_song::{ModSong, mod_instrument_of, mod_song_of};
use lighttracker_fixtures::mod_writer::write_mod;
use lighttracker_fixtures::mtm_song::{MtmSong, mtm_instrument_of, mtm_song_of};
use lighttracker_fixtures::mtm_writer::write_mtm;
use lighttracker_fixtures::s3m_song::{
    S3mSong, note as s3m_note, s3m_instrument_of, s3m_song_of, volume_of as s3m_volume_of,
};
use lighttracker_fixtures::s3m_writer::write_s3m_with_warnings;
use lighttracker_fixtures::six69_writer::{
    Six69File, Six69Magic, Six69Pattern, Six69Sample, command as six69_command,
    command_cell as six69_command_cell, lay_out_six69, note_cell as six69_note_cell,
    volume_cell as six69_volume_cell,
};
use lighttracker_fixtures::song::pattern_of;
use lighttracker_fixtures::stm_song::{StmSong, stm_instrument_of, stm_note, stm_song_of};
use lighttracker_fixtures::stm_writer::write_stm;
use lighttracker_fixtures::ult_song::{UltSong, ult_instrument_of, ult_song_of};
use lighttracker_fixtures::ult_writer::write_ult;

fn is_quiet(word: &str) -> bool {
    !word.is_empty() && word.bytes().all(|b| b == b'.')
}

fn hex2(byte: u8) -> String {
    format!("{byte:02X}")
}

fn word_of_note(table: &FormatCellWords, byte: u8) -> &str {
    table.notes().get(usize::from(byte)).map_or("", Box::as_ref)
}

fn word_of_instrument(table: &FormatCellWords, byte: u8) -> &str {
    table
        .instruments()
        .get(usize::from(byte))
        .map_or("", Box::as_ref)
}

fn word_of_volume(table: &FormatCellWords, byte: u8) -> &str {
    table
        .volumes()
        .get(usize::from(byte))
        .map_or("", Box::as_ref)
}

fn word_of_effect(table: &FormatCellWords, effect: u8, parameter: u8) -> &str {
    let key = (usize::from(effect) << 8) | usize::from(parameter);
    table.effects().get(key).map_or("", Box::as_ref)
}

fn effect_word_from_cell_words(words: &CellWords, effect: u8, parameter: u8) -> &str {
    if effect == 0 && parameter == 0 {
        return "...";
    }
    let key = (u16::from(effect) << 8) | u16::from(parameter);
    words
        .effect_keys()
        .binary_search(&key)
        .ok()
        .and_then(|idx| words.effect_words().get(idx))
        .map_or("...", Box::as_ref)
}

// Mirrors `web/src/lib/view/cells.ts` (`textOfCell(..., 'full')`).
fn cell_text_full(
    module: &Module,
    words: &CellWords,
    row: usize,
    channel: usize,
) -> Result<String, String> {
    let pattern = module
        .patterns()
        .first()
        .ok_or_else(|| String::from("module has no pattern 0"))?;
    let channels = usize::from(module.channels().get());
    let at = (row * channels + channel) * CELL_BYTES;
    let cells = pattern.cells();
    let note = cells
        .get(at + CellField::Note.offset())
        .copied()
        .ok_or_else(|| format!("cell ({row}, {channel}) out of bounds"))?;
    let instrument = cells
        .get(at + CellField::Instrument.offset())
        .copied()
        .ok_or_else(|| format!("cell ({row}, {channel}) instrument out of bounds"))?;
    let volume = cells
        .get(at + CellField::Volume.offset())
        .copied()
        .ok_or_else(|| format!("cell ({row}, {channel}) volume out of bounds"))?;
    let effect = cells
        .get(at + CellField::Effect.offset())
        .copied()
        .ok_or_else(|| format!("cell ({row}, {channel}) effect out of bounds"))?;
    let parameter = cells
        .get(at + CellField::Parameter.offset())
        .copied()
        .ok_or_else(|| format!("cell ({row}, {channel}) parameter out of bounds"))?;

    let volume_width = words
        .volumes()
        .iter()
        .map(|w| w.chars().count())
        .max()
        .unwrap_or(2);
    let effect_start = 8 + volume_width;

    let mut line = String::new();
    let push_at = |buf: &mut String, start: usize, word: &str| {
        while buf.chars().count() < start {
            buf.push(' ');
        }
        buf.push_str(word);
    };

    if note != 0 {
        let word = words
            .notes()
            .get(usize::from(note))
            .map_or("???", Box::as_ref);
        push_at(&mut line, 0, word);
    }
    if instrument != 0 {
        let word = words
            .instruments()
            .get(usize::from(instrument))
            .map_or("??", Box::as_ref);
        push_at(&mut line, 4, word);
    }
    if volume != 0 {
        let word = words
            .volumes()
            .get(usize::from(volume))
            .map_or("..", Box::as_ref);
        push_at(&mut line, 7, word);
    }
    if effect != 0 || parameter != 0 {
        let word = effect_word_from_cell_words(words, effect, parameter);
        push_at(&mut line, effect_start, word);
    }
    Ok(line)
}

fn open_song_and_words(bytes: &[u8]) -> Result<(Song, CellWords), String> {
    let song = Song::open(bytes).map_err(|err| format!("refused: {err:?}"))?;
    let words = song.words();
    Ok((song, words))
}

fn far_command_of_digit(digit: char, x: u8) -> Result<(Effect, u8), String> {
    let low = x & 0x0f;
    match digit {
        '1' => Ok((Effect::PortaUpWithFine, 0xf0 | low)),
        '2' => Ok((Effect::PortaDownWithFine, 0xf0 | low)),
        '3' => Ok((Effect::FarNotePort, low)),
        '4' => Ok((Effect::FarRetrig, low)),
        '5' => Ok((Effect::Vibrato, low)),
        '6' => Ok((Effect::FarVibratoSpeed, low)),
        '7' => Ok((Effect::FarVolumeSlideUp, low)),
        '8' => Ok((Effect::VolumeSlideWithFine, low)),
        '9' => Ok((Effect::FarSustainedVibrato, low)),
        'B' => Ok((Effect::ExtendedSt3, 0x80 | low)),
        'C' => Ok((Effect::DelayAsRetrig, 0xd0 | low)),
        'D' => Ok((Effect::FarFineTempo, 0xd0 | low)),
        'E' => Ok((Effect::FarFineTempo, 0xe0 | low)),
        'F' => Ok((Effect::SetSpeed, low)),
        other => Err(format!("unknown FAR digit '{other}'")),
    }
}

#[test]
fn s3m_written_and_read_back_notation() -> Result<(), String> {
    let unplayed = |letter: u8| UNPLAYED_LETTER_BASE + (letter - b'@');
    let mut instruments = Vec::with_capacity(12);
    for _ in 0..12 {
        instruments.push(s3m_instrument_of("", &[0.0, 0.5], false, 8_363.0)?);
    }
    let song = s3m_song_of(S3mSong {
        patterns: vec![pattern_of(
            64,
            2,
            &[
                (
                    0,
                    0,
                    s3m_note(4, 0),
                    1,
                    s3m_volume_of(64),
                    Effect::VolumeSlideWithFine.as_u8(),
                    0x0f,
                ),
                (1, 0, KEY_OFF_NOTE, 0, 0, Effect::ExtendedSt3.as_u8(), 0xb1),
                (2, 1, 0, 0, s3m_volume_of(9), Effect::SetTempo.as_u8(), 0x7d),
                (
                    3,
                    1,
                    s3m_note(5, 11),
                    12,
                    0,
                    Effect::PortaDownWithFine.as_u8(),
                    0xf2,
                ),
                (5, 0, 0, 0, 0, Effect::ParameterOnly.as_u8(), 0x0a),
                (6, 0, 0, 0, 0, unplayed(b'M'), 0x0a),
                (7, 1, 0, 0, 0, unplayed(b'Z'), 0x10),
            ],
        )?],
        orders: vec![0],
        instruments,
        pans: vec![51.0, 204.0],
        speed: 6,
        tempo: 125.0,
    })?;
    let expected_warning = ParseWarning::EffectNotPlayed {
        what: PatternPart(0),
        cells: PatternCellCount::new(2).map_err(|e| e.to_string())?,
    };
    let bytes = write_s3m_with_warnings(&song, &[expected_warning])?;
    let (opened, words) = open_song_and_words(&bytes)?;
    let shown = |row: usize, ch: usize| cell_text_full(opened.module(), &words, row, ch);

    assert_eq!(shown(0, 0)?, "C-4 01 64 D0F");
    assert_eq!(shown(1, 0)?, "^^.       SB1");
    assert_eq!(shown(2, 1)?, "       09 T7D");
    assert_eq!(shown(3, 1)?, "B-5 12    EF2");
    assert_eq!(shown(4, 0)?, "");
    assert_eq!(
        shown(5, 0)?,
        "          .0A",
        "a parameter stored without a command, as Scream Tracker 3 shows it"
    );
    assert_eq!(
        shown(6, 0)?,
        "          M0A",
        "a letter left unplayed shows as itself"
    );
    assert_eq!(shown(7, 1)?, "          Z10");
    Ok(())
}

#[test]
fn s3m_every_letter_shows_as_itself_with_hex_parameter() -> Result<(), String> {
    let s3m = format_cell_words(ModuleFormat::S3m);
    for letter in S3M_LETTERS {
        let effect = s3m_command_of_letter(letter)
            .ok_or_else(|| format!("missing S3M command for '{letter}'"))?;
        assert_eq!(
            word_of_effect(&s3m, effect.as_u8(), 0x1f),
            format!("{letter}1F")
        );
    }
    Ok(())
}

#[test]
fn s3m_instruments_decimal_and_letters_past_99() -> Result<(), String> {
    let s3m = format_cell_words(ModuleFormat::S3m);
    let actual: Vec<&str> = [1_u8, 9, 10, 99, 100, 109, 110, 255]
        .into_iter()
        .map(|b| word_of_instrument(&s3m, b))
        .collect();
    assert_eq!(actual, ["01", "09", "10", "99", "A0", "A9", "B0", "P5"]);
    Ok(())
}

#[test]
fn s3m_words_keep_widths_dots_and_uniqueness() -> Result<(), String> {
    let s3m = format_cell_words(ModuleFormat::S3m);
    for byte in 0_u8..=120 {
        let word = word_of_note(&s3m, byte);
        assert_eq!(word.len(), 3, "note {byte}");
        assert_eq!(is_quiet(word), byte == 0, "note {byte}");
    }
    let mut inst_set = HashSet::with_capacity(255);
    for byte in 1_u8..=255 {
        let word = word_of_instrument(&s3m, byte);
        assert_eq!(word.len(), 2, "instrument {byte}");
        assert!(!is_quiet(word), "instrument {byte}");
        inst_set.insert(word);
    }
    assert_eq!(inst_set.len(), 255, "no two instruments read alike");

    for byte in 0_u8..=255 {
        let word = word_of_volume(&s3m, byte);
        assert_eq!(word.len(), 2, "volume {byte}");
        assert_eq!(is_quiet(word), byte == 0, "volume {byte}");
    }
    let mut held_count = 0_usize;
    let mut held_words = HashSet::new();
    for byte in 0_u8..=255 {
        if byte == 0 || (0x10..=0x50).contains(&byte) || (PAN64_FIRST..=PAN64_LAST).contains(&byte)
        {
            held_count += 1;
            held_words.insert(word_of_volume(&s3m, byte));
        }
    }
    assert_eq!(held_words.len(), held_count);

    for effect in 0_u8..=Effect::FarFineTempo.as_u8() {
        for parameter in 0_u8..=255 {
            let word = word_of_effect(&s3m, effect, parameter);
            assert_eq!(word.chars().count(), 3, "effect {effect}, {parameter}");
            assert_eq!(
                is_quiet(word),
                effect == 0 && parameter == 0,
                "effect {effect}, {parameter}"
            );
        }
    }
    Ok(())
}

#[test]
fn xm_notation_widths_dots_hex_and_every_format_covered() -> Result<(), String> {
    let xm = format_cell_words(ModuleFormat::Xm);
    let digits: Vec<char> = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ".chars().collect();
    for byte in 0_u8..=120 {
        let word = word_of_note(&xm, byte);
        assert_eq!(word.len(), 3, "note {byte}");
        assert_eq!(is_quiet(word), byte == 0, "note {byte}");
    }
    let xm_notes: HashSet<&str> = (1_u8..=97).map(|b| word_of_note(&xm, b)).collect();
    assert_eq!(xm_notes.len(), 97, "no two XM notes read alike");

    for byte in 0_u8..=255 {
        assert_eq!(word_of_instrument(&xm, byte), hex2(byte));
        let vol = word_of_volume(&xm, byte);
        assert_eq!(vol.len(), 2, "volume {byte}");
        assert_eq!(is_quiet(vol), byte == 0, "volume {byte}");
    }
    for effect in 0_u8..=35 {
        let ch = digits
            .get(usize::from(effect))
            .copied()
            .ok_or_else(|| format!("missing digit for {effect}"))?;
        for parameter in 0_u8..=255 {
            let want = if effect == 0 && parameter == 0 {
                String::from("...")
            } else {
                format!("{ch}{}", hex2(parameter))
            };
            assert_eq!(
                word_of_effect(&xm, effect, parameter),
                want,
                "effect {effect}, {parameter}"
            );
        }
    }

    let mut actual_formats: Vec<&str> = MODULE_FORMATS.iter().map(|f| f.short_name()).collect();
    actual_formats.sort_unstable();
    let mut expected_formats = ["xm", "s3m", "mtm", "stm", "ult", "669", "far", "mod", "it"];
    expected_formats.sort_unstable();
    assert_eq!(actual_formats, expected_formats);
    Ok(())
}

#[test]
fn mtm_written_and_read_back_notation() -> Result<(), String> {
    let mut instruments = Vec::with_capacity(12);
    for _ in 0..12 {
        instruments.push(mtm_instrument_of("", &[0.0, 0.5, 0.0, -0.5], false, 0)?);
    }
    let module = mtm_song_of(MtmSong {
        patterns: vec![pattern_of(
            64,
            2,
            &[
                (
                    0,
                    0,
                    s3m_note(4, 0),
                    1,
                    0,
                    Effect::VolumeSlideWithFine.as_u8(),
                    0x0f,
                ),
                (1, 0, s3m_note(5, 7), 12, 0, Effect::Extended.as_u8(), 0x8c),
                (2, 1, 0, 0, 0, Effect::SpeedTempo.as_u8(), 0x7d),
                (3, 1, s3m_note(4, 4), 2, 0, Effect::RetrigOnce.as_u8(), 0x93),
            ],
        )?],
        orders: vec![0],
        instruments,
        pans: vec![3, 12],
    })?;
    let bytes = write_mtm(&module)?;
    let (opened, words) = open_song_and_words(&bytes)?;
    let shown = |row: usize, ch: usize| cell_text_full(opened.module(), &words, row, ch);

    assert_eq!(shown(0, 0)?, "C-4 01    A0F");
    assert_eq!(shown(1, 0)?, "G-5 0C    E8C");
    assert_eq!(shown(2, 1)?, "          F7D");
    assert_eq!(shown(3, 1)?, "E-4 02    E93");
    Ok(())
}

#[test]
fn stm_written_and_read_back_notation() -> Result<(), String> {
    let mut instruments = Vec::with_capacity(31);
    for _ in 0..31 {
        instruments.push(stm_instrument_of(
            "",
            &[0.0, 0.5, 0.0, -0.5],
            false,
            8_363.0,
        )?);
    }
    let module = stm_song_of(StmSong {
        patterns: vec![pattern_of(
            64,
            4,
            &[
                (
                    0,
                    0,
                    stm_note(2, 0),
                    1,
                    s3m_volume_of(64),
                    Effect::TempoByte.as_u8(),
                    0x60,
                ),
                (1, 0, KEY_OFF_NOTE, 0, 0, 0, 0),
                (
                    2,
                    1,
                    0,
                    0,
                    s3m_volume_of(9),
                    Effect::JumpAtPatternEnd.as_u8(),
                    0x02,
                ),
                (
                    3,
                    1,
                    stm_note(5, 11),
                    31,
                    0,
                    Effect::ArpeggioByNote.as_u8(),
                    0x37,
                ),
            ],
        )?],
        orders: vec![0],
        instruments,
        tempo: 0x60,
        global_volume: 64,
    })?;
    let bytes = write_stm(&module)?;
    let (opened, words) = open_song_and_words(&bytes)?;
    let shown = |row: usize, ch: usize| cell_text_full(opened.module(), &words, row, ch);

    assert_eq!(shown(0, 0)?, "C-2 01 64 A60");
    assert_eq!(shown(1, 0)?, "^^.");
    assert_eq!(shown(2, 1)?, "       09 B02");
    assert_eq!(shown(3, 1)?, "B-5 31    J37");
    Ok(())
}

#[test]
fn ult_written_and_read_back_notation() -> Result<(), String> {
    let module = ult_song_of(UltSong {
        patterns: vec![pattern_of(
            64,
            2,
            &[
                (
                    0,
                    0,
                    s3m_note(4, 0),
                    1,
                    0,
                    Effect::SetVolumeOf256.as_u8(),
                    0x80,
                ),
                (
                    1,
                    0,
                    0,
                    0,
                    s3m_volume_of(32),
                    Effect::PortaUpWithFine.as_u8(),
                    0x08,
                ),
                (
                    2,
                    1,
                    s3m_note(5, 0),
                    2,
                    0,
                    Effect::RetrigFromNote.as_u8(),
                    0x03,
                ),
                (
                    3,
                    1,
                    0,
                    0,
                    0,
                    Effect::VibratoLeadingVolumeSlide.as_u8(),
                    0x20,
                ),
                (4, 0, 0, 0, 0, Effect::ExitLoop.as_u8(), 0x00),
                (5, 0, 0, 0, 0, Effect::ExtendedSt3.as_u8(), 0x9f),
                (
                    6,
                    1,
                    0,
                    0,
                    PAN64_FIRST + 17,
                    Effect::ExtendedSt3.as_u8(),
                    0x64,
                ),
                (
                    7,
                    1,
                    s3m_note(4, 7),
                    1,
                    0,
                    Effect::ReverseSampleOffset.as_u8(),
                    0x02,
                ),
            ],
        )?],
        orders: vec![0],
        instruments: vec![
            ult_instrument_of(
                "",
                &[0.0, 0.5, 0.0, -0.5],
                lighttracker_engine::LoopKind::None,
                8_363.0,
            )?,
            ult_instrument_of(
                "",
                &[0.0, 0.5],
                lighttracker_engine::LoopKind::None,
                8_363.0,
            )?,
        ],
        pans: vec![3, 12],
    })?;
    let bytes = write_ult(&module)?;
    let (opened, words) = open_song_and_words(&bytes)?;
    let shown = |row: usize, ch: usize| cell_text_full(opened.module(), &words, row, ch);

    assert_eq!(shown(0, 0)?, "C-4 01    C80");
    assert_eq!(shown(1, 0)?, "       30 108");
    assert_eq!(shown(2, 1)?, "C-5 02    E93");
    assert_eq!(shown(3, 1)?, "          A20");
    assert_eq!(shown(4, 0)?, "          50C");
    assert_eq!(shown(5, 0)?, "          502");
    assert_eq!(shown(6, 1)?, "       v1 E84");
    assert_eq!(shown(7, 1)?, "G-4 01    902");
    Ok(())
}

#[test]
fn mtm_stm_ult_every_command_letter_with_hex_parameter() -> Result<(), String> {
    let mtm = format_cell_words(ModuleFormat::Mtm);
    let mtm_shown: [(Effect, char); 18] = [
        (Effect::Arpeggio, '0'),
        (Effect::PortaUpWithFine, '1'),
        (Effect::PortaDownWithFine, '2'),
        (Effect::TonePorta, '3'),
        (Effect::VibratoHalfDepth, '4'),
        (Effect::TonePortaVolumeSlideFromFirstTick, '5'),
        (Effect::VibratoHalfDepthVolumeSlide, '6'),
        (Effect::Tremolo, '7'),
        (Effect::SampleOffset, '9'),
        (Effect::VolumeSlideWithFine, 'A'),
        (Effect::Jump, 'B'),
        (Effect::SetVolume, 'C'),
        (Effect::PatternBreak, 'D'),
        (Effect::Extended, 'E'),
        (Effect::RetrigOnce, 'E'),
        (Effect::DelayAsRetrig, 'E'),
        (Effect::SpeedTempo, 'F'),
        (Effect::SpeedTempoResetting, 'F'),
    ];
    for (command, letter) in mtm_shown {
        assert_eq!(
            word_of_effect(&mtm, command.as_u8(), 0x1f),
            format!("{letter}1F"),
            "MTM command {command:?}"
        );
    }

    let stm = format_cell_words(ModuleFormat::Stm);
    for letter in STM_LETTERS {
        let cmd = stm_command_of_letter(letter)
            .ok_or_else(|| format!("missing STM command for '{letter}'"))?;
        assert_eq!(
            word_of_effect(&stm, cmd.as_u8(), 0x1f),
            format!("{letter}1F"),
            "STM {letter}"
        );
    }

    let ult = format_cell_words(ModuleFormat::Ult);
    let ult_shown: [(Effect, u8, &str); 22] = [
        (Effect::Arpeggio, 0x1f, "01F"),
        (Effect::PortaUpWithFine, 0x1f, "11F"),
        (Effect::PortaDownWithFine, 0x1f, "21F"),
        (Effect::TonePorta, 0x1f, "31F"),
        (Effect::VibratoLeading, 0x1f, "41F"),
        (Effect::ExitLoop, 0x00, "50C"),
        (Effect::ExtendedSt3, 0x9f, "502"),
        (Effect::TremoloAcrossNotes, 0x1f, "71F"),
        (Effect::SampleOffsetBy1024, 0x1f, "91F"),
        (Effect::SampleOffset, 0x1f, "91F"),
        (Effect::ReverseSampleOffset, 0x1f, "91F"),
        (Effect::VolumeSlideWithFine, 0x1f, "A1F"),
        (Effect::VibratoLeadingVolumeSlide, 0x1f, "A1F"),
        (Effect::SetPan, 0x1f, "B1F"),
        (Effect::SetVolumeOf256, 0x1f, "C1F"),
        (Effect::PatternBreak, 0x1f, "D1F"),
        (Effect::ExtendedSt3, 0x65, "E85"),
        (Effect::RetrigFromNote, 0x05, "E95"),
        (Effect::ExtendedSt3, 0xc3, "EC3"),
        (Effect::Extended, 0xc0, "EC0"),
        (Effect::SetSpeed, 0x1f, "F1F"),
        (Effect::SetTempo, 0x7d, "F7D"),
    ];
    for (command, parameter, text) in ult_shown {
        assert_eq!(
            word_of_effect(&ult, command.as_u8(), parameter),
            text,
            "ULT command {command:?}"
        );
    }
    Ok(())
}

#[test]
fn mtm_stm_ult_widths_dots_and_uniqueness() -> Result<(), String> {
    for format in [ModuleFormat::Mtm, ModuleFormat::Stm, ModuleFormat::Ult] {
        let notation = format_cell_words(format);
        for byte in 0_u8..=120 {
            let word = word_of_note(&notation, byte);
            assert_eq!(word.len(), 3, "{format:?} note {byte}");
            assert_eq!(is_quiet(word), byte == 0, "{format:?} note {byte}");
        }
        let mut inst_set = HashSet::with_capacity(255);
        for byte in 1_u8..=255 {
            let word = word_of_instrument(&notation, byte);
            assert_eq!(word.len(), 2, "{format:?} instrument {byte}");
            assert!(!is_quiet(word), "{format:?} instrument {byte}");
            inst_set.insert(word);
        }
        assert_eq!(
            inst_set.len(),
            255,
            "{format:?}: no two instruments read alike"
        );
        for byte in 0_u8..=255 {
            let word = word_of_volume(&notation, byte);
            assert_eq!(word.len(), 2, "{format:?} volume {byte}");
            assert_eq!(is_quiet(word), byte == 0, "{format:?} volume {byte}");
        }
        for effect in 0_u8..=Effect::FarFineTempo.as_u8() {
            for parameter in 0_u8..=255 {
                let word = word_of_effect(&notation, effect, parameter);
                assert_eq!(
                    word.chars().count(),
                    3,
                    "{format:?} effect {effect}, {parameter}"
                );
                assert_eq!(
                    is_quiet(word),
                    effect == 0 && parameter == 0,
                    "{format:?} effect {effect}, {parameter}"
                );
            }
        }
    }

    let mtm_notes: Vec<u8> = (26_u8..89).collect();
    let mut stm_notes: Vec<u8> = (25_u8..97).collect();
    stm_notes.push(KEY_OFF_NOTE);
    let ult_notes: Vec<u8> = (25_u8..85).collect();

    for (format, notes) in [
        (ModuleFormat::Mtm, mtm_notes.as_slice()),
        (ModuleFormat::Stm, stm_notes.as_slice()),
        (ModuleFormat::Ult, ult_notes.as_slice()),
    ] {
        let notation = format_cell_words(format);
        let unique: HashSet<&str> = notes.iter().map(|&b| word_of_note(&notation, b)).collect();
        assert_eq!(
            unique.len(),
            notes.len(),
            "{format:?}: no two notes read alike"
        );
    }
    Ok(())
}

#[test]
fn mod_written_and_read_back_notation() -> Result<(), String> {
    let empty_sample = Sample::new(SampleParts {
        name: Box::from(""),
        data: Box::new([]),
        right_data: None,
        opl: None,
        loop_: SampleLoop::None,
        volume: SampleVolume::new(0.0).map_err(|e| e.to_string())?,
        panning: None,
        tuning: Tuning::Relative {
            relative_note: 0,
            finetune: 0,
        },
    })
    .map_err(|e| e.to_string())?;
    let empty = instrument_of_sample("", empty_sample);

    let mut instruments = Vec::with_capacity(31);
    instruments.push(mod_instrument_of("", &[0.0, 0.5, 0.0, -0.5], false, 0)?);
    for _ in 0..30 {
        instruments.push(empty.clone());
    }

    let module = mod_song_of(ModSong {
        patterns: vec![pattern_of(
            64,
            4,
            &[
                (0, 0, s3m_note(4, 0), 1, 0, Effect::VolSlide.as_u8(), 0x0f),
                (1, 1, 0, 0, 0, Effect::Extended.as_u8(), 0x5b),
                (
                    2,
                    2,
                    s3m_note(5, 11),
                    31,
                    0,
                    Effect::SpeedTempo.as_u8(),
                    0x7d,
                ),
                (3, 3, s3m_note(4, 7), 0, 0, Effect::TonePorta.as_u8(), 0x00),
                (4, 0, 0, 0, 0, Effect::Extended.as_u8(), 0x93),
            ],
        )?],
        orders: vec![0],
        instruments,
    })?;
    let bytes = write_mod(&module)?;
    let (opened, words) = open_song_and_words(&bytes)?;
    let shown = |row: usize, ch: usize| cell_text_full(opened.module(), &words, row, ch);

    assert_eq!(shown(0, 0)?, "C-2 01    A0F");
    assert_eq!(shown(1, 1)?, "          E53");
    assert_eq!(shown(2, 2)?, "B-3 1F    F7D");
    assert_eq!(shown(3, 3)?, "G-2       300");
    assert_eq!(shown(4, 0)?, "          E93");
    Ok(())
}

#[test]
fn mod_notation_widths_dots_uniqueness_and_e5x_finetune_flip() -> Result<(), String> {
    let protracker = format_cell_words(ModuleFormat::Mod);
    let mod_notes: HashSet<&str> = (25_u8..97).map(|b| word_of_note(&protracker, b)).collect();
    assert_eq!(mod_notes.len(), 72, "no two notes read alike");

    for byte in 0_u8..=120 {
        let word = word_of_note(&protracker, byte);
        assert_eq!(word.len(), 3, "note {byte}");
        assert_eq!(is_quiet(word), byte == 0, "note {byte}");
    }
    let mut inst_set = HashSet::with_capacity(31);
    for byte in 1_u8..32 {
        let word = word_of_instrument(&protracker, byte);
        assert_eq!(word.len(), 2, "instrument {byte}");
        assert!(!is_quiet(word), "instrument {byte}");
        inst_set.insert(word);
    }
    assert_eq!(inst_set.len(), 31, "no two samples read alike");

    for effect in 0_u8..=Effect::FarFineTempo.as_u8() {
        for parameter in 0_u8..=255 {
            let word = word_of_effect(&protracker, effect, parameter);
            assert_eq!(word.chars().count(), 3, "effect {effect}, {parameter}");
            assert_eq!(
                is_quiet(word),
                effect == 0 && parameter == 0,
                "effect {effect}, {parameter}"
            );
        }
    }

    for sub in [
        0x0_u8, 0x1, 0x2, 0x3, 0x4, 0x5, 0x6, 0x7, 0x9, 0xa, 0xb, 0xc, 0xd, 0xe,
    ] {
        for value in 0_u8..16 {
            let stored = (sub << 4) | if sub == 0x5 { value ^ 8 } else { value };
            assert_eq!(
                word_of_effect(&protracker, Effect::Extended.as_u8(), (sub << 4) | value),
                format!("E{}", hex2(stored)),
                "E{sub:x}{value:x}"
            );
        }
    }
    Ok(())
}

#[test]
fn six69_written_and_read_back_notation() -> Result<(), String> {
    let bytes = lay_out_six69(&Six69File {
        magic: Six69Magic::Unis,
        title: String::new(),
        samples: vec![Six69Sample {
            name: String::new(),
            frames: vec![128, 255, 128, 0],
            loop_start: 0,
            loop_end: 4,
        }],
        patterns: vec![Six69Pattern {
            cells: vec![
                six69_note_cell(0, 0, 24, 1, 15, six69_command('A', 2)),
                six69_volume_cell(1, 1, 8, 0xff),
                six69_command_cell(2, 2, six69_command('I', 5)),
                six69_note_cell(3, 3, 63, 12, 0, six69_command('H', 0)),
            ],
            speed: 4,
            break_row: 63,
        }],
        orders: vec![0],
        restart: 0,
    });
    let (opened, words) = open_song_and_words(&bytes)?;
    let shown = |row: usize, ch: usize| cell_text_full(opened.module(), &words, row, ch);

    assert_eq!(shown(0, 0)?, "C-2 01 15 A02");
    assert_eq!(shown(0, 1)?, "          F04");
    assert_eq!(shown(1, 1)?, "       08");
    assert_eq!(shown(2, 2)?, "          I05");
    assert_eq!(shown(3, 3)?, "D#5 12 00 H00");
    Ok(())
}

#[test]
fn far_written_and_read_back_notation() -> Result<(), String> {
    let bytes = lay_out_far(&FarFile {
        title: String::new(),
        speed: 4,
        pans: Vec::new(),
        channels_on: Vec::new(),
        patterns: vec![FarPattern {
            rows: 4,
            cells: vec![
                far_note_cell(0, 0, 25, 1, 16, far_effect('1', 3)),
                far_effect_cell(1, 1, 0, far_effect('3', 15)),
                far_effect_cell(2, 2, 5, far_effect('A', 6)),
                far_note_cell(3, 3, 72, 9, 1, far_effect('B', 7)),
            ],
            break_row: 0,
        }],
        orders: vec![0],
        restart: 0,
        samples: vec![Some(FarSample {
            name: String::new(),
            frames: FarFrames::I8(vec![0, 127, 0, -128]),
            volume: 16,
            loop_: None,
        })],
    });
    let (opened, words) = open_song_and_words(&bytes)?;
    let shown = |row: usize, ch: usize| cell_text_full(opened.module(), &words, row, ch);

    assert_eq!(shown(0, 0)?, "C-2 01 15 103");
    assert_eq!(shown(1, 1)?, "          30F");
    assert_eq!(
        shown(2, 2)?,
        "       A6",
        "the volume a slide to volume sets, 4 * 6 + 4, which no level holds"
    );
    assert_eq!(shown(3, 3)?, "B-5 09 00 B07");
    Ok(())
}

#[test]
fn six69_and_far_every_command_shows_with_hex_parameter() -> Result<(), String> {
    let six69 = format_cell_words(ModuleFormat::Six69);
    for letter in SIX69_LETTERS {
        let (effect, param) = six69_command_of_byte(six69_command(letter, 0x0b));
        assert_eq!(
            word_of_effect(&six69, effect.as_u8(), param),
            format!("{letter}0B")
        );
    }

    let far = format_cell_words(ModuleFormat::Far);
    for digit in FAR_DIGITS {
        let (effect, param) = far_command_of_digit(digit, 0x0b)?;
        assert_eq!(
            word_of_effect(&far, effect.as_u8(), param),
            format!("{digit}0B")
        );
    }
    Ok(())
}

#[test]
fn six69_and_far_widths_dots_and_uniqueness() -> Result<(), String> {
    let six69 = format_cell_words(ModuleFormat::Six69);
    let far = format_cell_words(ModuleFormat::Far);

    for notation in [&six69, &far] {
        for byte in 0_u8..=120 {
            let word = word_of_note(notation, byte);
            assert_eq!(word.len(), 3, "note {byte}");
            assert_eq!(is_quiet(word), byte == 0, "note {byte}");
        }
        for byte in 0_u8..=255 {
            let word = word_of_volume(notation, byte);
            assert_eq!(word.len(), 2, "volume {byte}");
            assert_eq!(is_quiet(word), byte == 0, "volume {byte}");
        }
        for effect in 0_u8..=255 {
            for parameter in [0_u8, 1, 0x0f, 0x80, 0xff] {
                let word = word_of_effect(notation, effect, parameter);
                assert_eq!(word.chars().count(), 3, "effect {effect}, {parameter}");
                assert_eq!(
                    is_quiet(word),
                    effect == 0 && parameter == 0,
                    "effect {effect}, {parameter}"
                );
            }
        }
    }

    let six69_notes: HashSet<&str> = (25_u8..89).map(|b| word_of_note(&six69, b)).collect();
    assert_eq!(six69_notes.len(), 64);
    let far_notes: HashSet<&str> = (25_u8..97).map(|b| word_of_note(&far, b)).collect();
    assert_eq!(far_notes.len(), 72);

    let mut six69_vol_words = HashSet::with_capacity(17);
    six69_vol_words.insert(word_of_volume(&six69, 0));
    for level in 0_u8..16 {
        six69_vol_words.insert(word_of_volume(&six69, 0x10 + six69_volume_of(level)));
    }
    assert_eq!(six69_vol_words.len(), 17);

    let mut far_vol_bytes = HashSet::new();
    for level in 0_u8..16 {
        far_vol_bytes.insert(0x10 + far_volume_of(level + 1));
    }
    for x in 0_u8..16 {
        far_vol_bytes.insert(0x10 + far_slide_to_volume_of(x));
    }
    let mut far_vol_words = HashSet::with_capacity(far_vol_bytes.len() + 1);
    far_vol_words.insert(word_of_volume(&far, 0));
    for byte in &far_vol_bytes {
        far_vol_words.insert(word_of_volume(&far, *byte));
    }
    assert_eq!(far_vol_words.len(), far_vol_bytes.len() + 1);

    let mut six69_words = HashSet::with_capacity(8 * 16);
    for letter in SIX69_LETTERS {
        for x in 0_u8..16 {
            let (effect, param) = six69_command_of_byte(six69_command(letter, x));
            six69_words.insert(word_of_effect(&six69, effect.as_u8(), param));
        }
    }
    assert_eq!(six69_words.len(), 8 * 16);

    let mut far_words = HashSet::with_capacity(FAR_DIGITS.len() * 16);
    for digit in FAR_DIGITS {
        for x in 0_u8..16 {
            let (effect, param) = far_command_of_digit(digit, x)?;
            far_words.insert(word_of_effect(&far, effect.as_u8(), param));
        }
    }
    assert_eq!(far_words.len(), FAR_DIGITS.len() * 16);
    Ok(())
}

#[test]
fn it_written_and_read_back_notation() -> Result<(), String> {
    let bytes = write_it(&ItSong {
        speed: 6,
        tempo: 125,
        orders: vec![0, 255],
        patterns: vec![ItPattern {
            rows: 5,
            cells: vec![
                vec![Some(ItCell {
                    note: Some(60),
                    instrument: Some(1),
                    volume: Some(64),
                    command: Some(('A', 0x06)),
                })],
                vec![Some(ItCell {
                    note: Some(255),
                    volume: Some(128 + 32),
                    ..ItCell::default()
                })],
                vec![Some(ItCell {
                    note: Some(254),
                    ..ItCell::default()
                })],
                vec![Some(ItCell {
                    note: Some(130),
                    ..ItCell::default()
                })],
                vec![Some(ItCell {
                    note: Some(60),
                    ..ItCell::default()
                })],
            ],
        }],
        samples: vec![ItSample {
            frames: vec![0.0, 0.5, 0.0, -0.5],
            bits: ItBits::Eight,
            c5_speed: 8_363,
            volume: 64,
            ..ItSample::default()
        }],
        ..ItSong::default()
    });
    let (opened, words) = open_song_and_words(&bytes)?;
    let shown = |row: usize, ch: usize| cell_text_full(opened.module(), &words, row, ch);

    assert_eq!(shown(0, 0)?, "C-5 01 v64 A06");
    assert_eq!(shown(1, 0)?, "===    p32");
    assert_eq!(shown(2, 0)?, "^^^");
    assert_eq!(shown(3, 0)?, "~~~");
    assert_eq!(shown(4, 0)?, "C-5");

    let it = format_cell_words(ModuleFormat::It);
    for byte in 0_u8..=255 {
        assert_eq!(word_of_note(&it, byte).len(), 3, "IT note {byte}");
        assert_eq!(word_of_volume(&it, byte).len(), 3, "IT volume {byte}");
    }
    Ok(())
}

#[test]
fn dot_formatting_law_holds_iff_bytes_are_zero() -> Result<(), String> {
    for format in MODULE_FORMATS {
        let table = format_cell_words(format);
        for byte in 0_u8..=255 {
            assert_eq!(
                is_quiet(word_of_note(&table, byte)),
                byte == 0,
                "{format:?} note({byte})"
            );
            assert_eq!(
                is_quiet(word_of_volume(&table, byte)),
                byte == 0,
                "{format:?} volume({byte})"
            );
            assert!(
                !is_quiet(word_of_instrument(&table, byte)),
                "{format:?} instrument({byte})"
            );
            for parameter in 0_u8..=255 {
                assert_eq!(
                    is_quiet(word_of_effect(&table, byte, parameter)),
                    byte == 0 && parameter == 0,
                    "{format:?} effect({byte}, {parameter})"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn xm_notes_volumes_and_effects_follow_fasttracker_notation() -> Result<(), String> {
    const SEMITONES: [&str; 12] = [
        "C-", "C#", "D-", "D#", "E-", "F-", "F#", "G-", "G#", "A-", "A#", "B-",
    ];
    let xm = format_cell_words(ModuleFormat::Xm);

    for byte in 0_u8..=255 {
        let expected_note = match byte {
            0 => String::from("..."),
            97 => String::from("==."),
            other => {
                let zero = other - 1;
                let semi = SEMITONES
                    .get(usize::from(zero % 12))
                    .copied()
                    .ok_or_else(|| format!("missing semitone for byte {byte}"))?;
                format!("{semi}{}", zero / 12)
            }
        };
        assert_eq!(word_of_note(&xm, byte), expected_note, "note({byte})");

        let expected_volume = if byte == 0 {
            String::from("..")
        } else if byte < 0x60 {
            hex2(byte)
        } else {
            let prefix = match byte & 0xf0 {
                0x60 => '-',
                0x70 => '+',
                0x80 => 'd',
                0x90 => 'u',
                0xa0 => 's',
                0xb0 => 'v',
                0xc0 => 'p',
                0xd0 => 'l',
                0xe0 => 'r',
                0xf0 => 'm',
                _ => {
                    return Err(format!(
                        "unexpected volume high nibble for byte {byte:#04x}"
                    ));
                }
            };
            format!("{prefix}{:X}", byte & 0x0f)
        };
        assert_eq!(word_of_volume(&xm, byte), expected_volume, "volume({byte})");
    }

    assert_eq!(word_of_note(&xm, 0), "...");
    assert_eq!(word_of_note(&xm, 1), "C-0");
    assert_eq!(word_of_note(&xm, 49), "C-4");
    assert_eq!(word_of_note(&xm, 96), "B-7");
    assert_eq!(word_of_note(&xm, 97), "==.");
    assert_eq!(word_of_volume(&xm, 0x40), "40");
    assert_eq!(word_of_volume(&xm, 0x6a), "-A");
    assert_eq!(word_of_volume(&xm, 0xf3), "m3");
    assert_eq!(word_of_effect(&xm, 0x0f, 0x06), "F06");
    assert_eq!(word_of_effect(&xm, 16, 0x40), "G40");
    assert_eq!(word_of_effect(&xm, 35, 0), "Z00");
    Ok(())
}
