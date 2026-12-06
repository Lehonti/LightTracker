use glib::SignalHandlerId;
use glib::prelude::{ObjectExt, ToVariant};
use gtk4::prelude::{AccessibleExtManual, ActionableExt, BoxExt, WidgetExt};
use lighttracker_app::{ExportState, LoadedState, Model};
use lighttracker_encoders::ExportFormat;

use crate::actions::{ActionId, detailed_name};

#[derive(Debug)]
pub(crate) struct ExportChoice {
    root: gtk4::Box,
    button: gtk4::Button,
    formats: gtk4::DropDown,
    choices: Vec<ExportFormat>,
    handler: SignalHandlerId,
}

impl Default for ExportChoice {
    fn default() -> Self {
        Self::new()
    }
}

fn position(index: usize) -> u32 {
    u32::try_from(index).unwrap_or(gtk4::INVALID_LIST_POSITION)
}

impl ExportChoice {
    #[must_use]
    pub fn new() -> Self {
        let choices = ExportFormat::available();
        let names: Vec<&str> = choices.iter().map(|format| format.name()).collect();
        let formats = gtk4::DropDown::from_strings(&names);
        formats.add_css_class("export-format");
        formats.set_tooltip_text(Some("The format the export writes"));
        formats.update_property(&[gtk4::accessible::Property::Label("Export format")]);
        let button = gtk4::Button::with_label("Export");
        button.set_action_name(Some(detailed_name(ActionId::Export)));
        button.add_css_class("subtle-btn");
        button.set_sensitive(false);
        let root = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        root.add_css_class("linked");
        root.add_css_class("export-choice");
        root.append(&button);
        root.append(&formats);
        let listed = choices.clone();
        let handler = formats.connect_selected_notify(move |formats| {
            let chosen = usize::try_from(formats.selected())
                .ok()
                .and_then(|index| listed.get(index));
            if let Some(format) = chosen {
                let _ = formats.activate_action(
                    detailed_name(ActionId::SetExportFormat),
                    Some(&format.key().to_variant()),
                );
            }
        });
        Self {
            root,
            button,
            formats,
            choices,
            handler,
        }
    }

    #[must_use]
    pub const fn widget(&self) -> &gtk4::Box {
        &self.root
    }

    #[must_use]
    pub const fn button(&self) -> &gtk4::Button {
        &self.button
    }

    #[must_use]
    pub const fn formats(&self) -> &gtk4::DropDown {
        &self.formats
    }

    pub fn render(&self, model: &Model) {
        let format = model.export_format;
        let index = position(
            self.choices
                .iter()
                .position(|&listed| listed == format)
                .unwrap_or(0),
        );
        if self.formats.selected() != index {
            self.formats.block_signal(&self.handler);
            self.formats.set_selected(index);
            self.formats.unblock_signal(&self.handler);
        }
        self.button.set_tooltip_text(Some(&format!(
            "Export the current song as {}: {} (Ctrl+E)",
            format.name(),
            format.line()
        )));
        let can_export = matches!(model.loaded, LoadedState::Ready(_))
            && !matches!(
                model.export,
                ExportState::Choosing { .. } | ExportState::Exporting { .. }
            );
        self.button.set_sensitive(can_export);
    }
}
