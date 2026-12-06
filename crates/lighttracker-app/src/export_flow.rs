use std::path::PathBuf;

use crate::effect::Effect;
use crate::model::{DialogId, ExportState as Exp, LoadedState as Loaded, Model};

pub(crate) fn export_requested(m: &mut Model, fx: &mut Vec<Effect>) {
    let Loaded::Ready(ref r) = m.loaded else {
        return;
    };
    if matches!(m.export, Exp::Choosing { .. } | Exp::Exporting { .. }) {
        return;
    }
    let format = m.export_format;
    let (name, source_path, subsong, title) = (
        r.suggested_file_name(format),
        r.path.clone(),
        r.subsong,
        r.title.clone(),
    );
    let dialog_id = m.alloc_dialog_id();
    m.export = Exp::Choosing {
        dialog_id,
        source_path,
        subsong,
        title,
        format,
    };
    fx.push(Effect::open_export_dialog(dialog_id, name, format));
}

pub(crate) fn export_destination_chosen(
    m: &mut Model,
    fx: &mut Vec<Effect>,
    dialog_id: DialogId,
    dest_path: PathBuf,
) {
    let Exp::Choosing {
        dialog_id: a,
        ref source_path,
        subsong,
        format,
        ..
    } = m.export
    else {
        return;
    };
    if dialog_id != a {
        return;
    }
    let (source_path, job_id) = (source_path.clone(), m.alloc_export_job_id());
    m.export = Exp::Exporting {
        job_id,
        dest_path: dest_path.clone(),
        progress: 0.0,
        format,
    };
    fx.push(Effect::export(
        job_id,
        source_path,
        subsong,
        dest_path,
        (m.interpolation, m.mod_filter, m.play_as),
        format,
    ));
}
