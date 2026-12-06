use crate::model::{GainRamp, Sample};
use crate::playback::channel::Channel;
use crate::playback::mix_frame::{MixTarget, run_target_loop};
use crate::playback::offset_decay::OffsetDecayState;
use crate::playback::sample_read::InterpolationMode;
use crate::playback::skip::FilteredVoice;

#[expect(
    clippy::too_many_arguments,
    reason = "voice, sample, target span, ramp, interpolation, and optional click-removal decay state"
)]
pub(super) fn mix_filtered(
    channel: &mut Channel,
    sample: &Sample,
    target: &mut MixTarget<'_>,
    start: usize,
    frames: usize,
    ramp: GainRamp,
    mode: InterpolationMode,
    offset_decay: Option<&mut OffsetDecayState>,
) {
    let steps_every_frame = ramp == GainRamp::WholeTick;
    let mut voice = FilteredVoice::of(channel, sample, mode);
    let (gsl, gsr) = (channel.gain_step_left, channel.gain_step_right);
    let (tl, tr) = (channel.gain_target_left, channel.gain_target_right);
    let (mut gl, mut gr) = (channel.gain_left, channel.gain_right);
    let (mut rf, mut active) = (channel.ramp_frames, channel.active);
    let ended = run_target_loop(target, start, frames, || {
        let (lv, rv, ended) = voice.frame();
        if steps_every_frame || rf > 0 {
            gl += gsl;
            gr += gsr;
            rf = rf.wrapping_sub(1);
        }
        let (ld, rd) = (lv * gl, rv * gr);
        if ended {
            (active, gl, gr, rf) = (false, tl, tr, 0);
            return (ld, rd, true);
        }
        (ld, rd, false)
    });
    if let (Some(od), Some((ef, ld, rd))) = (offset_decay, ended) {
        od.end_voice(frames, ef, (ld, rd), |offset, l, r| {
            if let Some(at) = start.checked_add(offset) {
                target.add_frame(at, l, r);
            }
        });
    }
    voice.store(channel);
    channel.active = active;
    channel.gain_left = gl;
    channel.gain_right = gr;
    channel.ramp_frames = rf;
}
