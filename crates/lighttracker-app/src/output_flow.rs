use lighttracker_transport::OutputEvent as OutEv;

use crate::effect::Effect;
use crate::model::{
    LoadIntent as Intent, LoadedState as Loaded, Model, OutputState as Out,
    TransportPlayState as Play,
};

fn apply_output_lost(m: &mut Model, reason: String) {
    m.output = Out::Lost { reason };
    if let Loaded::Ready(r) = &mut m.loaded
        && matches!(r.play, Play::Playing)
    {
        r.play = Play::Suspended {
            resume_seconds: r.pending_seek_secs.unwrap_or(r.view.seconds),
        };
    } else if let Loaded::Loading { then, .. } = &mut m.loaded
        && matches!(*then, Intent::Play)
    {
        *then = Intent::ResumeOnOutput;
    }
}
fn on_output_available(m: &mut Model, fx: &mut Vec<Effect>, rate: u32, ch: u16) {
    m.output = Out::Available {
        sample_rate: rate,
        channels: ch,
    };
    let sound = (m.stereo_separation, m.interpolation, m.mod_filter, m.volume);
    let rep = m.playlist.repeat;
    let play_as = m.play_as;
    let sync = Effect::sync_sound_settings(m);
    match &mut m.loaded {
        Loaded::Empty | Loaded::Failed { .. } => fx.push(sync),
        Loaded::Loading {
            load_id,
            path,
            subsong,
            then,
            ..
        } => {
            if matches!(*then, Intent::ResumeOnOutput) {
                *then = Intent::Play;
            }
            let id = m.next_load_id.bump();
            *load_id = id;
            fx.push(sync);
            fx.push(Effect::prepare_song(
                id,
                path.clone(),
                rate,
                *subsong,
                play_as,
            ));
        }
        Loaded::Ready(r) => {
            r.load_id = m.next_load_id.bump();
            let (seek, auto) = match r.play {
                Play::Suspended { resume_seconds: s } => {
                    r.play = Play::Playing;
                    ((s > 0.0).then_some(s), true)
                }
                Play::Playing | Play::Paused => {
                    let t = r.pending_seek_secs.unwrap_or(r.view.seconds);
                    ((t > 0.0).then_some(t), matches!(r.play, Play::Playing))
                }
                Play::Cued | Play::Ended => {
                    r.play = Play::Cued;
                    r.view = r.initial_view;
                    (None, false)
                }
            };
            r.pending_seek_secs = seek;
            fx.push(Effect::load_ready_song(sound, rep, play_as, r, seek, auto));
        }
    }
}

pub(crate) fn output_event(m: &mut Model, fx: &mut Vec<Effect>, event: OutEv) {
    match event {
        OutEv::Lost { reason } => apply_output_lost(m, reason),
        OutEv::Absent { reason } => match m.output {
            Out::Lost { .. } => m.output = Out::Lost { reason },
            Out::Absent { .. } => m.output = Out::Absent { reason },
            Out::Available { .. } => {
                m.output = Out::Absent { reason };
                if let Loaded::Ready(r) = &mut m.loaded
                    && matches!(r.play, Play::Playing)
                {
                    r.play = Play::Paused;
                } else if let Loaded::Loading { then, .. } = &mut m.loaded
                    && matches!(*then, Intent::Play)
                {
                    *then = Intent::Cue;
                }
            }
        },
        OutEv::Available {
            sample_rate: r,
            channels: c,
        }
        | OutEv::Restored {
            sample_rate: r,
            channels: c,
        } => on_output_available(m, fx, r, c),
    }
}

pub(crate) fn on_seek_seconds(m: &mut Model, fx: &mut Vec<Effect>, target_raw: f64) {
    let avail = m.output.is_available();
    let Loaded::Ready(ref mut r) = m.loaded else {
        return;
    };
    let Some(target) = r.clamp_seconds(target_raw) else {
        return;
    };
    r.pending_seek_secs = None;
    r.view.seconds = target;
    if avail {
        if matches!(r.play, Play::Ended) {
            r.play = Play::Paused;
        }
        fx.push(Effect::seek_time(target));
    } else if matches!(r.play, Play::Cued | Play::Suspended { .. } | Play::Ended) {
        // Paused ensures on_output_available seeks to target instead of resetting Cued/Ended or auto-resuming Suspended.
        r.play = Play::Paused;
    }
}

pub(crate) fn seek_order_row(m: &mut Model, fx: &mut Vec<Effect>, order: usize, row: usize) {
    if m.output.is_available()
        && let Loaded::Ready(ref mut r) = m.loaded
    {
        if matches!(r.play, Play::Ended) {
            r.play = Play::Paused;
        }
        r.pending_seek_secs = None;
        fx.push(Effect::seek_order_row(order, row));
    }
}

pub(crate) fn on_stop(m: &mut Model, fx: &mut Vec<Effect>) {
    match &mut m.loaded {
        Loaded::Loading {
            then,
            resume_at_secs: res,
            ..
        } => (*then, *res) = (Intent::Cue, 0.0),
        Loaded::Ready(r) => {
            let was_playing = matches!(r.play, Play::Playing);
            r.play = Play::Cued;
            r.pending_seek_secs = None;
            if m.output.is_available() {
                fx.push(Effect::stop_transport(was_playing));
            } else {
                r.view = r.initial_view;
            }
        }
        Loaded::Empty | Loaded::Failed { .. } => {}
    }
}
