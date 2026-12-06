use core::fmt;

use gtk4::prelude::{AccessibleExt, AccessibleExtManual, BoxExt, WidgetExt};
use lighttracker_app::LoadedState;

use crate::actions::ActionId;
use crate::screens::nav_arrow_button;

pub(crate) struct SubsongView {
    root: gtk4::Box,
    previous: gtk4::Button,
    label: gtk4::Label,
    next: gtk4::Button,
}

impl fmt::Debug for SubsongView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SubsongView")
            .field("label", &self.label.text())
            .finish_non_exhaustive()
    }
}

impl SubsongView {
    #[must_use]
    pub fn new() -> Self {
        let root = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        root.add_css_class("subsong-switcher");
        root.set_accessible_role(gtk4::AccessibleRole::Group);
        root.update_property(&[gtk4::accessible::Property::Label("Songs in this file")]);
        root.set_visible(false);
        let previous = nav_arrow_button(
            "‹",
            ActionId::PreviousSubsong,
            "Previous song",
            "Previous song in this file (,)",
        );
        let label = gtk4::Label::new(None);
        label.add_css_class("subsong-label");
        let next = nav_arrow_button(
            "›",
            ActionId::NextSubsong,
            "Next song",
            "Next song in this file (.)",
        );
        root.append(&previous);
        root.append(&label);
        root.append(&next);
        Self {
            root,
            previous,
            label,
            next,
        }
    }

    #[must_use]
    pub const fn widget(&self) -> &gtk4::Box {
        &self.root
    }

    #[must_use]
    pub const fn label(&self) -> &gtk4::Label {
        &self.label
    }

    pub fn render(&self, loaded: &LoadedState) {
        let LoadedState::Ready(ready) = loaded else {
            self.root.set_visible(false);
            return;
        };
        let shown = ready.subsongs > 1;
        self.root.set_visible(shown);
        if shown {
            let place = ready.subsong.saturating_add(1);
            self.label
                .set_text(&format!("Song {place} of {}", ready.subsongs));
            self.previous.set_sensitive(ready.subsong > 0);
            self.next.set_sensitive(place < ready.subsongs);
        }
    }
}

impl Default for SubsongView {
    fn default() -> Self {
        Self::new()
    }
}
