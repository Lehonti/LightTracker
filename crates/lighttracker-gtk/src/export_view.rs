use core::fmt;

use gtk4::prelude::{AccessibleExt, ActionableExt, BoxExt, WidgetExt};
use lighttracker_app::{ExportState, Model};
use lighttracker_engine::{INTERPOLATION_DEFAULT, MOD_FILTER_DEFAULT, PLAY_AS_DEFAULT};

use crate::actions::{ActionId, detailed_name};
use crate::interpolation_view::interpolation_words;
use crate::mod_filter_view::mod_filter_words;

pub(crate) struct ExportView {
    root: gtk4::Box,
    title_label: gtk4::Label,
    stereo_notice_label: gtk4::Label,
    interpolation_note_label: gtk4::Label,
    mod_filter_note_label: gtk4::Label,
    play_as_note_label: gtk4::Label,
    progress_bar: gtk4::ProgressBar,
    cancel_btn: gtk4::Button,
    dismiss_btn: gtk4::Button,
}

impl fmt::Debug for ExportView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExportView")
            .field("visible", &self.root.is_visible())
            .finish_non_exhaustive()
    }
}

fn note_label(css_class: &str) -> gtk4::Label {
    let label = gtk4::Label::new(None);
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.add_css_class(css_class);
    label.set_visible(false);
    label
}

fn render_note(label: &gtk4::Label, text: Option<String>) {
    if let Some(words) = text {
        label.set_text(&words);
        label.set_visible(true);
    } else {
        label.set_visible(false);
    }
}

impl ExportView {
    #[must_use]
    pub fn new() -> Self {
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        root.set_accessible_role(gtk4::AccessibleRole::Status);
        root.add_css_class("export-banner");
        root.set_visible(false);

        let top_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let title_label = gtk4::Label::new(None);
        title_label.set_xalign(0.0);
        title_label.set_hexpand(true);
        title_label.set_wrap(true);
        title_label.add_css_class("export-title");

        let cancel_btn = gtk4::Button::with_label("Cancel Export");
        cancel_btn.set_action_name(Some(detailed_name(ActionId::CancelExport)));
        cancel_btn.add_css_class("subtle-btn");

        let dismiss_btn = gtk4::Button::with_label("Dismiss");
        dismiss_btn.set_action_name(Some(detailed_name(ActionId::DismissExport)));
        dismiss_btn.add_css_class("subtle-btn");

        top_row.append(&title_label);
        top_row.append(&cancel_btn);
        top_row.append(&dismiss_btn);

        let stereo_notice_label = note_label("export-stereo-notice");
        let interpolation_note_label = note_label("export-interpolation-note");
        let mod_filter_note_label = note_label("export-mod-filter-note");
        let play_as_note_label = note_label("export-play-as-note");

        let progress_bar = gtk4::ProgressBar::new();
        progress_bar.set_show_text(true);
        progress_bar.set_visible(false);

        root.append(&top_row);
        root.append(&stereo_notice_label);
        root.append(&interpolation_note_label);
        root.append(&mod_filter_note_label);
        root.append(&play_as_note_label);
        root.append(&progress_bar);

        Self {
            root,
            title_label,
            stereo_notice_label,
            interpolation_note_label,
            mod_filter_note_label,
            play_as_note_label,
            progress_bar,
            cancel_btn,
            dismiss_btn,
        }
    }

    #[must_use]
    pub const fn widget(&self) -> &gtk4::Box {
        &self.root
    }

    pub fn render(&self, model: &Model) {
        let show_stereo_notice = model.export_differs_from_live_stereo();
        if show_stereo_notice {
            let live_pct = model.stereo_separation.as_f64();
            self.stereo_notice_label.set_text(&format!(
                "Export note: exported files are always written at 100% stereo separation (current listening setting: {live_pct:.0}%)."
            ));
        }

        let choosing = matches!(model.export, ExportState::Choosing { .. });
        render_note(
            &self.interpolation_note_label,
            (choosing && model.interpolation != INTERPOLATION_DEFAULT).then(|| {
                let (name, _) = interpolation_words(model.interpolation);
                format!("Export note: the file is read with {name} interpolation, as you listen.")
            }),
        );
        render_note(
            &self.mod_filter_note_label,
            (choosing && model.mod_filter != MOD_FILTER_DEFAULT).then(|| {
                let name = mod_filter_words(model.mod_filter);
                format!(
                    "Export note: MOD files are heard through the {name} filter, as you listen."
                )
            }),
        );
        render_note(
            &self.play_as_note_label,
            (choosing && model.play_as != PLAY_AS_DEFAULT).then(|| {
                String::from("Export note: files are read as OpenMPT plays them, as you listen.")
            }),
        );

        match &model.export {
            ExportState::Idle => {
                self.root.set_visible(false);
                self.stereo_notice_label.set_visible(false);
                self.progress_bar.set_visible(false);
            }
            ExportState::Choosing { title, format, .. } => {
                self.root.set_visible(true);
                self.title_label.set_text(&format!(
                    "Export {} — choose a destination file for \"{title}\"",
                    format.name()
                ));
                self.stereo_notice_label.set_visible(show_stereo_notice);
                self.progress_bar.set_visible(false);
                self.cancel_btn.set_visible(true);
                self.dismiss_btn.set_visible(false);
            }
            ExportState::Exporting {
                dest_path,
                progress,
                format,
                ..
            } => {
                let file_name = dest_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("the file");
                self.root.set_visible(true);
                self.title_label.set_text(&format!(
                    "Exporting {} to {file_name} (48 kHz stereo)...",
                    format.name()
                ));
                self.stereo_notice_label.set_visible(show_stereo_notice);
                self.progress_bar.set_visible(true);
                self.progress_bar.set_fraction(progress.clamp(0.0, 1.0));
                self.progress_bar
                    .set_text(Some(&format!("{:.0}%", progress.clamp(0.0, 1.0) * 100.0)));
                self.cancel_btn.set_visible(true);
                self.dismiss_btn.set_visible(false);
            }
            ExportState::Succeeded { dest_path, format } => {
                let file_name = dest_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("the file");
                self.root.set_visible(true);
                self.title_label.set_text(&format!(
                    "{} export complete: {file_name} (written at 100% stereo separation).",
                    format.name()
                ));
                self.stereo_notice_label.set_visible(show_stereo_notice);
                self.progress_bar.set_visible(false);
                self.cancel_btn.set_visible(false);
                self.dismiss_btn.set_visible(true);
            }
            ExportState::Failed { reason, format } => {
                self.root.set_visible(true);
                self.title_label
                    .set_text(&format!("{} export failed: {reason}", format.name()));
                self.stereo_notice_label.set_visible(show_stereo_notice);
                self.progress_bar.set_visible(false);
                self.cancel_btn.set_visible(false);
                self.dismiss_btn.set_visible(true);
            }
        }
    }
}

impl Default for ExportView {
    fn default() -> Self {
        Self::new()
    }
}
