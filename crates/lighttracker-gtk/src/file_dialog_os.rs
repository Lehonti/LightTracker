use core::cell::RefCell;

use async_channel::Sender;
use gio::prelude::{CancellableExt, FileExt, ListModelExt};
use glib::object::Cast;
use lighttracker_app::{DialogId, Message};
use lighttracker_encoders::ExportFormat;
use lighttracker_engine::READ_FORMATS;

fn is_user_dismissal(err: &glib::Error) -> bool {
    err.matches(gtk4::DialogError::Dismissed) || err.matches(gio::IOErrorEnum::Cancelled)
}

#[derive(Debug, Default)]
pub(crate) struct GtkFileDialogPort {
    active_open: RefCell<Option<gio::Cancellable>>,
    active_export: RefCell<Option<gio::Cancellable>>,
}

impl Drop for GtkFileDialogPort {
    fn drop(&mut self) {
        if let Some(c) = self.active_open.borrow_mut().take() {
            c.cancel();
        }
        if let Some(c) = self.active_export.borrow_mut().take() {
            c.cancel();
        }
    }
}

impl GtkFileDialogPort {
    fn replace_cancellable(slot: &RefCell<Option<gio::Cancellable>>) -> gio::Cancellable {
        let next = gio::Cancellable::new();
        if let Some(prev) = slot.borrow_mut().replace(next.clone()) {
            prev.cancel();
        }
        next
    }

    #[must_use]
    fn build_open_files_dialog() -> gtk4::FileDialog {
        let dialog = gtk4::FileDialog::new();
        dialog.set_title("Open tracker modules");
        let filter = gtk4::FileFilter::new();
        filter.set_name(Some("Tracker modules"));
        for desc in &READ_FORMATS {
            let suffix = desc.extension().trim_start_matches('.');
            filter.add_suffix(suffix);
        }
        let all = gtk4::FileFilter::new();
        all.set_name(Some("All files"));
        all.add_pattern("*");
        let filters = gio::ListStore::new::<gtk4::FileFilter>();
        filters.append(&filter);
        filters.append(&all);
        dialog.set_filters(Some(&filters));
        dialog
    }

    pub fn spawn_open_files(
        &self,
        parent: &gtk4::ApplicationWindow,
        dialog_id: DialogId,
        tx: Sender<Message>,
    ) {
        let dialog = Self::build_open_files_dialog();
        let cancellable = Self::replace_cancellable(&self.active_open);
        dialog.open_multiple(Some(parent), Some(&cancellable), move |result| {
            let msg = match result {
                Ok(model) => {
                    let mut paths = Vec::new();
                    for idx in 0..model.n_items() {
                        if let Some(file) = model
                            .item(idx)
                            .and_then(|obj| obj.downcast::<gio::File>().ok())
                            && let Some(path) = file.path()
                        {
                            paths.push(path);
                        }
                    }
                    if paths.is_empty() {
                        Message::OpenDialogCanceled { dialog_id }
                    } else {
                        Message::OpenDialogPathsChosen { dialog_id, paths }
                    }
                }
                Err(err) => {
                    if !is_user_dismissal(&err) {
                        glib::g_warning!("lighttracker", "open-files dialog failed: {err}");
                    }
                    Message::OpenDialogCanceled { dialog_id }
                }
            };
            let _ = tx.try_send(msg);
        });
    }

    pub fn spawn_open_folder(
        &self,
        parent: &gtk4::ApplicationWindow,
        dialog_id: DialogId,
        tx: Sender<Message>,
    ) {
        let dialog = gtk4::FileDialog::new();
        dialog.set_title("Open folder of tracker modules");
        let cancellable = Self::replace_cancellable(&self.active_open);
        dialog.select_folder(Some(parent), Some(&cancellable), move |result| {
            let msg = match result {
                Ok(file) => match file.path() {
                    Some(path) => Message::OpenDialogPathsChosen {
                        dialog_id,
                        paths: vec![path],
                    },
                    None => Message::OpenDialogCanceled { dialog_id },
                },
                Err(err) => {
                    if !is_user_dismissal(&err) {
                        glib::g_warning!("lighttracker", "open-folder dialog failed: {err}");
                    }
                    Message::OpenDialogCanceled { dialog_id }
                }
            };
            let _ = tx.try_send(msg);
        });
    }

    pub fn spawn_save_export(
        &self,
        parent: &gtk4::ApplicationWindow,
        dialog_id: DialogId,
        suggested_name: String,
        format: ExportFormat,
        tx: Sender<Message>,
    ) {
        let dialog = gtk4::FileDialog::new();
        dialog.set_title(&format!(
            "Export {} (100% stereo separation)",
            format.name()
        ));
        dialog.set_initial_name(Some(&suggested_name));
        let filter = gtk4::FileFilter::new();
        filter.set_name(Some(&format!(
            "{} audio (*{})",
            format.name(),
            format.extension()
        )));
        filter.add_suffix(format.extension().trim_start_matches('.'));
        filter.add_mime_type(format.mime_type());
        let filters = gio::ListStore::new::<gtk4::FileFilter>();
        filters.append(&filter);
        dialog.set_filters(Some(&filters));
        let cancellable = Self::replace_cancellable(&self.active_export);
        dialog.save(Some(parent), Some(&cancellable), move |result| {
            let msg = match result {
                Ok(file) => match file.path() {
                    Some(dest_path) => Message::ExportDestinationChosen {
                        dialog_id,
                        dest_path,
                    },
                    None => Message::ExportDialogCanceled { dialog_id },
                },
                Err(err) => {
                    if !is_user_dismissal(&err) {
                        glib::g_warning!("lighttracker", "export save dialog failed: {err}");
                    }
                    Message::ExportDialogCanceled { dialog_id }
                }
            };
            let _ = tx.try_send(msg);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialog_port_cancels_previous_and_in_flight_cancellables_on_drop() {
        let port = GtkFileDialogPort::default();
        let first = GtkFileDialogPort::replace_cancellable(&port.active_open);
        assert!(!first.is_cancelled());
        let second = GtkFileDialogPort::replace_cancellable(&port.active_open);
        assert!(first.is_cancelled());
        assert!(!second.is_cancelled());
        let export = GtkFileDialogPort::replace_cancellable(&port.active_export);
        drop(port);
        assert!(second.is_cancelled());
        assert!(export.is_cancelled());

        let dismissed = glib::Error::new(gtk4::DialogError::Dismissed, "user closed dialog");
        let failed = glib::Error::new(gtk4::DialogError::Failed, "portal failed");
        assert!(is_user_dismissal(&dismissed));
        assert!(!is_user_dismissal(&failed));
    }
}
