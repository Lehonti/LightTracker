use lighttracker_engine::Module;

use crate::wire_tags::{OPT_NONE, OPT_SOME, WireWriter};

pub(crate) fn encode_module_extra(writer: &mut WireWriter, module: &Module) {
    match module.extra_orders() {
        None => writer.put_u8(OPT_NONE),
        Some(extra) => {
            writer.put_u8(OPT_SOME);
            writer.put_f64_slice_from(extra.orders());
            writer.put_f64_slice_from(extra.next_order());
            writer.put_f64_slice_from(extra.jump_targets());
            writer.put_f64_slice_from(extra.file_scan_order());
        }
    }
    match module.message() {
        None => writer.put_u8(OPT_NONE),
        Some(lines) => {
            writer.put_u8(OPT_SOME);
            writer.put_usize_as_u32(lines.len());
            for line in lines {
                writer.put_str(line);
            }
        }
    }
}
