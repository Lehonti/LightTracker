use lighttracker_engine::{
    ClampedEnvelopePoints, EnvelopeName, ExcessEnvelopePoints, FilePart, ImpulseField,
    InstrumentPart, InvalidSampleLoopLength, InvalidVibratoTypeByte, KeymapOutOfRangeCount,
    LoopName, OutOfRangeGlobalVolume, OutOfRangeImpulseValue, OutOfRangeOrderIndex,
    OutOfRangePatternRows, OutOfRangeSampleCount, OutOfRangeSampleRate, OutOfRangeSampleVolume,
    OutOfRangeSpeed, OutOfRangeTempo, ParseWarning, PatternCellCount, PatternPart, SampleIndex,
    SamplePart, ShortHeaderBytes,
};

use crate::warning_words::{warning_details, warning_summary};

fn effects(pattern: u8, cells: u32) -> Option<ParseWarning> {
    let cells = PatternCellCount::new(cells).ok()?;
    Some(ParseWarning::EffectNotPlayed {
        what: PatternPart(pattern),
        cells,
    })
}

#[test]
fn the_badge_words_warnings_as_the_web_page_does() {
    assert_eq!(warning_summary(&[]), None);
    let nineteen: Option<Vec<ParseWarning>> = (8..27).map(|p| effects(p, 4)).collect();
    assert_eq!(
        warning_summary(&nineteen.unwrap_or_default()).as_deref(),
        Some("Not played: 76 effects")
    );
    let instrument = core::num::NonZeroU8::new(3).map(InstrumentPart);
    let mixed: Option<Vec<ParseWarning>> = (|| {
        let what = SamplePart {
            instrument: instrument?,
            sample: SampleIndex::ONE,
        };
        Some(vec![
            ParseWarning::SamplePacked { what },
            ParseWarning::NoteOutOfRange {
                what: PatternPart(2),
                cells: PatternCellCount::new(2).ok()?,
            },
            ParseWarning::VolumeNotPlayed {
                what: PatternPart(2),
                cells: PatternCellCount::new(1).ok()?,
            },
            effects(1, 3)?,
            ParseWarning::Truncated {
                what: lighttracker_engine::FilePart::Sample(what),
            },
        ])
    })();
    assert_eq!(
        warning_summary(&mixed.unwrap_or_default()).as_deref(),
        Some(
            "1 sample is silent · Not played: 3 effects, 1 volume, 2 notes out of range · Repaired while reading: 1 part of this file"
        )
    );
    let left_out: Option<Vec<ParseWarning>> = (|| {
        Some(vec![
            ParseWarning::CellsPastLastChannel {
                what: PatternPart(1),
                cells: PatternCellCount::new(120).ok()?,
            },
            ParseWarning::EnvelopeSustainOutOfRange {
                what: instrument?,
                envelope: EnvelopeName::Volume,
                sustain_point: core::num::NonZeroU8::new(9)?,
            },
            ParseWarning::PatternRowLeftOut {
                what: PatternPart(2),
            },
            ParseWarning::PatternRowsOutOfRange {
                what: PatternPart(3),
                rows: OutOfRangePatternRows::new(0).ok()?,
            },
        ])
    })();
    assert_eq!(
        warning_summary(&left_out.unwrap_or_default()).as_deref(),
        Some(
            "Not played: 120 cells past channel 64, 2 other parts · Repaired while reading: 1 part of this file"
        )
    );
    let samples = OutOfRangeSampleCount::new(300)
        .ok()
        .map(|samples| ParseWarning::SampleCountOutOfRange { samples });
    assert_eq!(
        warning_summary(&samples.into_iter().collect::<Vec<_>>()).as_deref(),
        Some("Not played: 1 other part")
    );
}

fn every_warning() -> Option<Vec<(&'static str, ParseWarning)>> {
    let instrument = InstrumentPart(core::num::NonZeroU8::new(1)?);
    let sample = SamplePart {
        instrument,
        sample: SampleIndex::ONE,
    };
    let one = PatternCellCount::new(1).ok()?;
    Some(vec![
        (
            "truncated",
            ParseWarning::Truncated {
                what: FilePart::Pattern(PatternPart(1)),
            },
        ),
        (
            "shortHeader",
            ParseWarning::ShortHeader {
                what: FilePart::Instrument(instrument),
                bytes: ShortHeaderBytes::new(30).ok()?,
            },
        ),
        (
            "orderOutOfRange",
            ParseWarning::OrderOutOfRange {
                order: OutOfRangeOrderIndex::new(2).ok()?,
                pattern: 7,
            },
        ),
        (
            "restartOutOfRange",
            ParseWarning::RestartOutOfRange { restart_order: 9 },
        ),
        (
            "speedOutOfRange",
            ParseWarning::SpeedOutOfRange {
                speed: OutOfRangeSpeed::new(0).ok()?,
            },
        ),
        (
            "tempoOutOfRange",
            ParseWarning::TempoOutOfRange {
                tempo: OutOfRangeTempo::new(20).ok()?,
            },
        ),
        (
            "globalVolumeOutOfRange",
            ParseWarning::GlobalVolumeOutOfRange {
                global_volume: OutOfRangeGlobalVolume::new(70).ok()?,
            },
        ),
        (
            "keymapOutOfRange",
            ParseWarning::KeymapOutOfRange {
                what: instrument,
                notes: KeymapOutOfRangeCount::new(3).ok()?,
            },
        ),
        (
            "vibratoTypeOutOfRange",
            ParseWarning::VibratoTypeOutOfRange {
                what: instrument,
                vibrato_type: InvalidVibratoTypeByte::new(5).ok()?,
            },
        ),
        (
            "envelopePointsOutOfRange",
            ParseWarning::EnvelopePointsOutOfRange {
                what: instrument,
                envelope: EnvelopeName::Volume,
                points: ExcessEnvelopePoints::new(13, 12).ok()?,
            },
        ),
        (
            "envelopeValueOutOfRange",
            ParseWarning::EnvelopeValueOutOfRange {
                what: instrument,
                envelope: EnvelopeName::Panning,
                points: ClampedEnvelopePoints::new(2).ok()?,
            },
        ),
        (
            "envelopeSustainOutOfRange",
            ParseWarning::EnvelopeSustainOutOfRange {
                what: instrument,
                envelope: EnvelopeName::Volume,
                sustain_point: core::num::NonZeroU8::new(9)?,
            },
        ),
        (
            "envelopeLoopOutOfRange",
            ParseWarning::EnvelopeLoopOutOfRange {
                what: instrument,
                envelope: EnvelopeName::Volume,
                loop_name: LoopName::Loop,
                loop_start: 5,
                loop_end: 2,
            },
        ),
        (
            "sampleVolumeOutOfRange",
            ParseWarning::SampleVolumeOutOfRange {
                what: sample,
                volume: OutOfRangeSampleVolume::new(70).ok()?,
            },
        ),
        (
            "sampleLoopOutOfRange",
            ParseWarning::SampleLoopOutOfRange {
                what: sample,
                loop_name: LoopName::Loop,
                loop_start: 10,
                loop_length: InvalidSampleLoopLength::new(900).ok()?,
            },
        ),
        (
            "sampleRateOutOfRange",
            ParseWarning::SampleRateOutOfRange {
                what: sample,
                rate: OutOfRangeSampleRate::new(70_000).ok()?,
            },
        ),
        ("samplePacked", ParseWarning::SamplePacked { what: sample }),
        ("oplSilent", ParseWarning::OplSilent { what: instrument }),
        (
            "noteOutOfRange",
            ParseWarning::NoteOutOfRange {
                what: PatternPart(0),
                cells: one,
            },
        ),
        (
            "notePastModRange",
            ParseWarning::NotePastModRange {
                what: PatternPart(0),
                cells: one,
            },
        ),
        (
            "volumeOutOfRange",
            ParseWarning::VolumeOutOfRange {
                what: PatternPart(0),
                cells: one,
            },
        ),
        (
            "effectNotPlayed",
            ParseWarning::EffectNotPlayed {
                what: PatternPart(0),
                cells: one,
            },
        ),
        (
            "volumeNotPlayed",
            ParseWarning::VolumeNotPlayed {
                what: PatternPart(0),
                cells: one,
            },
        ),
        (
            "impulseValueOutOfRange",
            ParseWarning::ImpulseValueOutOfRange {
                what: FilePart::Instrument(instrument),
                value: OutOfRangeImpulseValue::new(ImpulseField::PitchPanSeparation, -40).ok()?,
            },
        ),
        (
            "envelopeLoopCut",
            ParseWarning::EnvelopeLoopCut {
                what: instrument,
                envelope: EnvelopeName::Pitch,
                loop_name: LoopName::Sustain,
            },
        ),
        (
            "sampleCountOutOfRange",
            ParseWarning::SampleCountOutOfRange {
                samples: OutOfRangeSampleCount::new(300).ok()?,
            },
        ),
        (
            "patternRowsOutOfRange",
            ParseWarning::PatternRowsOutOfRange {
                what: PatternPart(0),
                rows: OutOfRangePatternRows::new(2000).ok()?,
            },
        ),
        (
            "patternRowLeftOut",
            ParseWarning::PatternRowLeftOut {
                what: PatternPart(0),
            },
        ),
        (
            "cellsPastLastChannel",
            ParseWarning::CellsPastLastChannel {
                what: PatternPart(0),
                cells: one,
            },
        ),
    ])
}

#[test]
fn every_kind_of_warning_is_worded_as_the_web_page_words_it() {
    let fixture = include_str!("../../../test/fixtures/warning-details.txt");
    let expected: Vec<(&str, &str, &str)> = fixture
        .lines()
        .filter_map(|line| {
            let (kind, rest) = line.split_once('\t')?;
            let (role, detail) = rest.split_once('\t')?;
            Some((kind, role, detail))
        })
        .collect();
    let warnings = every_warning().unwrap_or_default();
    assert_eq!(
        warnings.iter().map(|(kind, _)| *kind).collect::<Vec<_>>(),
        expected
            .iter()
            .map(|(kind, _, _)| *kind)
            .collect::<Vec<_>>(),
        "one warning of every kind, in the fixture's order"
    );
    for ((kind, warning), (_, role, line)) in warnings.into_iter().zip(expected) {
        assert!(
            role == "repair" || role == "unplayed",
            "{kind}: unexpected role '{role}'"
        );
        assert_eq!(
            warning.is_repair(),
            role == "repair",
            "{kind}: ParseWarning::is_repair matches shared fixture"
        );
        assert_eq!(
            warning_details(&[warning]),
            vec![String::from(line)],
            "{kind}"
        );
    }
}

#[test]
fn each_warning_gets_its_own_line() {
    let order = OutOfRangeOrderIndex::new(3).ok();
    let warnings: Option<Vec<ParseWarning>> = (|| {
        Some(vec![
            effects(8, 4)?,
            ParseWarning::OrderOutOfRange {
                order: order?,
                pattern: 9,
            },
        ])
    })();
    assert_eq!(
        warning_details(&warnings.unwrap_or_default()),
        vec![
            String::from("Pattern 8: 4 effects not played"),
            String::from(
                "Order 3 names pattern 9, which the file lacks: it plays as an empty pattern"
            ),
        ]
    );
}

#[test]
fn a_sustain_loop_is_named_as_one() {
    let instrument = core::num::NonZeroU8::new(1).map(InstrumentPart);
    let warnings: Option<Vec<ParseWarning>> = (|| {
        Some(vec![
            ParseWarning::EnvelopeLoopOutOfRange {
                what: instrument?,
                envelope: EnvelopeName::Volume,
                loop_name: LoopName::Sustain,
                loop_start: 1,
                loop_end: 5,
            },
            ParseWarning::SampleLoopOutOfRange {
                what: SamplePart {
                    instrument: instrument?,
                    sample: SampleIndex::ONE,
                },
                loop_name: LoopName::Sustain,
                loop_start: 10,
                loop_length: InvalidSampleLoopLength::new(900).ok()?,
            },
        ])
    })();
    assert_eq!(
        warning_details(&warnings.unwrap_or_default()),
        vec![
            String::from(
                "Instrument 1: its volume envelope's sustain loop is out of range: it does not sustain"
            ),
            String::from(
                "Instrument 1 sample 1: its sustain loop runs past its end or is too short: cut to the sample, or not played"
            ),
        ]
    );
}
