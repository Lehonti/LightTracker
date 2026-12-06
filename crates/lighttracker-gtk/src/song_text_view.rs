use core::fmt;

use glib::object::{Cast, ObjectExt};
use gtk4::prelude::{
    AccessibleExtManual, BoxExt, GtkWindowExt, TextBufferExt, TextBufferExtManual, TextViewExt,
    WidgetExt,
};
use lighttracker_app::{LoadId, LoadedState, Model, SongText};

use crate::actions::{ActionId, detailed_name};

pub(crate) struct SongTextView {
    window: gtk4::Window,
    title: gtk4::Label,
    origin: gtk4::Label,
    text: gtk4::TextView,
    shown_load: Option<LoadId>,
}

impl fmt::Debug for SongTextView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SongTextView")
            .field("visible", &self.window.is_visible())
            .field("shown_load", &self.shown_load)
            .finish_non_exhaustive()
    }
}

fn write_text(buffer: &gtk4::TextBuffer, song: &SongText) {
    buffer.set_text("");
    let heading = buffer
        .create_tag(Some("heading"), &[("weight", &700_i32)])
        .or_else(|| buffer.tag_table().lookup("heading"));
    let mut end = buffer.end_iter();
    let mut part = |title: &str, lines: &[String]| {
        if let Some(ref tag) = heading {
            buffer.insert_with_tags(&mut end, &format!("{title}\n"), &[tag]);
        }
        for line in lines {
            buffer.insert(&mut end, &format!("{line}\n"));
        }
        buffer.insert(&mut end, "\n");
    };
    if !song.message.is_empty() {
        part("Message", &song.message);
    }
    if !song.instruments.is_empty() {
        let width = song
            .instruments
            .iter()
            .map(|instrument| instrument.number.chars().count())
            .max()
            .unwrap_or(2);
        let lines: Vec<String> = song
            .instruments
            .iter()
            .flat_map(|instrument| {
                core::iter::once(format!("{:>width$} {}", instrument.number, instrument.name))
                    .chain(
                        instrument
                            .samples
                            .iter()
                            .map(move |name| format!("{:>width$} {name}", "")),
                    )
            })
            .collect();
        part("Instruments", &lines);
    }
    if !song.notes.is_empty() {
        let notes: Vec<String> = song.notes.iter().map(|note| format!("• {note}")).collect();
        part("Plays otherwise than written", &notes);
    }
    if song.message.is_empty() && song.instruments.is_empty() {
        buffer.insert(
            &mut end,
            "The file names no instrument and holds no message.\n",
        );
    }
}

impl SongTextView {
    #[must_use]
    pub fn new(parent: &gtk4::ApplicationWindow) -> Self {
        let window = gtk4::Window::builder()
            .title("Song text")
            .transient_for(parent)
            .default_width(560)
            .default_height(620)
            .build();
        window.add_css_class("lt-window");
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
        root.add_css_class("song-text");
        let title = gtk4::Label::new(None);
        title.add_css_class("song-title");
        title.set_xalign(0.0);
        title.set_wrap(true);
        let origin = gtk4::Label::new(None);
        origin.add_css_class("muted-text");
        origin.set_xalign(0.0);
        origin.set_wrap(true);
        let text = gtk4::TextView::new();
        text.set_editable(false);
        text.set_cursor_visible(false);
        text.set_monospace(true);
        text.set_wrap_mode(gtk4::WrapMode::WordChar);
        text.add_css_class("song-text-body");
        text.update_property(&[gtk4::accessible::Property::Label("Song text")]);
        let scroller = gtk4::ScrolledWindow::new();
        scroller.set_vexpand(true);
        scroller.set_child(Some(&text));
        root.append(&title);
        root.append(&origin);
        root.append(&scroller);
        window.set_child(Some(&root));

        let shortcuts = gtk4::ShortcutController::new();
        shortcuts.add_shortcut(gtk4::Shortcut::new(
            gtk4::ShortcutTrigger::parse_string("Escape"),
            Some(gtk4::NamedAction::new("window.close")),
        ));
        window.add_controller(shortcuts);
        let owner = parent.downgrade();
        window.connect_close_request(move |_| {
            if let Some(main) = owner.upgrade() {
                let _ = main
                    .upcast_ref::<gtk4::Widget>()
                    .activate_action(detailed_name(ActionId::CloseSongText), None);
            }
            glib::Propagation::Stop
        });
        Self {
            window,
            title,
            origin,
            text,
            shown_load: None,
        }
    }

    #[must_use]
    pub const fn window(&self) -> &gtk4::Window {
        &self.window
    }

    #[must_use]
    pub const fn text(&self) -> &gtk4::TextView {
        &self.text
    }

    #[must_use]
    pub const fn origin(&self) -> &gtk4::Label {
        &self.origin
    }

    pub fn render(&mut self, model: &Model) {
        if let LoadedState::Ready(ref ready) = model.loaded
            && self.shown_load != Some(ready.load_id)
        {
            self.shown_load = Some(ready.load_id);
            let song = &ready.song_text;
            self.window
                .set_title(Some(&format!("Song text — {}", song.title)));
            self.title.set_text(&song.title);
            self.origin.set_text(&song.origin);
            write_text(&self.text.buffer(), song);
        }
        let shown = model.song_text_shown && self.shown_load.is_some();
        if self.window.is_visible() != shown {
            self.window.set_visible(shown);
        }
    }
}
