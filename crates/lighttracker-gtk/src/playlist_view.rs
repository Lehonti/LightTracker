use core::fmt;

use gio::prelude::ListModelExt;
use glib::SignalHandlerId;
use glib::object::Cast;
use glib::prelude::{ObjectExt, ToVariant};
use gtk4::pango::EllipsizeMode;
use gtk4::prelude::{
    AccessibleExtManual, ActionableExt, AdjustmentExt, BoxExt, ListItemExt, WidgetExt,
};
use lighttracker_app::{EntryId, PlaylistEntry, PlaylistState};

use crate::actions::{ActionId, detailed_name};
use crate::slice_rows::{BindCounters, clamped_offset, rows_area};

const VISIBLE_PLAYLIST_ROWS: u32 = 28;

pub(crate) struct PlaylistView {
    root: gtk4::Box,
    header_label: gtk4::Label,
    clear_button: gtk4::Button,
    empty_hint: gtk4::Label,
    list_area: gtk4::Box,
    scrollbar: gtk4::Scrollbar,
    store: gio::ListStore,
    slice: gtk4::SliceListModel,
    vadj: gtk4::Adjustment,
    vadj_handler: SignalHandlerId,
    selection: gtk4::SingleSelection,
    synced_signature: Vec<(EntryId, String)>,
    synced_current: Option<EntryId>,
}

impl fmt::Debug for PlaylistView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlaylistView")
            .field("items", &self.store.n_items())
            .field("synced_current", &self.synced_current)
            .finish_non_exhaustive()
    }
}

fn encode_row(index: usize, entry: &PlaylistEntry, is_current: bool) -> String {
    let flag = if is_current { "1" } else { "0" };
    let num = index.saturating_add(1);
    format!(
        "{}\t{num:02}\t{flag}\t{}",
        entry.id.get(),
        entry.display_name
    )
}

fn decode_row(raw: &str) -> (u64, &str, bool, &str) {
    let mut parts = raw.splitn(4, '\t');
    let id = parts
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let num = parts.next().unwrap_or("");
    let is_current = parts.next() == Some("1");
    let title = parts.next().unwrap_or(raw);
    (id, num, is_current, title)
}

impl PlaylistView {
    #[must_use]
    pub fn new(counters: BindCounters) -> Self {
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        root.add_css_class("sidebar-pane");
        root.set_hexpand(false);
        root.set_width_request(250);

        let top = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let header_label = gtk4::Label::new(Some("Playlist (0)"));
        header_label.set_xalign(0.0);
        header_label.set_hexpand(true);
        header_label.add_css_class("section-title");

        let clear_button = gtk4::Button::with_label("Clear");
        clear_button.set_action_name(Some(detailed_name(ActionId::ClearPlaylist)));
        clear_button.add_css_class("subtle-btn");
        clear_button.set_sensitive(false);

        top.append(&header_label);
        top.append(&clear_button);

        let empty_hint = gtk4::Label::new(Some("No tracks queued yet."));
        empty_hint.set_xalign(0.0);
        empty_hint.add_css_class("muted-text");

        let store = gio::ListStore::new::<gtk4::StringObject>();
        let slice = gtk4::SliceListModel::new(Some(store.clone()), 0, VISIBLE_PLAYLIST_ROWS);
        let selection = gtk4::SingleSelection::new(Some(slice.clone()));
        selection.set_autoselect(false);
        selection.set_can_unselect(true);

        let vadj = gtk4::Adjustment::new(
            0.0,
            0.0,
            f64::from(VISIBLE_PLAYLIST_ROWS),
            1.0,
            12.0,
            f64::from(VISIBLE_PLAYLIST_ROWS),
        );
        let slice_for_vadj = slice.clone();
        let sel_for_vadj = selection.clone();
        let vadj_handler = vadj.connect_value_changed(move |adj| {
            let max_off = (adj.upper() - adj.page_size()).max(0.0);
            let off = clamped_offset(adj.value(), max_off);
            if slice_for_vadj.offset() != off {
                slice_for_vadj.set_offset(off);
                sel_for_vadj.set_selected(gtk4::INVALID_LIST_POSITION);
            }
        });

        let factory = gtk4::SignalListItemFactory::new();
        factory.connect_setup(|_, obj| {
            let Ok(item) = obj.clone().downcast::<gtk4::ListItem>() else {
                return;
            };
            let row_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
            row_box.add_css_class("playlist-row");
            let num_label = gtk4::Label::new(None);
            num_label.add_css_class("row-index");
            num_label.set_width_chars(3);
            num_label.set_xalign(1.0);
            let name_label = gtk4::Label::new(None);
            name_label.set_xalign(0.0);
            name_label.set_hexpand(true);
            name_label.set_ellipsize(EllipsizeMode::End);
            name_label.add_css_class("playlist-name");
            let remove_btn = gtk4::Button::with_label("×");
            remove_btn.add_css_class("row-remove-btn");
            remove_btn.set_tooltip_text(Some("Remove track"));
            remove_btn.update_property(&[gtk4::accessible::Property::Label("Remove track")]);
            remove_btn.set_action_target_value(Some(&0_u64.to_variant()));
            remove_btn.set_action_name(Some(detailed_name(ActionId::RemoveTrack)));
            row_box.append(&num_label);
            row_box.append(&name_label);
            row_box.append(&remove_btn);
            item.set_child(Some(&row_box));
        });

        let on_bind = counters.clone();
        factory.connect_bind(move |_, obj| {
            let Ok(item) = obj.clone().downcast::<gtk4::ListItem>() else {
                return;
            };
            let Some(text_obj) = item
                .item()
                .and_then(|o| o.downcast::<gtk4::StringObject>().ok())
            else {
                return;
            };
            let Some(row_box) = item.child().and_then(|w| w.downcast::<gtk4::Box>().ok()) else {
                return;
            };
            let raw = text_obj.string();
            let (entry_id, num, is_current, name) = decode_row(raw.as_str());
            if let Some(num_lbl) = row_box
                .first_child()
                .and_then(|w| w.downcast::<gtk4::Label>().ok())
            {
                num_lbl.set_text(num);
                if let Some(name_lbl) = num_lbl
                    .next_sibling()
                    .and_then(|w| w.downcast::<gtk4::Label>().ok())
                {
                    name_lbl.set_text(name);
                    if let Some(remove_btn) = name_lbl
                        .next_sibling()
                        .and_then(|w| w.downcast::<gtk4::Button>().ok())
                    {
                        remove_btn.set_action_target_value(Some(&entry_id.to_variant()));
                        remove_btn.update_property(&[gtk4::accessible::Property::Label(&format!(
                            "Remove {name}"
                        ))]);
                    }
                }
            }
            if is_current {
                row_box.add_css_class("playlist-row-active");
            } else {
                row_box.remove_css_class("playlist-row-active");
            }
            on_bind.bound();
        });

        factory.connect_unbind(move |_, _| counters.unbound());

        let list_view = gtk4::ListView::new(Some(selection.clone()), Some(factory));
        list_view.add_css_class("playlist-list");
        list_view.set_single_click_activate(true);
        list_view.connect_activate(|lv, pos| {
            let Some(text_obj) = lv
                .model()
                .and_then(|m| m.item(pos))
                .and_then(|o| o.downcast::<gtk4::StringObject>().ok())
            else {
                return;
            };
            let raw = text_obj.string();
            let (entry_id, _, _, _) = decode_row(raw.as_str());
            if entry_id != 0 {
                let _ = lv.activate_action(
                    detailed_name(ActionId::ChooseTrack),
                    Some(&entry_id.to_variant()),
                );
            }
        });

        let scrolled = gtk4::ScrolledWindow::new();
        scrolled.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::External);
        scrolled.set_vexpand(true);
        scrolled.set_hexpand(true);
        scrolled.set_child(Some(&list_view));

        let (list_area, scrollbar) = rows_area(&scrolled, &vadj);

        root.append(&top);
        root.append(&empty_hint);
        root.append(&list_area);

        Self {
            root,
            header_label,
            clear_button,
            empty_hint,
            list_area,
            scrollbar,
            store,
            slice,
            vadj,
            vadj_handler,
            selection,
            synced_signature: Vec::new(),
            synced_current: None,
        }
    }

    #[must_use]
    pub const fn widget(&self) -> &gtk4::Box {
        &self.root
    }

    #[must_use]
    pub const fn store(&self) -> &gio::ListStore {
        &self.store
    }

    pub fn render(&mut self, playlist: &PlaylistState) {
        let count = playlist.entries.len();
        self.header_label.set_text(&format!("Playlist ({count})"));
        self.clear_button.set_sensitive(count > 0);
        self.empty_hint.set_visible(count == 0);
        self.list_area.set_visible(count > 0);

        let same_entries = self.synced_signature.len() == count
            && self
                .synced_signature
                .iter()
                .zip(playlist.entries.iter())
                .all(|((id, name), entry)| *id == entry.id && name == &entry.display_name);

        let entries_changed = !same_entries;
        let current_changed = self.synced_current != playlist.current;

        if entries_changed {
            let objects: Vec<gtk4::StringObject> = playlist
                .entries
                .iter()
                .enumerate()
                .map(|(idx, entry)| {
                    let is_cur = playlist.current == Some(entry.id);
                    gtk4::StringObject::new(&encode_row(idx, entry, is_cur))
                })
                .collect();
            self.store.splice(0, self.store.n_items(), &objects);
            self.synced_signature = playlist
                .entries
                .iter()
                .map(|e| (e.id, e.display_name.clone()))
                .collect();
            self.synced_current = playlist.current;
        } else if current_changed {
            if let Some(old_id) = self.synced_current
                && let Some(idx) = playlist.index_of(old_id)
                && let (Ok(pos), Some(entry)) = (u32::try_from(idx), playlist.entries.get(idx))
            {
                let item = gtk4::StringObject::new(&encode_row(idx, entry, false));
                self.store.splice(pos, 1, &[item]);
            }
            if let Some(new_id) = playlist.current
                && let Some(idx) = playlist.index_of(new_id)
                && let (Ok(pos), Some(entry)) = (u32::try_from(idx), playlist.entries.get(idx))
            {
                let item = gtk4::StringObject::new(&encode_row(idx, entry, true));
                self.store.splice(pos, 1, &[item]);
            }
            self.synced_current = playlist.current;
        }

        let total = self.store.n_items();
        self.scrollbar.set_visible(total > VISIBLE_PLAYLIST_ROWS);
        let upper = f64::from(total.max(VISIBLE_PLAYLIST_ROWS));
        let max_offset = total.saturating_sub(VISIBLE_PLAYLIST_ROWS);
        let mut offset = self.slice.offset().min(max_offset);

        if let Some(idx) = playlist.current_index()
            && let Ok(pos) = u32::try_from(idx)
        {
            if (entries_changed || current_changed)
                && (pos < offset || pos >= offset.saturating_add(16))
            {
                offset = pos.saturating_sub(4).min(max_offset);
            }
            if self.slice.offset() != offset {
                self.slice.set_offset(offset);
            }
            let target_sel = if pos >= offset && pos < offset.saturating_add(VISIBLE_PLAYLIST_ROWS)
            {
                pos.saturating_sub(offset)
            } else {
                gtk4::INVALID_LIST_POSITION
            };
            if self.selection.selected() != target_sel {
                self.selection.set_selected(target_sel);
            }
        } else {
            if self.slice.offset() != offset {
                self.slice.set_offset(offset);
            }
            if self.selection.selected() != gtk4::INVALID_LIST_POSITION {
                self.selection.set_selected(gtk4::INVALID_LIST_POSITION);
            }
        }

        self.vadj.block_signal(&self.vadj_handler);
        self.vadj.set_upper(upper);
        self.vadj.set_value(f64::from(offset));
        self.vadj.unblock_signal(&self.vadj_handler);
    }
}
