use std::num::{NonZeroU8, NonZeroU32};

use lighttracker_engine::{
    Amplification, CELL_BYTES, CellField, ChannelCount, ChannelPan, CommandsSet, Effect, Envelope,
    EnvelopePoint, EnvelopeValue, FrequencyModel, GlobalVolume, Instrument, InstrumentParts,
    KEYMAP_NOTES, LoopKind, LoopSpan, Module, ModuleFormat, ModuleParts, NonEmptyVec, ParseWarning,
    Pattern, PatternRows, PlaybackMode, Sample, SampleLoop, SampleParts, SampleVolume, Song, Tempo,
    Tuning, VibratoType, f64_to_f32, fast_tracker_rules, parse_module,
};

use crate::primitives::usize_to_f64;
use crate::rules::draft_rules;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Measure {
    Envelope,
    Pitch,
    EnvelopeAndPitch,
}

#[derive(Debug, Clone)]
pub struct Family {
    pub name: String,
    pub module: Module,
    pub measure: Measure,
}

/// `(row, channel, note, instrument, volume, effect, parameter)`.
pub type CellAt = (u16, u8, u8, u8, u8, u8, u8);

#[must_use]
pub const fn mode_of(loops: bool) -> PlaybackMode {
    if loops {
        PlaybackMode::Loop
    } else {
        PlaybackMode::Pass
    }
}

/// Non-silent sine where every adjacent frame differs.
#[must_use]
pub fn tone(length: usize) -> Vec<f32> {
    (0..length)
        .map(|frame| f64_to_f32(0.5 * ((usize_to_f64(frame) + 1.0) / 3.0).sin()))
        .collect()
}

/// # Errors
/// Fails if a loop kind has `length == 0` or `start + length` overflows `u32`.
pub fn sample_loop(kind: LoopKind, start: u32, length: u32) -> Result<SampleLoop, String> {
    match kind {
        LoopKind::None => Ok(SampleLoop::None),
        LoopKind::Forward => {
            let nz = NonZeroU32::new(length)
                .ok_or_else(|| String::from("forward loop requires non-zero length"))?;
            SampleLoop::forward(start, nz).map_err(|e| e.to_string())
        }
        LoopKind::PingPong => {
            let nz = NonZeroU32::new(length)
                .ok_or_else(|| String::from("pingpong loop requires non-zero length"))?;
            SampleLoop::ping_pong(start, nz).map_err(|e| e.to_string())
        }
    }
}

/// Volume 64, centered pan (128), relative tuning `(0, 0)`.
///
/// # Errors
/// Fails if loop bounds or sample data violate [`Sample::new`].
pub fn sample_of(
    data: &[f32],
    loop_kind: LoopKind,
    loop_start: u32,
    loop_length: u32,
) -> Result<Sample, String> {
    let loop_ = sample_loop(loop_kind, loop_start, loop_length)?;
    let volume = SampleVolume::new(64.0).map_err(|e| e.to_string())?;
    Sample::new(SampleParts {
        name: Box::from(""),
        data: data.to_vec().into_boxed_slice(),
        right_data: None,
        opl: None,
        loop_,
        volume,
        panning: Some(128),
        tuning: Tuning::Relative {
            relative_note: 0,
            finetune: 0,
        },
    })
    .map_err(|e| e.to_string())
}

#[must_use]
pub fn sample_parts(sample: &Sample) -> SampleParts {
    SampleParts {
        name: Box::from(sample.name()),
        data: sample.data().to_vec().into_boxed_slice(),
        right_data: sample.right_data().map(|r| r.to_vec().into_boxed_slice()),
        opl: sample.opl().copied(),
        loop_: sample.loop_(),
        volume: sample.volume(),
        panning: sample.panning(),
        tuning: sample.tuning(),
    }
}

/// # Errors
/// Fails if the edited parts violate [`Sample::new`].
pub fn with_sample_parts(
    sample: &Sample,
    edit: impl FnOnce(&mut SampleParts),
) -> Result<Sample, String> {
    let mut parts = sample_parts(sample);
    edit(&mut parts);
    Sample::new(parts).map_err(|e| e.to_string())
}

/// # Errors
/// Fails if [`Instrument::new`] rejects the parts.
pub fn empty_xm_instrument(name: &str) -> Result<Instrument, String> {
    Instrument::new(InstrumentParts {
        name: Box::from(name),
        samples: Box::new([]),
        keymap: [0; KEYMAP_NOTES],
        volume_envelope: None,
        panning_envelope: None,
        vibrato_type: VibratoType::Sine,
        vibrato_sweep: 0,
        vibrato_depth: 0,
        vibrato_rate: 0,
        fadeout: 0,
    })
    .map_err(|e| e.to_string())
}

/// # Errors
/// Fails if `samples.len() > 32`.
pub fn instrument_of(samples: Vec<Sample>) -> Result<Instrument, String> {
    Instrument::new(InstrumentParts {
        name: Box::from(""),
        samples: samples.into_boxed_slice(),
        keymap: [0; KEYMAP_NOTES],
        volume_envelope: None,
        panning_envelope: None,
        vibrato_type: VibratoType::Sine,
        vibrato_sweep: 0,
        vibrato_depth: 0,
        vibrato_rate: 0,
        fadeout: 0,
    })
    .map_err(|e| e.to_string())
}

#[must_use]
pub fn instrument_parts(inst: &Instrument) -> InstrumentParts {
    InstrumentParts {
        name: Box::from(inst.name()),
        samples: inst.samples().to_vec().into_boxed_slice(),
        keymap: *inst.keymap(),
        volume_envelope: inst.volume_envelope().cloned(),
        panning_envelope: inst.panning_envelope().cloned(),
        vibrato_type: inst.vibrato_type(),
        vibrato_sweep: inst.vibrato_sweep(),
        vibrato_depth: inst.vibrato_depth(),
        vibrato_rate: inst.vibrato_rate(),
        fadeout: inst.fadeout(),
    }
}

/// # Errors
/// Fails if the edited parts violate [`Instrument::new`].
pub fn with_instrument_parts(
    inst: &Instrument,
    edit: impl FnOnce(&mut InstrumentParts),
) -> Result<Instrument, String> {
    let mut parts = instrument_parts(inst);
    edit(&mut parts);
    Instrument::new(parts).map_err(|e| e.to_string())
}

/// `points` are `(tick, value)` pairs.
///
/// # Errors
/// Fails if points are empty, exceed 12, exceed value 64, or have invalid sustain/loop bounds.
pub fn envelope_of(
    points: &[(u16, u8)],
    sustain: Option<u8>,
    loop_bounds: Option<(u8, u8)>,
) -> Result<Envelope, String> {
    let mut built = Vec::with_capacity(points.len());
    for &(tick, val) in points {
        let value = EnvelopeValue::new(val).map_err(|e| e.to_string())?;
        built.push(EnvelopePoint { tick, value });
    }
    let nev = NonEmptyVec::try_from_vec(built).map_err(|e| e.to_string())?;
    Envelope::new(nev, sustain, loop_bounds).map_err(|e| e.to_string())
}

/// # Errors
/// Fails if `rows`/`channels` are invalid or a cell lies out of bounds.
pub fn pattern_of(rows: u16, channels: u8, cells: &[CellAt]) -> Result<Pattern, String> {
    let pr = PatternRows::new(rows).map_err(|e| e.to_string())?;
    let cc = ChannelCount::new(channels).map_err(|e| e.to_string())?;
    let ch_usize = usize::from(channels);
    let mut bytes = vec![0_u8; usize::from(rows) * ch_usize * CELL_BYTES];
    for &(row, channel, note, instrument, volume, effect, parameter) in cells {
        if row >= rows || channel >= channels {
            return Err(format!("cell ({row}, {channel}) lies outside the pattern"));
        }
        let at = (usize::from(row) * ch_usize + usize::from(channel)) * CELL_BYTES;
        if let Some(slot) = bytes.get_mut(at..at + CELL_BYTES) {
            if let Some(b) = slot.get_mut(CellField::Note.offset()) {
                *b = note;
            }
            if let Some(b) = slot.get_mut(CellField::Instrument.offset()) {
                *b = instrument;
            }
            if let Some(b) = slot.get_mut(CellField::Volume.offset()) {
                *b = volume;
            }
            if let Some(b) = slot.get_mut(CellField::Effect.offset()) {
                *b = effect;
            }
            if let Some(b) = slot.get_mut(CellField::Parameter.offset()) {
                *b = parameter;
            }
        }
    }
    Pattern::new(pr, cc, bytes.into_boxed_slice()).map_err(|e| e.to_string())
}

/// Linear-frequency XM at speed 6, tempo 125.
///
/// # Errors
/// Fails if [`Module::new`] invariants fail.
pub fn song_of(
    channels: u8,
    patterns: Vec<Pattern>,
    orders: Vec<u8>,
    instruments: Vec<Instrument>,
) -> Result<Module, String> {
    let cc = ChannelCount::new(channels).map_err(|e| e.to_string())?;
    let ord = NonEmptyVec::try_from_vec(orders).map_err(|e| e.to_string())?;
    let speed = NonZeroU8::new(6).ok_or_else(|| String::from("speed 6 non-zero"))?;
    let tempo = Tempo::new(125.0).map_err(|e| e.to_string())?;
    let gvol = GlobalVolume::new(64).map_err(|e| e.to_string())?;
    let amp = Amplification::new(1.0).map_err(|e| e.to_string())?;
    Module::new(ModuleParts {
        format: ModuleFormat::Xm,
        rules: fast_tracker_rules(FrequencyModel::Linear),
        title: Box::from(""),
        tracker: Box::from(""),
        channels: cc,
        channel_pans: None,
        orders: ord,
        sequence_ends: Box::new([]),
        jump_targets: None,
        extra_orders: None,
        message: None,
        restart_order: 0,
        patterns: patterns.into_boxed_slice(),
        instruments: instruments.into_boxed_slice(),
        default_speed: speed,
        default_tempo: tempo,
        global_volume: gvol,
        amplification: amp,
    })
    .map_err(|e| e.to_string())
}

/// Non-IT modules only.
#[must_use]
pub fn module_parts(module: &Module) -> ModuleParts {
    let orders = NonEmptyVec::try_from_vec(module.orders().to_vec())
        .unwrap_or_else(|_| NonEmptyVec::from_head_and_tail(0, Vec::new()));
    ModuleParts {
        format: module.format(),
        rules: module.rules(),
        title: Box::from(module.title()),
        tracker: Box::from(module.tracker()),
        channels: module.channels(),
        channel_pans: module.channel_pans().map(|p| p.to_vec().into_boxed_slice()),
        orders,
        sequence_ends: module.sequence_ends().to_vec().into_boxed_slice(),
        jump_targets: module.jump_targets().map(|j| j.to_vec().into_boxed_slice()),
        extra_orders: module.extra_orders().map(|e| Box::new(e.clone())),
        message: module.message().map(|m| m.to_vec().into_boxed_slice()),
        restart_order: module.restart_order(),
        patterns: module.patterns().to_vec().into_boxed_slice(),
        instruments: module.instruments().to_vec().into_boxed_slice(),
        default_speed: module.default_speed(),
        default_tempo: module.default_tempo(),
        global_volume: module.global_volume(),
        amplification: module.amplification(),
    }
}

/// Non-IT modules only.
///
/// # Errors
/// Fails if the edited parts violate [`Module::new`].
pub fn with_module_parts(
    module: &Module,
    edit: impl FnOnce(&mut ModuleParts),
) -> Result<Module, String> {
    let mut parts = module_parts(module);
    edit(&mut parts);
    Module::new(parts).map_err(|e| e.to_string())
}

/// # Errors
/// Fails if any pan is outside `0.0..=255.0`.
pub fn channel_pans_of(pans: &[f64]) -> Result<Box<[ChannelPan]>, String> {
    let mut out = Vec::with_capacity(pans.len());
    for &p in pans {
        out.push(ChannelPan::new(p).map_err(|e| e.to_string())?);
    }
    Ok(out.into_boxed_slice())
}

/// Returns `None` when [`Module::bit_eq`] holds.
#[must_use]
pub fn first_module_difference(actual: &Module, expected: &Module) -> Option<String> {
    if actual.bit_eq(expected) {
        return None;
    }
    if actual.format() != expected.format() {
        return Some(format!(
            "format: {:?} vs {:?}",
            actual.format(),
            expected.format()
        ));
    }
    if actual.rules() != expected.rules() {
        return Some(format!(
            "rules: {:?} vs {:?}",
            actual.rules(),
            expected.rules()
        ));
    }
    if actual.title() != expected.title() {
        return Some(format!(
            "title: {:?} vs {:?}",
            actual.title(),
            expected.title()
        ));
    }
    if actual.tracker() != expected.tracker() {
        return Some(format!(
            "tracker: {:?} vs {:?}",
            actual.tracker(),
            expected.tracker()
        ));
    }
    if actual.channels() != expected.channels() {
        return Some(format!(
            "channels: {:?} vs {:?}",
            actual.channels(),
            expected.channels()
        ));
    }
    if actual
        .channel_pans()
        .map(|s| s.iter().map(|p| p.to_bits()).collect::<Vec<_>>())
        != expected
            .channel_pans()
            .map(|s| s.iter().map(|p| p.to_bits()).collect::<Vec<_>>())
    {
        return Some(format!(
            "channelPans: {:?} vs {:?}",
            actual.channel_pans(),
            expected.channel_pans()
        ));
    }
    if actual.orders() != expected.orders() {
        return Some(format!(
            "orders: {:?} vs {:?}",
            actual.orders(),
            expected.orders()
        ));
    }
    if actual.sequence_ends() != expected.sequence_ends() {
        return Some(format!(
            "sequenceEnds: {:?} vs {:?}",
            actual.sequence_ends(),
            expected.sequence_ends()
        ));
    }
    if actual.jump_targets() != expected.jump_targets() {
        return Some(format!(
            "jumpTargets: {:?} vs {:?}",
            actual.jump_targets(),
            expected.jump_targets()
        ));
    }
    if actual.extra_orders() != expected.extra_orders() {
        return Some(String::from("extraOrders differs"));
    }
    if actual.message() != expected.message() {
        return Some(format!(
            "message: {:?} vs {:?}",
            actual.message(),
            expected.message()
        ));
    }
    if actual.restart_order() != expected.restart_order() {
        return Some(format!(
            "restartOrder: {} vs {}",
            actual.restart_order(),
            expected.restart_order()
        ));
    }
    if actual.patterns().len() != expected.patterns().len() {
        return Some(format!(
            "patterns.len: {} vs {}",
            actual.patterns().len(),
            expected.patterns().len()
        ));
    }
    for (idx, (a, b)) in actual
        .patterns()
        .iter()
        .zip(expected.patterns().iter())
        .enumerate()
    {
        if a != b {
            if a.rows() != b.rows() {
                return Some(format!(
                    "patterns[{idx}].rows: {} vs {}",
                    a.rows().get(),
                    b.rows().get()
                ));
            }
            for (byte_idx, (&ab, &bb)) in a.cells().iter().zip(b.cells().iter()).enumerate() {
                if ab != bb {
                    return Some(format!("patterns[{idx}].cells[{byte_idx}]: {ab} vs {bb}"));
                }
            }
            return Some(format!("patterns[{idx}] differs"));
        }
    }
    if actual.instruments().len() != expected.instruments().len() {
        return Some(format!(
            "instruments.len: {} vs {}",
            actual.instruments().len(),
            expected.instruments().len()
        ));
    }
    for (idx, (a, b)) in actual
        .instruments()
        .iter()
        .zip(expected.instruments().iter())
        .enumerate()
    {
        if !a.bit_eq(b) {
            if a.name() != b.name() {
                return Some(format!(
                    "instruments[{idx}].name: {:?} vs {:?}",
                    a.name(),
                    b.name()
                ));
            }
            if a.samples().len() != b.samples().len() {
                return Some(format!(
                    "instruments[{idx}].samples.len: {} vs {}",
                    a.samples().len(),
                    b.samples().len()
                ));
            }
            for (s_idx, (sa, sb)) in a.samples().iter().zip(b.samples().iter()).enumerate() {
                if !sa.bit_eq(sb) {
                    if sa.name() != sb.name() {
                        return Some(format!(
                            "instruments[{idx}].samples[{s_idx}].name: {:?} vs {:?}",
                            sa.name(),
                            sb.name()
                        ));
                    }
                    if sa.data().len() != sb.data().len() {
                        return Some(format!(
                            "instruments[{idx}].samples[{s_idx}].data.len: {} vs {}",
                            sa.data().len(),
                            sb.data().len()
                        ));
                    }
                    for (f_idx, (&fa, &fb)) in sa.data().iter().zip(sb.data().iter()).enumerate() {
                        if fa.to_bits() != fb.to_bits() {
                            return Some(format!(
                                "instruments[{idx}].samples[{s_idx}].data[{f_idx}]: {fa} vs {fb}"
                            ));
                        }
                    }
                    if sa.loop_() != sb.loop_() {
                        return Some(format!(
                            "instruments[{idx}].samples[{s_idx}].loop: {:?} vs {:?}",
                            sa.loop_(),
                            sb.loop_()
                        ));
                    }
                    if !sa.volume().bit_eq(sb.volume()) {
                        return Some(format!(
                            "instruments[{idx}].samples[{s_idx}].volume: {} vs {}",
                            sa.volume().get(),
                            sb.volume().get()
                        ));
                    }
                    if sa.panning() != sb.panning() {
                        return Some(format!(
                            "instruments[{idx}].samples[{s_idx}].panning: {:?} vs {:?}",
                            sa.panning(),
                            sb.panning()
                        ));
                    }
                    if !sa.tuning().bit_eq(sb.tuning()) {
                        return Some(format!(
                            "instruments[{idx}].samples[{s_idx}].tuning: {:?} vs {:?}",
                            sa.tuning(),
                            sb.tuning()
                        ));
                    }
                    return Some(format!("instruments[{idx}].samples[{s_idx}] differs"));
                }
            }
            if a.keymap() != b.keymap() {
                return Some(format!("instruments[{idx}].keymap differs"));
            }
            if a.volume_envelope() != b.volume_envelope() {
                return Some(format!("instruments[{idx}].volumeEnvelope differs"));
            }
            if a.panning_envelope() != b.panning_envelope() {
                return Some(format!("instruments[{idx}].panningEnvelope differs"));
            }
            if a.fadeout() != b.fadeout() {
                return Some(format!(
                    "instruments[{idx}].fadeout: {} vs {}",
                    a.fadeout(),
                    b.fadeout()
                ));
            }
            return Some(format!("instruments[{idx}] differs"));
        }
    }
    if actual.default_speed() != expected.default_speed() {
        return Some(format!(
            "defaultSpeed: {} vs {}",
            actual.default_speed().get(),
            expected.default_speed().get()
        ));
    }
    if !actual.default_tempo().bit_eq(expected.default_tempo()) {
        return Some(format!(
            "defaultTempo: {} vs {}",
            actual.default_tempo().get(),
            expected.default_tempo().get()
        ));
    }
    if actual.global_volume() != expected.global_volume() {
        return Some(format!(
            "globalVolume: {} vs {}",
            actual.global_volume().get(),
            expected.global_volume().get()
        ));
    }
    if !actual.amplification().bit_eq(expected.amplification()) {
        return Some(format!(
            "amplification: {} vs {}",
            actual.amplification().get(),
            expected.amplification().get()
        ));
    }
    Some(String::from("module differs"))
}

/// # Errors
/// Fails on parse error, warning mismatch, or any field difference from `expected`.
pub fn verify_written_module(
    writer_name: &str,
    format_label: &str,
    bytes: &[u8],
    expected: &Module,
    expected_warnings: &[ParseWarning],
) -> Result<(), String> {
    let parsed = parse_module(bytes).map_err(|err| {
        format!("{writer_name}: parse_module refuses the file laid out for this module: {err:?}")
    })?;
    if parsed.warnings() != expected_warnings {
        return Err(format!(
            "{writer_name}: parse_module repairs the file laid out for this module: {:?}",
            parsed.warnings()
        ));
    }
    if let Some(diff) = first_module_difference(parsed.module(), expected) {
        return Err(format!(
            "{writer_name}: no {format_label} file holds this module exactly; it reads back with {diff}"
        ));
    }
    Ok(())
}

/// True if no `Bxx` jump exists and restarting past end preserves pass length.
#[must_use]
pub fn never_jumps_back(module: &Module) -> bool {
    let holds_no_jump = module.patterns().iter().all(|pattern| {
        pattern
            .cells()
            .chunks_exact(CELL_BYTES)
            .all(|cell| cell.get(CellField::Effect.offset()).copied() != Some(Effect::Jump.as_u8()))
    });
    if !holds_no_jump {
        return false;
    }
    let rules_list = if module.rules().commands == CommandsSet::FastTracker {
        vec![module.rules(), draft_rules(module.rules().periods)]
    } else {
        vec![module.rules()]
    };
    let orders_len_u16 = u16::try_from(module.orders().len()).unwrap_or(u16::MAX);
    rules_list.into_iter().all(|rules| {
        let Ok(played) = with_module_parts(module, |p| p.rules = rules) else {
            return false;
        };
        let Ok(ended) = with_module_parts(&played, |p| p.restart_order = orders_len_u16) else {
            return false;
        };
        let sec_a = Song::from_module(std::sync::Arc::new(played))
            .measure_pass(48_000.0)
            .seconds();
        let sec_b = Song::from_module(std::sync::Arc::new(ended))
            .measure_pass(48_000.0)
            .seconds();
        sec_a.to_bits() == sec_b.to_bits()
    })
}

/// # Errors
/// Fails if `length == 0` or `start + length` overflows.
pub fn loop_span(start: u32, length: u32) -> Result<LoopSpan, String> {
    let nz = NonZeroU32::new(length).ok_or_else(|| String::from("loop length must be > 0"))?;
    LoopSpan::new(start, nz).map_err(|e| e.to_string())
}
