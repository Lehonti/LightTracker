use lighttracker_engine::{
    FilePart, LoopName, MAX_CHANNELS, MAX_PATTERN_ROWS, ModuleFormat, ParseWarning,
};

fn counted(count: u32, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

const fn plays(count: u32) -> &'static str {
    if count == 1 { "plays" } else { "play" }
}

fn part(what: FilePart, opening: bool) -> String {
    let words = match what {
        FilePart::Header => String::from("the header"),
        FilePart::OrderTable => String::from("the order table"),
        FilePart::Pattern(p) => format!("pattern {}", p.0),
        FilePart::Instrument(i) => format!("instrument {}", i.0.get()),
        FilePart::Sample(s) => format!(
            "instrument {} sample {}",
            s.instrument.0.get(),
            s.sample.get().get()
        ),
        FilePart::Track(t) => format!("track {}", t.0.get()),
    };
    let mut chars = words.chars();
    match (opening, chars.next()) {
        (true, Some(first)) => first.to_uppercase().chain(chars).collect(),
        (true | false, _) => words,
    }
}

#[must_use]
pub(crate) fn warning_summary(warnings: &[ParseWarning]) -> Option<String> {
    let (mut opl, mut packed, mut effects, mut volumes, mut notes) =
        (0_u32, 0_u32, 0_u32, 0_u32, 0_u32);
    let (mut past_channels, mut others, mut repaired) = (0_u32, 0_u32, 0_u32);
    for warning in warnings {
        if warning.is_repair() {
            repaired = repaired.saturating_add(1);
            continue;
        }
        match *warning {
            ParseWarning::OplSilent { .. } => opl = opl.saturating_add(1),
            ParseWarning::SamplePacked { .. } => packed = packed.saturating_add(1),
            ParseWarning::EffectNotPlayed { cells, .. } => {
                effects = effects.saturating_add(cells.get().get());
            }
            ParseWarning::VolumeNotPlayed { cells, .. } => {
                volumes = volumes.saturating_add(cells.get().get());
            }
            ParseWarning::NoteOutOfRange { cells, .. } => {
                notes = notes.saturating_add(cells.get().get());
            }
            ParseWarning::CellsPastLastChannel { cells, .. } => {
                past_channels = past_channels.saturating_add(cells.get().get());
            }
            ParseWarning::EnvelopeSustainOutOfRange { .. }
            | ParseWarning::EnvelopeLoopOutOfRange { .. }
            | ParseWarning::SampleCountOutOfRange { .. }
            | ParseWarning::PatternRowLeftOut { .. } => others = others.saturating_add(1),
            ParseWarning::Truncated { .. }
            | ParseWarning::ShortHeader { .. }
            | ParseWarning::OrderOutOfRange { .. }
            | ParseWarning::RestartOutOfRange { .. }
            | ParseWarning::SpeedOutOfRange { .. }
            | ParseWarning::TempoOutOfRange { .. }
            | ParseWarning::GlobalVolumeOutOfRange { .. }
            | ParseWarning::KeymapOutOfRange { .. }
            | ParseWarning::VibratoTypeOutOfRange { .. }
            | ParseWarning::EnvelopePointsOutOfRange { .. }
            | ParseWarning::EnvelopeValueOutOfRange { .. }
            | ParseWarning::SampleVolumeOutOfRange { .. }
            | ParseWarning::SampleLoopOutOfRange { .. }
            | ParseWarning::SampleRateOutOfRange { .. }
            | ParseWarning::NotePastModRange { .. }
            | ParseWarning::VolumeOutOfRange { .. }
            | ParseWarning::ImpulseValueOutOfRange { .. }
            | ParseWarning::EnvelopeLoopCut { .. }
            | ParseWarning::PatternRowsOutOfRange { .. } => {}
        }
    }
    let mut unplayed = Vec::new();
    if effects > 0 {
        unplayed.push(counted(effects, "effect"));
    }
    if volumes > 0 {
        unplayed.push(counted(volumes, "volume"));
    }
    if notes > 0 {
        unplayed.push(format!("{} out of range", counted(notes, "note")));
    }
    if past_channels > 0 {
        unplayed.push(format!(
            "{} past channel {MAX_CHANNELS}",
            counted(past_channels, "cell")
        ));
    }
    if others > 0 {
        unplayed.push(counted(others, "other part"));
    }
    let mut parts = Vec::new();
    if opl > 0 {
        parts.push(String::from("OPL FM instruments are silent"));
    }
    if packed > 0 {
        let verb = if packed == 1 { "is" } else { "are" };
        parts.push(format!("{} {verb} silent", counted(packed, "sample")));
    }
    if !unplayed.is_empty() {
        parts.push(format!("Not played: {}", unplayed.join(", ")));
    }
    if repaired > 0 {
        parts.push(format!(
            "Repaired while reading: {} of this file",
            counted(repaired, "part")
        ));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

#[must_use]
pub(crate) fn warning_details(warnings: &[ParseWarning]) -> Vec<String> {
    warnings.iter().map(|&warning| detail(warning)).collect()
}

fn detail(warning: ParseWarning) -> String {
    match warning {
        ParseWarning::Truncated { what } => format!(
            "The file ends inside {}: what is missing plays as silence",
            part(what, false)
        ),
        ParseWarning::ShortHeader { what, bytes } => format!(
            "{} has a header of {} bytes, shorter than its fields: the rest read as 0",
            part(what, true),
            bytes.get()
        ),
        ParseWarning::OrderOutOfRange { order, pattern } => format!(
            "Order {} names pattern {pattern}, which the file lacks: it plays as an empty pattern",
            order.get()
        ),
        ParseWarning::RestartOutOfRange { restart_order } => format!(
            "The restart order {restart_order} lies past the song's end: the song restarts from its first order"
        ),
        ParseWarning::SpeedOutOfRange { speed } => format!(
            "Speed {} is out of range: the tracker's default plays",
            speed.get()
        ),
        ParseWarning::TempoOutOfRange { tempo } => format!(
            "Tempo {} is out of range: the tracker's default plays",
            tempo.get()
        ),
        ParseWarning::GlobalVolumeOutOfRange { global_volume } => format!(
            "Global volume {} is out of range: 64 plays",
            global_volume.get()
        ),
        ParseWarning::KeymapOutOfRange { what, notes } => {
            let notes = u32::from(notes.get().get());
            format!(
                "{}: {} {} a sample it lacks and {} its first",
                part(FilePart::Instrument(what), true),
                counted(notes, "note"),
                if notes == 1 { "names" } else { "name" },
                plays(notes)
            )
        }
        ParseWarning::VibratoTypeOutOfRange { what, vibrato_type } => format!(
            "{}: auto-vibrato type {} plays as a sine",
            part(FilePart::Instrument(what), true),
            vibrato_type.get()
        ),
        ParseWarning::EnvelopePointsOutOfRange {
            what,
            envelope: name,
            points,
        } => format!(
            "{}: its {} envelope keeps {} of its {} points",
            part(FilePart::Instrument(what), true),
            name.word(),
            points.kept().get(),
            points.get()
        ),
        ParseWarning::EnvelopeValueOutOfRange {
            what,
            envelope: name,
            points,
        } => format!(
            "{}: {} of its {} envelope out of range {} at an end of the range",
            part(FilePart::Instrument(what), true),
            counted(u32::from(points.get().get()), "point"),
            name.word(),
            plays(u32::from(points.get().get()))
        ),
        ParseWarning::EnvelopeSustainOutOfRange {
            what,
            envelope: name,
            ..
        } => format!(
            "{}: its {} envelope's sustain point lies past its end: it does not sustain",
            part(FilePart::Instrument(what), true),
            name.word()
        ),
        ParseWarning::EnvelopeLoopOutOfRange {
            what,
            envelope: name,
            loop_name,
            ..
        } => format!(
            "{}: its {} envelope's {} is out of range: it does not {}",
            part(FilePart::Instrument(what), true),
            name.word(),
            loop_name.word(),
            match loop_name {
                LoopName::Loop => "loop",
                LoopName::Sustain => "sustain",
            }
        ),
        ParseWarning::SampleVolumeOutOfRange { what, volume } => format!(
            "{}: volume {} plays at 64",
            part(FilePart::Sample(what), true),
            volume.get()
        ),
        ParseWarning::SampleLoopOutOfRange {
            what, loop_name, ..
        } => format!(
            "{}: its {} runs past its end or is too short: cut to the sample, or not played",
            part(FilePart::Sample(what), true),
            loop_name.word()
        ),
        ParseWarning::SampleRateOutOfRange { what, rate } => format!(
            "{}: rate {} Hz is out of range: the tracker's reading plays",
            part(FilePart::Sample(what), true),
            rate.get()
        ),
        ParseWarning::SamplePacked { what } => format!(
            "{} is stored packed or as an FM patch, which this player does not read: it is silent",
            part(FilePart::Sample(what), true)
        ),
        ParseWarning::OplSilent { what } => format!(
            "{} is of a type {} does not define: it is silent",
            part(FilePart::Instrument(what), true),
            ModuleFormat::S3m.tracker_name(),
        ),
        ParseWarning::NoteOutOfRange { what, cells } => format!(
            "{}: {} past B-7 {} no note",
            part(FilePart::Pattern(what), true),
            counted(cells.get().get(), "note"),
            plays(cells.get().get())
        ),
        ParseWarning::NotePastModRange { what, cells } => format!(
            "{}: {} outside the 3-octave MOD range {} held within them",
            part(FilePart::Pattern(what), true),
            counted(cells.get().get(), "note"),
            plays(cells.get().get())
        ),
        ParseWarning::VolumeOutOfRange { what, cells } => format!(
            "{}: {} above 64 {} at 64",
            part(FilePart::Pattern(what), true),
            counted(cells.get().get(), "volume"),
            plays(cells.get().get())
        ),
        ParseWarning::EffectNotPlayed { what, cells } => format!(
            "{}: {} not played",
            part(FilePart::Pattern(what), true),
            counted(cells.get().get(), "effect")
        ),
        ParseWarning::VolumeNotPlayed { what, cells } => format!(
            "{}: {} not played",
            part(FilePart::Pattern(what), true),
            counted(cells.get().get(), "volume")
        ),
        ParseWarning::ImpulseValueOutOfRange { what, value } => format!(
            "{}: {} {} plays at {}",
            part(what, true),
            value.field().word(),
            value.stated(),
            value.played()
        ),
        ParseWarning::EnvelopeLoopCut {
            what,
            envelope: name,
            loop_name,
        } => format!(
            "{}: its {} envelope's {} ends before it starts or past its last point: it is cut to its points",
            part(FilePart::Instrument(what), true),
            name.word(),
            loop_name.word()
        ),
        ParseWarning::SampleCountOutOfRange { samples } => format!(
            "The file holds {} samples: this player reads the first 255 and plays none past them",
            samples.get()
        ),
        ParseWarning::PatternRowsOutOfRange { what, rows } => format!(
            "{}'s row count {} is out of range: it plays as 64 empty rows",
            part(FilePart::Pattern(what), true),
            rows.get()
        ),
        ParseWarning::PatternRowLeftOut { what } => format!(
            "{} has {} rows: this player plays the first {MAX_PATTERN_ROWS}",
            part(FilePart::Pattern(what), true),
            MAX_PATTERN_ROWS + 1
        ),
        ParseWarning::CellsPastLastChannel { what, cells } => format!(
            "{}: {} past channel {MAX_CHANNELS} not played",
            part(FilePart::Pattern(what), true),
            counted(cells.get().get(), "cell")
        ),
    }
}
