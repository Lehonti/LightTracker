use lighttracker_engine::SampleLoop;

use crate::wire_tags::{LOOP_FORWARD, LOOP_NONE, LOOP_PINGPONG, WireWriter};

pub(crate) fn encode_sample_loop(writer: &mut WireWriter, loop_: SampleLoop) {
    let (kind, span) = match loop_ {
        SampleLoop::None => (LOOP_NONE, None),
        SampleLoop::Forward(span) => (LOOP_FORWARD, Some(span)),
        SampleLoop::PingPong(span) => (LOOP_PINGPONG, Some(span)),
    };
    writer.put_u8(kind);
    if let Some(span) = span {
        writer.put_f64_bits(f64::from(span.start()));
        writer.put_f64_bits(f64::from(span.length().get()));
    }
}
