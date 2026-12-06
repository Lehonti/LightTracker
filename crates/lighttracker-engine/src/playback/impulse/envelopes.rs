use crate::model::{ImpulseEnvelope, ImpulseInstrument, PitchEnvelopeTarget};
use crate::playback::impulse::notes::Voice;
use crate::playback::impulse::state::{
    EnvelopeState, PAN_ENVELOPE, PITCH_ENVELOPE, VOLUME_ENVELOPE,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Shaped {
    // 0..=256 (factor over 256).
    pub(super) volume: Option<i64>,
    // -32..=32.
    pub(super) pan: Option<i64>,
    // -256..=256 (16ths of a semitone).
    pub(super) pitch: Option<i64>,
    // -256..=256 (-256 closes cutoff, +256 leaves unchanged).
    pub(super) filter: Option<i64>,
    pub(super) cut: bool,
}

fn advance(state: &mut EnvelopeState, envelope: &ImpulseEnvelope, held: bool) -> bool {
    if !state.on {
        return false;
    }
    let nodes = envelope.nodes();
    let tick = |node: u8| {
        nodes
            .get(usize::from(node))
            .map_or(0, |point| u32::from(point.tick))
    };
    let last = nodes.last().map_or(0, |point| u32::from(point.tick));
    let position = state.position;
    let (start, end, ended) = match (
        envelope.sustain_loop().filter(|_| held),
        envelope.loop_range(),
    ) {
        (Some(sustain), _) => (tick(sustain.start()), tick(sustain.end()) + 1, false),
        (None, Some(range)) => (tick(range.start()), tick(range.end()) + 1, false),
        (None, None) => (last, last, position > last),
    };
    state.position = if position >= end { start } else { position } + 1;
    ended
}

fn value(envelope: &ImpulseEnvelope, position: u32, range: i64) -> i64 {
    let nodes = envelope.nodes();
    let node = |index: usize| {
        nodes.get(index).map_or((0, 0), |point| {
            (i64::from(point.tick), i64::from(point.value.get()) * 1024)
        })
    };
    let at = nodes
        .iter()
        .take(nodes.len().saturating_sub(1))
        .position(|point| position <= u32::from(point.tick))
        .unwrap_or(nodes.len().saturating_sub(1));
    let (x2, target) = node(at);
    let position = i64::from(position);
    let level = if position >= x2 {
        target
    } else {
        let (x1, from) = at.checked_sub(1).map_or((0, 0), node);
        if x2 > x1 && position > x1 {
            from + (position - x1) * (target - from) / (x2 - x1)
        } else {
            from
        }
    };
    (level.clamp(0, 65_536) * range + 32_768) / 65_536
}

// `position` is pre-incremented by `advance`, so evaluate at `position - 1`.
fn sounding(state: EnvelopeState, envelope: &ImpulseEnvelope, range: i64) -> Option<i64> {
    let position = state.position.checked_sub(1)?;
    (state.on || envelope.enabled()).then(|| value(envelope, position, range))
}

pub(super) fn shape(voice: &mut Voice<'_>, instrument: &ImpulseInstrument) -> Shaped {
    let parts = instrument.parts();
    let held = !voice.state.released;
    let mut shaped = Shaped::default();
    for (index, envelope) in [
        (VOLUME_ENVELOPE, parts.volume_envelope.as_ref()),
        (PAN_ENVELOPE, parts.pan_envelope.as_ref()),
        (PITCH_ENVELOPE, parts.pitch_envelope.as_ref()),
    ] {
        let (Some(envelope), Some(state)) = (envelope, voice.state.envelopes.get_mut(index)) else {
            continue;
        };
        let ended = advance(state, envelope, held);
        let state = *state;
        match index {
            VOLUME_ENVELOPE => {
                if ended {
                    voice.state.note_fade = true;
                    if envelope
                        .nodes()
                        .last()
                        .is_some_and(|point| point.value.get() == 0)
                    {
                        voice.state.fade_volume = 0;
                        shaped.cut = true;
                    }
                }
                shaped.volume = sounding(state, envelope, 256);
            }
            PAN_ENVELOPE => shaped.pan = sounding(state, envelope, 64).map(|swing| swing - 32),
            _ => {
                let bend = sounding(state, envelope, 512).map(|bend| bend - 256);
                match parts.pitch_envelope_target {
                    PitchEnvelopeTarget::Pitch => shaped.pitch = bend,
                    PitchEnvelopeTarget::FilterCutoff => shaped.filter = bend,
                }
            }
        }
    }
    shaped
}
