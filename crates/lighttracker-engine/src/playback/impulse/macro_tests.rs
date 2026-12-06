use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::formats::it::parse_it;
use crate::model::diagnostics::{ParseWarning, PatternCellCount, PatternPart};
use crate::model::impulse::{FilterMacro, ImpulseMacros};
use crate::playback::impulse::crafted::{
    C5, Cell, command, configuration, embedded, play, song, ticks, voice, with_bytes,
};

const EMBEDDED_CONFIGURATION: u16 = 0x80;
const EDIT_HISTORY: u16 = 0x02;
const CONFIGURATION: u16 = 0x08;

fn impulse_trackers() -> Vec<u8> {
    let resonances: Vec<String> = (0..16)
        .map(|step| format!("F0F001{:02X}", step * 8))
        .collect();
    let fixed: Vec<(usize, &str)> = resonances.iter().map(String::as_str).enumerate().collect();
    configuration(&[(0, "F0F000z")], &fixed)
}

fn read(bytes: &[u8]) -> Result<(ImpulseMacros, Vec<ParseWarning>), String> {
    let (module, warnings) = parse_it(bytes)
        .map_err(|err| format!("{err:?}"))?
        .into_parts();
    let macros = module
        .impulse()
        .map(|impulse| impulse.song().macros)
        .ok_or("no Impulse Tracker parts")?;
    Ok((macros, warnings.into_vec()))
}

fn rows() -> Vec<Vec<Cell>> {
    vec![vec![play(C5).with(b'Z', 0x20)], vec![command(b'Z', 0x84)]]
}

#[test]
fn an_embedded_configuration_of_impulse_trackers_defaults_reads_as_them() -> Result<(), String> {
    let bytes = embedded(
        song(0, 1, rows()),
        &impulse_trackers(),
        EMBEDDED_CONFIGURATION,
        0,
    );
    assert_eq!(read(&bytes)?, (ImpulseMacros::default(), Vec::new()));
    let unflagged = embedded(song(0, 1, rows()), &configuration(&[], &[]), 0, 0);
    assert_eq!(read(&unflagged)?.0, ImpulseMacros::default());
    let flagged = embedded(
        song(0, 1, rows()),
        &configuration(&[], &[]),
        0,
        CONFIGURATION,
    );
    assert_eq!(
        read(&flagged)?.0,
        ImpulseMacros::NONE,
        "an empty configuration sets nothing"
    );
    Ok(())
}

#[test]
fn a_files_own_macros_set_the_cutoff_and_resonance_its_zxx_plays() -> Result<(), String> {
    let own = configuration(
        &[(0, "F0F001z"), (1, "F0 F0 00 z")],
        &[(0, "F0F00020"), (1, "F0F00110")],
    );
    let (macros, warnings) = read(&embedded(
        song(0, 1, rows()),
        &own,
        EMBEDDED_CONFIGURATION,
        0,
    ))?;
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(
        (
            macros.parametered.first(),
            macros.parametered.get(1),
            macros.parametered.get(2)
        ),
        (
            Some(&Some(FilterMacro::Resonance(None))),
            Some(&Some(FilterMacro::Cutoff(None))),
            Some(&None)
        )
    );
    assert_eq!(
        (
            macros.fixed.first(),
            macros.fixed.get(1),
            macros.fixed.get(2)
        ),
        (
            Some(&Some(FilterMacro::Cutoff(Some(0x20)))),
            Some(&Some(FilterMacro::Resonance(Some(0x10)))),
            Some(&None)
        )
    );
    let rows = vec![
        vec![play(C5).with(b'Z', 0x20)],
        vec![command(b'Z', 0x80)],
        vec![command(b'S', 0xf1)],
        vec![command(b'Z', 0x10)],
        vec![command(b'Z', 0x81)],
    ];
    let bytes = embedded(song(0, 1, rows), &own, EMBEDDED_CONFIGURATION, 0);
    let settings = ticks(&bytes, 5, |state| {
        voice(state, 0).map(|v| (v.cutoff, v.resonance))
    })?;
    assert_eq!(
        settings,
        [(127, 32), (32, 32), (32, 32), (16, 32), (16, 16)]
    );
    Ok(())
}

#[test]
fn a_macro_the_replayer_does_not_play_is_warned_where_a_zxx_may_reach_it() -> Result<(), String> {
    let own = configuration(&[(0, "F0F000z"), (2, "F0F002z")], &[(0x10, "Bc z")]);
    let rows = vec![
        vec![command(b'Z', 0x10), command(b'S', 0xf2)],
        vec![command(b'Z', 0x90), command(b'Z', 0x10)],
        vec![command(b'Z', 0x91)],
    ];
    let bytes = embedded(song(0, 1, rows.clone()), &own, EMBEDDED_CONFIGURATION, 0);
    let (_, warnings) = read(&bytes)?;
    let cells = PatternCellCount::new(2).map_err(|err| format!("{err:?}"))?;
    assert_eq!(
        warnings,
        [ParseWarning::EffectNotPlayed {
            what: PatternPart(0),
            cells
        }]
    );
    let (_, defaults) = read(&song(0, 1, rows))?;
    assert!(defaults.is_empty(), "{defaults:?}");
    Ok(())
}

#[test]
fn a_configuration_is_read_past_an_edit_history_and_passed_over_when_the_file_ends_first()
-> Result<(), String> {
    let own = configuration(&[(0, "F0F001z")], &[]);
    let resonance = Some(FilterMacro::Resonance(None));
    let history = [&[1_u8, 0][..], &[0_u8; 8][..], own.as_slice()].concat();
    let past_history = embedded(
        song(0, 1, rows()),
        &history,
        0,
        EDIT_HISTORY | CONFIGURATION,
    );
    assert_eq!(read(&past_history)?.0.parametered.first(), Some(&resonance));
    // Old Schism Tracker sets EDIT_HISTORY without history bytes; parser falls back when history would overrun.
    let flag_alone = embedded(song(0, 1, rows()), &own, 0, EDIT_HISTORY | CONFIGURATION);
    assert_eq!(read(&flag_alone)?.0.parametered.first(), Some(&resonance));
    let short = embedded(song(0, 1, rows()), &[], EMBEDDED_CONFIGURATION, 0);
    assert_eq!(read(&short)?.0, ImpulseMacros::default());
    let old = with_bytes(
        embedded(song(0, 1, rows()), &own, EMBEDDED_CONFIGURATION, 0),
        0x28,
        &[0x13, 0x02],
    );
    assert_eq!(read(&old)?, (ImpulseMacros::NONE, Vec::new()));
    Ok(())
}
