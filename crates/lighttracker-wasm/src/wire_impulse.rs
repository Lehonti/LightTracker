use lighttracker_engine::{
    DuplicateAction, DuplicateCheck, FilterMacro, Impulse, ImpulseEnvelope, ImpulseInstrument,
    ImpulsePan, ImpulseVibratoWave, NewNoteAction, PitchEnvelopeTarget,
};

use crate::wire_sample_loop::encode_sample_loop;
use crate::wire_tags::{OPT_NONE, OPT_SOME, WireWriter};

const MACRO_NONE: u8 = 0;
const MACRO_CUTOFF: u8 = 1;
const MACRO_RESONANCE: u8 = 2;

fn put_bool(writer: &mut WireWriter, value: bool) {
    writer.put_u8(u8::from(value));
}

fn put_opt_byte(writer: &mut WireWriter, value: Option<u8>) {
    match value {
        None => writer.put_u8(OPT_NONE),
        Some(value) => {
            writer.put_u8(OPT_SOME);
            writer.put_f64_bits(f64::from(value));
        }
    }
}

fn put_bytes_as_f64(writer: &mut WireWriter, values: &[u8]) {
    for &value in values {
        writer.put_f64_bits(f64::from(value));
    }
}

pub(crate) fn encode_impulse(writer: &mut WireWriter, impulse: Option<&Impulse>) {
    let Some(impulse) = impulse else {
        writer.put_u8(OPT_NONE);
        return;
    };
    writer.put_u8(OPT_SOME);
    let song = impulse.song();
    let flags = song.flags;
    for flag in [
        flags.stereo,
        flags.linear_slides,
        flags.old_effects,
        flags.compatible_gxx,
    ] {
        put_bool(writer, flag);
    }
    put_bytes_as_f64(
        writer,
        &[song.global_volume, song.mix_volume, song.separation],
    );
    for channel in &song.channels {
        put_bytes_as_f64(writer, &[channel.pan.get(), channel.volume]);
        put_bool(writer, channel.enabled);
    }
    for found in song.macros.parametered.iter().chain(&song.macros.fixed) {
        match *found {
            None => writer.put_u8(MACRO_NONE),
            Some(FilterMacro::Cutoff(value)) => {
                writer.put_u8(MACRO_CUTOFF);
                put_opt_byte(writer, value);
            }
            Some(FilterMacro::Resonance(value)) => {
                writer.put_u8(MACRO_RESONANCE);
                put_opt_byte(writer, value);
            }
        }
    }
    writer.put_usize_as_u32(impulse.samples().len());
    for sample in impulse.samples() {
        let parts = sample.parts();
        writer.put_f64_bits(f64::from(parts.global_volume));
        put_opt_byte(writer, parts.pan.map(ImpulsePan::get));
        encode_sample_loop(writer, parts.sustain_loop);
        let vibrato = parts.auto_vibrato;
        writer.put_u8(match vibrato.wave {
            ImpulseVibratoWave::Sine => 0,
            ImpulseVibratoWave::RampDown => 1,
            ImpulseVibratoWave::Square => 2,
            ImpulseVibratoWave::Random => 3,
            ImpulseVibratoWave::RampUp => 4,
        });
        put_bytes_as_f64(writer, &[vibrato.speed, vibrato.depth, vibrato.rate]);
    }
    match impulse.instruments() {
        None => writer.put_u8(OPT_NONE),
        Some(slots) => {
            writer.put_u8(OPT_SOME);
            writer.put_usize_as_u32(slots.len());
            for slot in slots {
                match slot {
                    None => writer.put_u8(OPT_NONE),
                    Some(instrument) => {
                        writer.put_u8(OPT_SOME);
                        encode_instrument(writer, instrument);
                    }
                }
            }
        }
    }
}

fn encode_instrument(writer: &mut WireWriter, instrument: &ImpulseInstrument) {
    let parts = instrument.parts();
    writer.put_str(&parts.name);
    writer.put_u8(match parts.new_note_action {
        NewNoteAction::Cut => 0,
        NewNoteAction::Continue => 1,
        NewNoteAction::NoteOff => 2,
        NewNoteAction::NoteFade => 3,
    });
    writer.put_u8(match parts.duplicate_check {
        DuplicateCheck::Off => 0,
        DuplicateCheck::Note => 1,
        DuplicateCheck::Sample => 2,
        DuplicateCheck::Instrument => 3,
    });
    writer.put_u8(match parts.duplicate_action {
        DuplicateAction::Cut => 0,
        DuplicateAction::NoteOff => 1,
        DuplicateAction::NoteFade => 2,
    });
    writer.put_f64_bits(f64::from(parts.fadeout));
    writer.put_f64_bits(f64::from(parts.pitch_pan_separation));
    put_bytes_as_f64(writer, &[parts.pitch_pan_center, parts.global_volume]);
    put_opt_byte(writer, parts.pan.map(ImpulsePan::get));
    put_bytes_as_f64(writer, &[parts.volume_swing, parts.pan_swing]);
    put_opt_byte(writer, parts.filter_cutoff);
    put_opt_byte(writer, parts.filter_resonance);
    writer.put_usize_as_u32(parts.keyboard.len().saturating_mul(2));
    for key in &parts.keyboard {
        writer.put_u8(key.note);
        writer.put_u8(key.sample);
    }
    for envelope in [
        &parts.volume_envelope,
        &parts.pan_envelope,
        &parts.pitch_envelope,
    ] {
        encode_envelope(writer, envelope.as_ref());
    }
    writer.put_u8(match parts.pitch_envelope_target {
        PitchEnvelopeTarget::Pitch => 0,
        PitchEnvelopeTarget::FilterCutoff => 1,
    });
}

fn encode_envelope(writer: &mut WireWriter, envelope: Option<&ImpulseEnvelope>) {
    let Some(envelope) = envelope else {
        writer.put_u8(OPT_NONE);
        return;
    };
    writer.put_u8(OPT_SOME);
    writer.put_usize_as_u32(envelope.nodes().len());
    for node in envelope.nodes() {
        writer.put_f64_bits(f64::from(node.tick));
        writer.put_f64_bits(f64::from(node.value.get()));
    }
    put_bool(writer, envelope.enabled());
    for span in [envelope.loop_range(), envelope.sustain_loop()] {
        match span {
            None => writer.put_u8(OPT_NONE),
            Some(span) => {
                writer.put_u8(OPT_SOME);
                put_bytes_as_f64(writer, &[span.start(), span.end()]);
            }
        }
    }
    put_bool(writer, envelope.carry());
}
