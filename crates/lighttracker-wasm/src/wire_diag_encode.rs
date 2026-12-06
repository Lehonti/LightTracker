use lighttracker_engine::{
    EnvelopeName, FarField, FarRefusal, FilePart, FormatRefusal, ImpulseField, ItField, ItRefusal,
    LoopName, ModField, ModRefusal, Module, ModuleError, MtmField, MtmRefusal, ParseWarning,
    S3mField, S3mRefusal, Six69Field, Six69Refusal, StmField, StmRefusal, UltField, UltRefusal,
    XmField, XmRefusal,
};

use crate::wire_module_encode::encode_module_body;
use crate::wire_tags::{MAGIC_ERROR, MAGIC_PARSED, WireWriter, i64_to_f64, u64_to_f64};

fn encode_file_part(writer: &mut WireWriter, part: FilePart) {
    match part {
        FilePart::Header => writer.put_u8(0),
        FilePart::OrderTable => writer.put_u8(1),
        FilePart::Pattern(p) => {
            writer.put_u8(2);
            writer.put_f64_bits(f64::from(p.0));
        }
        FilePart::Instrument(inst) => {
            writer.put_u8(3);
            writer.put_f64_bits(f64::from(inst.0.get()));
        }
        FilePart::Sample(samp) => {
            writer.put_u8(4);
            writer.put_f64_bits(f64::from(samp.instrument.0.get()));
            writer.put_f64_bits(f64::from(samp.sample.get().get()));
        }
        FilePart::Track(track) => {
            writer.put_u8(5);
            writer.put_f64_bits(f64::from(track.0.get()));
        }
    }
}

const fn encode_loop_name(name: LoopName) -> u8 {
    match name {
        LoopName::Loop => 0,
        LoopName::Sustain => 1,
    }
}

const fn encode_impulse_field(field: ImpulseField) -> u8 {
    match field {
        ImpulseField::SongGlobalVolume => 0,
        ImpulseField::MixVolume => 1,
        ImpulseField::Separation => 2,
        ImpulseField::SampleGlobalVolume => 3,
        ImpulseField::InstrumentGlobalVolume => 4,
        ImpulseField::Fadeout => 5,
        ImpulseField::PitchPanSeparation => 6,
        ImpulseField::PitchPanCenter => 7,
        ImpulseField::VolumeSwing => 8,
        ImpulseField::PanSwing => 9,
        ImpulseField::FilterCutoff => 10,
        ImpulseField::FilterResonance => 11,
    }
}

fn put_u8_f64(writer: &mut WireWriter, tag: u8, a: f64) {
    writer.put_u8(tag);
    writer.put_f64_bits(a);
}

fn put_u8_f64x2(writer: &mut WireWriter, tag: u8, a: f64, b: f64) {
    writer.put_u8(tag);
    writer.put_f64_bits(a);
    writer.put_f64_bits(b);
}

fn put_envelope_prefix(writer: &mut WireWriter, tag: u8, inst: u8, envelope: EnvelopeName) {
    writer.put_u8(tag);
    writer.put_f64_bits(f64::from(inst));
    writer.put_u8(match envelope {
        EnvelopeName::Volume => 0,
        EnvelopeName::Panning => 1,
        EnvelopeName::Pitch => 2,
    });
}

fn put_sample_prefix(writer: &mut WireWriter, tag: u8, inst: u8, samp: u8) {
    put_u8_f64x2(writer, tag, f64::from(inst), f64::from(samp));
}

fn encode_parse_warning(writer: &mut WireWriter, warning: ParseWarning) {
    match warning {
        ParseWarning::Truncated { what } => {
            writer.put_u8(0);
            encode_file_part(writer, what);
        }
        ParseWarning::ShortHeader { what, bytes } => {
            writer.put_u8(1);
            encode_file_part(writer, what);
            writer.put_f64_bits(f64::from(bytes.get()));
        }
        ParseWarning::OrderOutOfRange { order, pattern } => {
            put_u8_f64x2(writer, 2, f64::from(order.get()), f64::from(pattern));
        }
        ParseWarning::RestartOutOfRange { restart_order } => {
            put_u8_f64(writer, 3, f64::from(restart_order));
        }
        ParseWarning::SpeedOutOfRange { speed } => put_u8_f64(writer, 4, f64::from(speed.get())),
        ParseWarning::TempoOutOfRange { tempo } => put_u8_f64(writer, 5, f64::from(tempo.get())),
        ParseWarning::GlobalVolumeOutOfRange { global_volume } => {
            put_u8_f64(writer, 6, f64::from(global_volume.get()));
        }
        ParseWarning::KeymapOutOfRange { what, notes } => {
            put_u8_f64x2(
                writer,
                7,
                f64::from(what.0.get()),
                f64::from(notes.get().get()),
            );
        }
        ParseWarning::VibratoTypeOutOfRange { what, vibrato_type } => {
            put_u8_f64x2(
                writer,
                8,
                f64::from(what.0.get()),
                f64::from(vibrato_type.get()),
            );
        }
        ParseWarning::EnvelopePointsOutOfRange {
            what,
            envelope,
            points,
        } => {
            put_envelope_prefix(writer, 9, what.0.get(), envelope);
            writer.put_f64_bits(f64::from(points.get()));
            writer.put_f64_bits(f64::from(points.kept().get()));
        }
        ParseWarning::EnvelopeValueOutOfRange {
            what,
            envelope,
            points,
        } => {
            put_envelope_prefix(writer, 10, what.0.get(), envelope);
            writer.put_f64_bits(f64::from(points.get().get()));
        }
        ParseWarning::EnvelopeSustainOutOfRange {
            what,
            envelope,
            sustain_point,
        } => {
            put_envelope_prefix(writer, 11, what.0.get(), envelope);
            writer.put_f64_bits(f64::from(sustain_point.get()));
        }
        ParseWarning::EnvelopeLoopOutOfRange {
            what,
            envelope,
            loop_name,
            loop_start,
            loop_end,
        } => {
            put_envelope_prefix(writer, 12, what.0.get(), envelope);
            writer.put_u8(encode_loop_name(loop_name));
            writer.put_f64_bits(f64::from(loop_start));
            writer.put_f64_bits(f64::from(loop_end));
        }
        ParseWarning::SampleVolumeOutOfRange { what, volume } => {
            put_sample_prefix(writer, 13, what.instrument.0.get(), what.sample.get().get());
            writer.put_f64_bits(f64::from(volume.get()));
        }
        ParseWarning::SampleLoopOutOfRange {
            what,
            loop_name,
            loop_start,
            loop_length,
        } => {
            put_sample_prefix(writer, 14, what.instrument.0.get(), what.sample.get().get());
            writer.put_u8(encode_loop_name(loop_name));
            writer.put_f64_bits(f64::from(loop_start));
            writer.put_f64_bits(i64_to_f64(loop_length.get()));
        }
        ParseWarning::SampleRateOutOfRange { what, rate } => {
            put_sample_prefix(writer, 15, what.instrument.0.get(), what.sample.get().get());
            writer.put_f64_bits(f64::from(rate.get()));
        }
        ParseWarning::SamplePacked { what } => {
            put_sample_prefix(writer, 16, what.instrument.0.get(), what.sample.get().get());
        }
        ParseWarning::OplSilent { what } => put_u8_f64(writer, 17, f64::from(what.0.get())),
        ParseWarning::NoteOutOfRange { what, cells } => {
            put_u8_f64x2(writer, 18, f64::from(what.0), f64::from(cells.get().get()));
        }
        ParseWarning::NotePastModRange { what, cells } => {
            put_u8_f64x2(writer, 19, f64::from(what.0), f64::from(cells.get().get()));
        }
        ParseWarning::VolumeOutOfRange { what, cells } => {
            put_u8_f64x2(writer, 20, f64::from(what.0), f64::from(cells.get().get()));
        }
        ParseWarning::EffectNotPlayed { what, cells } => {
            put_u8_f64x2(writer, 21, f64::from(what.0), f64::from(cells.get().get()));
        }
        ParseWarning::VolumeNotPlayed { what, cells } => {
            put_u8_f64x2(writer, 22, f64::from(what.0), f64::from(cells.get().get()));
        }
        ParseWarning::ImpulseValueOutOfRange { what, value } => {
            writer.put_u8(23);
            encode_file_part(writer, what);
            writer.put_u8(encode_impulse_field(value.field()));
            writer.put_f64_bits(f64::from(value.stated()));
            writer.put_f64_bits(f64::from(value.played()));
        }
        ParseWarning::EnvelopeLoopCut {
            what,
            envelope,
            loop_name,
        } => {
            put_envelope_prefix(writer, 24, what.0.get(), envelope);
            writer.put_u8(encode_loop_name(loop_name));
        }
        ParseWarning::SampleCountOutOfRange { samples } => {
            put_u8_f64(writer, 25, f64::from(samples.get()));
        }
        ParseWarning::PatternRowsOutOfRange { what, rows } => {
            put_u8_f64x2(writer, 26, f64::from(what.0), f64::from(rows.get()));
        }
        ParseWarning::PatternRowLeftOut { what } => put_u8_f64(writer, 27, f64::from(what.0)),
        ParseWarning::CellsPastLastChannel { what, cells } => {
            put_u8_f64x2(writer, 28, f64::from(what.0), f64::from(cells.get().get()));
        }
    }
}

fn encode_xm_refusal(writer: &mut WireWriter, refusal: XmRefusal) {
    match refusal {
        XmRefusal::OldVersion { version } => put_u8_f64(writer, 0, f64::from(version.get())),
        XmRefusal::InvalidHeader { field } => {
            writer.put_u8(1);
            match field {
                XmField::HeaderSize => writer.put_u8(0),
                XmField::Channels => writer.put_u8(1),
                XmField::SongLength => writer.put_u8(2),
                XmField::Patterns => writer.put_u8(3),
                XmField::Instruments => writer.put_u8(4),
                XmField::PatternHeaderSize(p) => put_u8_f64(writer, 5, f64::from(p.0)),
                XmField::PatternRows(p) => put_u8_f64(writer, 6, f64::from(p.0)),
                XmField::InstrumentHeaderSize(i) => put_u8_f64(writer, 7, f64::from(i.0.get())),
                XmField::InstrumentSamples(i) => put_u8_f64(writer, 8, f64::from(i.0.get())),
            }
        }
        XmRefusal::Truncated { what } => {
            writer.put_u8(2);
            encode_file_part(writer, what);
        }
    }
}

fn encode_simple_header(writer: &mut WireWriter, field_tag: u8) {
    writer.put_u8(0);
    writer.put_u8(field_tag);
}

fn encode_simple_truncated(writer: &mut WireWriter, part: FilePart) {
    writer.put_u8(1);
    encode_file_part(writer, part);
}

fn encode_s3m_refusal(writer: &mut WireWriter, refusal: S3mRefusal) {
    match refusal {
        S3mRefusal::InvalidHeader { field } => encode_simple_header(
            writer,
            match field {
                S3mField::FileType => 0,
                S3mField::SampleFormat => 1,
                S3mField::Orders => 2,
                S3mField::Instruments => 3,
            },
        ),
        S3mRefusal::Truncated { what } => encode_simple_truncated(writer, what),
    }
}

fn encode_mtm_refusal(writer: &mut WireWriter, refusal: MtmRefusal) {
    match refusal {
        MtmRefusal::InvalidHeader { field } => encode_simple_header(
            writer,
            match field {
                MtmField::Version => 0,
                MtmField::Orders => 1,
                MtmField::Rows => 2,
                MtmField::Channels => 3,
            },
        ),
        MtmRefusal::Truncated { what } => encode_simple_truncated(writer, what),
    }
}

fn encode_six69_refusal(writer: &mut WireWriter, refusal: Six69Refusal) {
    match refusal {
        Six69Refusal::InvalidHeader { field } => encode_simple_header(
            writer,
            match field {
                Six69Field::SampleLength => 0,
                Six69Field::Orders => 1,
            },
        ),
        Six69Refusal::Truncated { what } => encode_simple_truncated(writer, what),
    }
}

fn encode_stm_refusal(writer: &mut WireWriter, refusal: StmRefusal) {
    match refusal {
        StmRefusal::InvalidHeader { field } => encode_simple_header(
            writer,
            match field {
                StmField::Version => 0,
                StmField::Patterns => 1,
                StmField::GlobalVolume => 2,
                StmField::Instruments => 3,
                StmField::Orders => 4,
            },
        ),
        StmRefusal::Truncated { what } => encode_simple_truncated(writer, what),
    }
}

fn encode_ult_refusal(writer: &mut WireWriter, refusal: UltRefusal) {
    match refusal {
        UltRefusal::InvalidHeader { field } => encode_simple_header(
            writer,
            match field {
                UltField::Version => 0,
                UltField::Orders => 1,
                UltField::Channels => 2,
            },
        ),
        UltRefusal::Truncated { what } => encode_simple_truncated(writer, what),
    }
}

fn encode_far_refusal(writer: &mut WireWriter, refusal: FarRefusal) {
    match refusal {
        FarRefusal::InvalidHeader { field } => encode_simple_header(
            writer,
            match field {
                FarField::FileType => 0,
                FarField::HeaderLength => 1,
                FarField::Orders => 2,
            },
        ),
        FarRefusal::Truncated { what } => encode_simple_truncated(writer, what),
    }
}

fn encode_mod_refusal(writer: &mut WireWriter, refusal: ModRefusal) {
    match refusal {
        ModRefusal::InvalidHeader { field } => encode_simple_header(
            writer,
            match field {
                ModField::Orders => 0,
                ModField::Samples => 1,
            },
        ),
        ModRefusal::Truncated { what } => encode_simple_truncated(writer, what),
    }
}

fn encode_it_refusal(writer: &mut WireWriter, refusal: ItRefusal) {
    match refusal {
        ItRefusal::InvalidHeader { field } => encode_simple_header(
            writer,
            match field {
                ItField::Instruments => 0,
                ItField::Samples => 1,
                ItField::Orders => 2,
            },
        ),
        ItRefusal::Truncated { what } => encode_simple_truncated(writer, what),
    }
}

fn encode_format_refusal(writer: &mut WireWriter, refusal: FormatRefusal) {
    match refusal {
        FormatRefusal::Xm(r) => {
            writer.put_u8(0);
            encode_xm_refusal(writer, r);
        }
        FormatRefusal::S3m(r) => {
            writer.put_u8(1);
            encode_s3m_refusal(writer, r);
        }
        FormatRefusal::Mtm(r) => {
            writer.put_u8(2);
            encode_mtm_refusal(writer, r);
        }
        FormatRefusal::Six69(r) => {
            writer.put_u8(3);
            encode_six69_refusal(writer, r);
        }
        FormatRefusal::Stm(r) => {
            writer.put_u8(4);
            encode_stm_refusal(writer, r);
        }
        FormatRefusal::Ult(r) => {
            writer.put_u8(5);
            encode_ult_refusal(writer, r);
        }
        FormatRefusal::Far(r) => {
            writer.put_u8(6);
            encode_far_refusal(writer, r);
        }
        FormatRefusal::Mod(r) => {
            writer.put_u8(7);
            encode_mod_refusal(writer, r);
        }
        FormatRefusal::It(r) => {
            writer.put_u8(8);
            encode_it_refusal(writer, r);
        }
    }
}

#[must_use]
pub(crate) fn encode_parsed_parts_wire(module: &Module, warnings: &[ParseWarning]) -> Vec<u8> {
    let mut writer = WireWriter::new();
    writer.put_bytes(&MAGIC_PARSED);
    encode_module_body(&mut writer, module);
    writer.put_usize_as_u32(warnings.len());
    for &warning in warnings {
        encode_parse_warning(&mut writer, warning);
    }
    writer.into_vec()
}

fn encode_module_error_body(writer: &mut WireWriter, error: ModuleError) {
    match error {
        ModuleError::TooLarge { bytes } => put_u8_f64(writer, 0, u64_to_f64(bytes.get())),
        ModuleError::UnknownFormat => writer.put_u8(1),
        ModuleError::Refused(refusal) => {
            writer.put_u8(2);
            encode_format_refusal(writer, refusal);
        }
    }
}

#[must_use]
pub(crate) fn encode_module_error_wire(error: ModuleError) -> Vec<u8> {
    let mut writer = WireWriter::new();
    writer.put_bytes(&MAGIC_ERROR);
    encode_module_error_body(&mut writer, error);
    writer.into_vec()
}
