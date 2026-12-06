use core::fmt;

use gio::prelude::ListModelExt;
use glib::SignalHandlerId;
use glib::object::{Cast, IsA};
use glib::prelude::{ObjectExt, ToVariant};
use gtk4::prelude::{AccessibleExtManual, BoxExt, ToggleButtonExt, WidgetExt};

use crate::actions::{ActionId, detailed_name};

pub(crate) const COLUMN_GAP: i32 = 2;

// Column 0 = row-number gutter; 1 + ch = channel ch. Uses ListStore to avoid RefCell.
#[derive(Debug, Clone)]
pub(crate) struct ColumnGroups {
    store: gio::ListStore,
}

impl ColumnGroups {
    #[must_use]
    pub(crate) fn new() -> Self {
        let store = gio::ListStore::new::<gtk4::SizeGroup>();
        store.append(&gtk4::SizeGroup::new(gtk4::SizeGroupMode::Horizontal));
        Self { store }
    }

    fn ensure_count(&self, count: usize) {
        let needed = u32::try_from(count).unwrap_or(u32::MAX);
        while self.store.n_items() < needed {
            self.store
                .append(&gtk4::SizeGroup::new(gtk4::SizeGroupMode::Horizontal));
        }
    }

    fn group(&self, col: usize) -> Option<gtk4::SizeGroup> {
        let index = u32::try_from(col).ok()?;
        self.store
            .item(index)
            .and_then(|obj| obj.downcast::<gtk4::SizeGroup>().ok())
    }

    pub(crate) fn add_widget(&self, col: usize, widget: &impl IsA<gtk4::Widget>) {
        self.ensure_count(col.saturating_add(1));
        if let Some(group) = self.group(col) {
            let target = widget.upcast_ref::<gtk4::Widget>();
            if !group.widgets().iter().any(|existing| existing == target) {
                group.add_widget(target);
            }
        }
    }

    pub(crate) fn remove_widget(&self, col: usize, widget: &impl IsA<gtk4::Widget>) {
        if let Some(group) = self.group(col) {
            let target = widget.upcast_ref::<gtk4::Widget>();
            if group.widgets().iter().any(|existing| existing == target) {
                group.remove_widget(target);
            }
        }
    }
}

pub(crate) struct ChannelHeader {
    bar: gtk4::Box,
    gutter: gtk4::Label,
    columns: ColumnGroups,
    toggles: Vec<(gtk4::ToggleButton, SignalHandlerId)>,
    shown_muted: Vec<usize>,
}

impl fmt::Debug for ChannelHeader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChannelHeader")
            .field("channels", &self.toggles.len())
            .field("muted", &self.shown_muted)
            .finish_non_exhaustive()
    }
}

impl ChannelHeader {
    #[must_use]
    pub(crate) fn new(columns: ColumnGroups) -> Self {
        let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, COLUMN_GAP);
        bar.add_css_class("pattern-grid-row");
        bar.add_css_class("channel-bar");
        let gutter = gtk4::Label::new(None);
        gutter.set_xalign(0.0);
        gutter.add_css_class("pattern-row-num");
        gutter.add_css_class("channel-gutter");
        columns.add_widget(0, &gutter);
        bar.append(&gutter);
        Self {
            bar,
            gutter,
            columns,
            toggles: Vec::new(),
            shown_muted: Vec::new(),
        }
    }

    #[must_use]
    pub(crate) const fn bar(&self) -> &gtk4::Box {
        &self.bar
    }

    pub(crate) fn build(&mut self, channels: usize) {
        if self.toggles.len() == channels {
            return;
        }
        for (ch, (toggle, _)) in self.toggles.drain(..).enumerate() {
            self.columns.remove_widget(ch.saturating_add(1), &toggle);
            self.bar.remove(&toggle);
        }
        self.shown_muted.clear();
        self.columns.ensure_count(channels.saturating_add(1));
        for ch in 0..channels {
            let num = ch.saturating_add(1);
            // Label stays "CH 01" when muted so toggles never shift width.
            let toggle = gtk4::ToggleButton::with_label(&format!("CH {num:02}"));
            toggle.add_css_class("channel-mute-btn");
            toggle.set_tooltip_text(Some(&format!("Mute or unmute channel {num}")));
            toggle.update_property(&[gtk4::accessible::Property::Label(&format!(
                "Mute channel {num}"
            ))]);
            let ch_u32 = u32::try_from(ch).unwrap_or(0);
            let handler = toggle.connect_toggled(move |toggle| {
                let _ = toggle.activate_action(
                    detailed_name(ActionId::ToggleChannelMute),
                    Some(&ch_u32.to_variant()),
                );
            });
            self.columns.add_widget(ch.saturating_add(1), &toggle);
            self.bar.append(&toggle);
            self.toggles.push((toggle, handler));
        }
        self.columns.add_widget(0, &self.gutter);
    }

    pub(crate) fn show_muted(&mut self, muted: &[usize]) {
        if self.shown_muted == muted {
            return;
        }
        for (ch, (toggle, handler)) in self.toggles.iter().enumerate() {
            let is_muted = muted.contains(&ch);
            toggle.block_signal(handler);
            toggle.set_active(is_muted);
            toggle.unblock_signal(handler);
            if is_muted {
                toggle.add_css_class("channel-muted");
            } else {
                toggle.remove_css_class("channel-muted");
            }
        }
        self.shown_muted = muted.to_vec();
    }
}
