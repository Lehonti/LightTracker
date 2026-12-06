use std::path::Path;

use glib::object::Cast;
use glib::prelude::ToVariant;
use gtk4::gdk::prelude::PaintableExt;
use gtk4::gsk::prelude::GskRendererExt;
use gtk4::prelude::{
    AccessibleExt, AccessibleExtManual, ActionableExt, BoxExt, NativeExt, SnapshotExt, TextureExt,
    WidgetExt,
};
use lighttracker_engine::read_formats_words;

use crate::actions::{ActionId, detailed_name, key_labels};

pub(crate) fn capture_widget_png(
    window: &impl glib::object::IsA<gtk4::Widget>,
    path: &Path,
) -> Result<(i32, i32), String> {
    let (width, height) = (window.width(), window.height());
    if width <= 0 || height <= 0 {
        return Err(format!(
            "window has non-positive dimensions {width}x{height}"
        ));
    }
    let paintable = gtk4::WidgetPaintable::new(Some(window));
    let snapshot = gtk4::Snapshot::new();
    paintable.snapshot(&snapshot, f64::from(width), f64::from(height));
    let node = snapshot
        .to_node()
        .ok_or_else(|| String::from("window snapshot produced empty render node"))?;
    let renderer = window
        .native()
        .and_then(|n| n.renderer())
        .ok_or_else(|| String::from("window has no realized GSK renderer"))?;
    #[expect(
        clippy::as_conversions,
        reason = "positive i32 widget dimensions convert cleanly to f32 graphene viewport bounds"
    )]
    let viewport = gtk4::graphene::Rect::new(0.0, 0.0, width as f32, height as f32);
    let texture = renderer.render_texture(&node, Some(&viewport));
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("failed to create {}: {err}", parent.display()))?;
    }
    texture
        .save_to_png(path)
        .map_err(|err| format!("failed to save PNG {}: {err}", path.display()))?;
    Ok((width, height))
}

fn label(text: &str, css: &str, left: bool) -> gtk4::Label {
    let l = gtk4::Label::new(Some(text));
    l.add_css_class(css);
    if left {
        l.set_xalign(0.0);
    }
    l
}

fn wrapped_label(text: &str, css: &str, left: bool, max_chars: i32) -> gtk4::Label {
    let l = label(text, css, left);
    l.set_wrap(true);
    l.set_max_width_chars(max_chars);
    l
}

fn action_btn(text: &str, action: ActionId, css: &str) -> gtk4::Button {
    let btn = gtk4::Button::with_label(text);
    btn.set_action_name(Some(detailed_name(action)));
    btn.add_css_class(css);
    btn
}

pub(crate) fn nav_arrow_button(
    text: &str,
    action: ActionId,
    name: &str,
    tooltip: &str,
) -> gtk4::Button {
    let button = action_btn(text, action, "subtle-btn");
    button.set_tooltip_text(Some(tooltip));
    button.update_property(&[gtk4::accessible::Property::Label(name)]);
    button
}

pub(crate) fn append_all(parent: &gtk4::Box, children: &[&gtk4::Widget]) {
    for child in children {
        parent.append(*child);
    }
}

pub(crate) struct BannerWidgets {
    pub(crate) root: gtk4::Box,
    pub(crate) label: gtk4::Label,
}

pub(crate) struct LoadingWidgets {
    pub(crate) spinner: gtk4::Spinner,
    pub(crate) file_label: gtk4::Label,
}

pub(crate) struct ReadyWidgets {
    pub(crate) title: gtk4::Label,
    pub(crate) format: gtk4::Label,
    pub(crate) state: gtk4::Label,
    pub(crate) warnings: gtk4::Label,
}

pub(crate) struct FailedWidgets {
    pub(crate) file: gtk4::Label,
    pub(crate) reason: gtk4::Label,
    pub(crate) remove_btn: gtk4::Button,
}

pub(crate) fn build_header(export: &gtk4::Widget) -> (gtk4::Box, gtk4::Button, gtk4::Button) {
    let top_bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    top_bar.add_css_class("top-bar");
    let brand = gtk4::Box::new(gtk4::Orientation::Vertical, 1);
    brand.set_hexpand(true);
    brand.append(&label("LightTracker", "brand-title", true));
    brand.append(&label("Tracker Module Player", "brand-subtitle", true));
    let open_files = action_btn("Open Files", ActionId::OpenFiles, "primary-btn");
    open_files.set_tooltip_text(Some("Open module files (Ctrl+O)"));
    let open_folder = action_btn("Open Folder", ActionId::OpenFolder, "transport-btn");
    open_folder.set_tooltip_text(Some("Open a folder of modules (Ctrl+Shift+O)"));
    append_all(
        &top_bar,
        &[
            brand.upcast_ref(),
            open_files.upcast_ref(),
            open_folder.upcast_ref(),
            export,
        ],
    );
    (top_bar, open_files, open_folder)
}

pub(crate) fn build_banner(btn_label: &str, action: ActionId, btn_class: &str) -> BannerWidgets {
    let root = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    root.set_accessible_role(gtk4::AccessibleRole::Alert);
    root.set_visible(false);
    let text = gtk4::Label::new(None);
    text.set_xalign(0.0);
    text.set_hexpand(true);
    text.set_wrap(true);
    root.append(&text);
    root.append(&action_btn(btn_label, action, btn_class));
    BannerWidgets { root, label: text }
}

fn build_centered_card(css_class: &str) -> (gtk4::Box, gtk4::Box) {
    let wrap = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    wrap.set_valign(gtk4::Align::Center);
    wrap.set_halign(gtk4::Align::Center);
    let card = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    card.add_css_class(css_class);
    wrap.append(&card);
    (wrap, card)
}

pub(crate) fn build_empty_screen() -> gtk4::Box {
    let (wrap, card) = build_centered_card("stage-card");
    card.append(&label("No tracker module loaded", "hero-heading", true));
    let body = format!(
        "Open modules, or drop files or a whole folder into this window, to start playing. LightTracker plays {}.",
        read_formats_words()
    );
    card.append(&wrapped_label(&body, "hero-body", true, 64));
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    let open = action_btn("Open Files", ActionId::OpenFiles, "primary-btn");
    let folder = action_btn("Open Folder", ActionId::OpenFolder, "transport-btn");
    append_all(&row, &[open.upcast_ref(), folder.upcast_ref()]);
    card.append(&row);
    card.append(&wrapped_label(&shortcut_hint(), "muted-text", true, 58));
    wrap
}

const HINTED: [(&[ActionId], &str); 13] = [
    (&[ActionId::OpenFiles], "Open files"),
    (&[ActionId::OpenFolder], "Open folder"),
    (&[ActionId::TogglePlayPause], "Play/Pause"),
    (&[ActionId::Stop], "Stop"),
    (&[ActionId::Next, ActionId::Previous], "Next/Previous"),
    (&[ActionId::PreviousOrder, ActionId::NextOrder], "Order"),
    (&[ActionId::PreviousSubsong, ActionId::NextSubsong], "Song"),
    (&[ActionId::CycleRepeat], "Repeat"),
    (&[ActionId::CycleInterpolation], "Interpolation"),
    (&[ActionId::CycleModFilter], "MOD filter"),
    (&[ActionId::CyclePlayAs], "Play as"),
    (&[ActionId::ToggleSongText], "Song text"),
    (&[ActionId::Export], "Export"),
];

fn shortcut_hint() -> String {
    let entries: Vec<String> = HINTED
        .iter()
        .filter_map(|(ids, does)| {
            let keys: Vec<String> = ids.iter().flat_map(|&id| key_labels(id)).collect();
            (!keys.is_empty()).then(|| {
                // Word joiners around `/` and NBSP keep each shortcut entry on one line.
                format!("{} {does}", keys.join("\u{2060}/\u{2060}")).replace(' ', "\u{a0}")
            })
        })
        .collect();
    format!("Shortcuts: {}", entries.join("\u{a0}· "))
}

pub(crate) fn build_loading_screen() -> (gtk4::Box, LoadingWidgets) {
    let (wrap, card) = build_centered_card("stage-card");
    let spinner = gtk4::Spinner::new();
    spinner.set_size_request(36, 36);
    let file_label = label("File: ...", "hero-body", false);
    card.append(&spinner);
    card.append(&label("Loading tracker module...", "hero-heading", false));
    card.append(&file_label);
    card.append(&wrapped_label(
        "Parsing module data and measuring playback length in the background. Window controls remain responsive.",
        "muted-text",
        false,
        54,
    ));
    let widgets = LoadingWidgets {
        spinner,
        file_label,
    };
    (wrap, widgets)
}

pub(crate) fn build_ready_screen(
    pattern_widget: &gtk4::Box,
    subsong_widget: &gtk4::Box,
    order_strip: &gtk4::Box,
) -> (gtk4::Box, ReadyWidgets) {
    let page = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    page.set_vexpand(true);
    page.set_hexpand(true);
    let header = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    header.add_css_class("song-header");
    let title = label("Untitled", "song-title", true);
    title.set_hexpand(true);
    let format = label("Module", "badge", false);
    let state = label("Cued", "badge", false);
    let warnings = label("", "badge", false);
    warnings.add_css_class("badge-warning");
    warnings.set_visible(false);
    let song_text = action_btn("Song text", ActionId::ToggleSongText, "subtle-btn");
    song_text.set_tooltip_text(Some("Message, instrument and sample names (T)"));
    header.append(&title);
    header.append(subsong_widget);
    header.append(&song_text);
    for w in [&format, &state, &warnings] {
        header.append(w);
    }
    page.append(&header);
    page.append(pattern_widget);
    page.append(order_strip);
    let widgets = ReadyWidgets {
        title,
        format,
        state,
        warnings,
    };
    (page, widgets)
}

pub(crate) fn build_failed_screen() -> (gtk4::Box, FailedWidgets) {
    let (wrap, card) = build_centered_card("failed-card");
    let file = label("File: unknown", "hero-body", true);
    let reason = wrapped_label("Reason: unsupported file", "error-detail", true, 56);
    let guidance = wrapped_label(
        "What you can do next: open another tracker file, pick a different track from the playlist on the left, or remove this broken entry.",
        "hero-body",
        true,
        56,
    );
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    row.append(&action_btn(
        "Open Files",
        ActionId::OpenFiles,
        "primary-btn",
    ));
    row.append(&action_btn(
        "Open Folder",
        ActionId::OpenFolder,
        "transport-btn",
    ));
    let remove_btn = gtk4::Button::with_label("Remove Broken Track");
    remove_btn.add_css_class("transport-btn");
    remove_btn.set_action_target_value(Some(&0_u64.to_variant()));
    remove_btn.set_action_name(Some(detailed_name(ActionId::RemoveTrack)));
    row.append(&remove_btn);
    card.append(&label("Could not open module", "hero-heading", true));
    card.append(&file);
    card.append(&reason);
    card.append(&guidance);
    card.append(&row);
    let widgets = FailedWidgets {
        file,
        reason,
        remove_btn,
    };
    (wrap, widgets)
}
