use core::fmt;

use glib::SignalHandlerId;
use glib::object::Cast;
use glib::prelude::{ObjectExt, ToVariant};
use gtk4::gdk;
use gtk4::prelude::{AccessibleExt, AccessibleExtManual, BoxExt, ToggleButtonExt, WidgetExt};

use crate::actions::{ActionId, detailed_name};

pub(crate) struct ChoiceGroupSpec {
    pub(crate) caption: &'static str,
    pub(crate) spacing: i32,
    pub(crate) homogeneous: bool,
    pub(crate) action: ActionId,
    pub(crate) hint: Option<&'static str>,
}

fn install_arrow_choice(modes: &gtk4::Box) {
    let keys = gtk4::EventControllerKey::new();
    let group = modes.downgrade();
    keys.connect_key_pressed(move |_, key, _, held| {
        let step: isize = if key == gdk::Key::Left {
            -1
        } else if key == gdk::Key::Right {
            1
        } else {
            return glib::Propagation::Proceed;
        };
        let Some(group) = group.upgrade() else {
            return glib::Propagation::Proceed;
        };
        if !held.is_empty() {
            return glib::Propagation::Proceed;
        }
        let toggles: Vec<gtk4::Widget> =
            core::iter::successors(group.first_child(), gtk4::Widget::next_sibling).collect();
        let Some(at) = toggles.iter().position(WidgetExt::has_focus) else {
            return glib::Propagation::Proceed;
        };
        let count = toggles.len().cast_signed();
        let next = (at.cast_signed() + step).rem_euclid(count).cast_unsigned();
        if let Some(toggle) = toggles
            .get(next)
            .and_then(|widget| widget.downcast_ref::<gtk4::ToggleButton>())
        {
            toggle.grab_focus();
            toggle.set_active(true);
        }
        glib::Propagation::Stop
    });
    modes.add_controller(keys);
}

pub(crate) struct ChoiceGroup<T: Copy + PartialEq + 'static> {
    root: gtk4::Box,
    caption: &'static str,
    name_of: fn(T) -> &'static str,
    choices: Vec<(T, gtk4::ToggleButton, SignalHandlerId)>,
}

impl<T: Copy + PartialEq + 'static> fmt::Debug for ChoiceGroup<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let pressed = self
            .choices
            .iter()
            .find(|(_, button, _)| button.is_active())
            .map(|(item, _, _)| (self.name_of)(*item));
        f.debug_struct("ChoiceGroup")
            .field("caption", &self.caption)
            .field("pressed", &pressed)
            .finish_non_exhaustive()
    }
}

impl<T: Copy + PartialEq + 'static> ChoiceGroup<T> {
    pub(crate) fn new(
        spec: &ChoiceGroupSpec,
        items: &[T],
        label_of: impl Fn(T) -> &'static str,
        tooltip_of: impl Fn(T) -> String,
        action_value_of: fn(T) -> &'static str,
    ) -> Self {
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, spec.spacing);
        let caption = gtk4::Label::new(Some(spec.caption));
        caption.add_css_class("control-label");
        caption.set_xalign(0.0);
        let modes = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        modes.add_css_class("linked");
        if spec.homogeneous {
            modes.set_homogeneous(true);
        }
        modes.set_accessible_role(gtk4::AccessibleRole::Group);
        modes.update_property(&[gtk4::accessible::Property::Label(spec.caption)]);

        let action = spec.action;
        let mut choices = Vec::with_capacity(items.len());
        for &item in items {
            let button = gtk4::ToggleButton::with_label(label_of(item));
            button.add_css_class("mode-btn");
            if !spec.homogeneous {
                button.set_hexpand(true);
            }
            button.set_tooltip_text(Some(&tooltip_of(item)));
            if let Some((_, leader, _)) = choices.first() {
                button.set_group(Some(leader));
            }
            let handler = button.connect_toggled(move |button| {
                if button.is_active() {
                    let _ = button.activate_action(
                        detailed_name(action),
                        Some(&action_value_of(item).to_variant()),
                    );
                }
            });
            modes.append(&button);
            choices.push((item, button, handler));
        }
        install_arrow_choice(&modes);
        root.append(&caption);
        root.append(&modes);
        if let Some(hint_text) = spec.hint {
            let hint = gtk4::Label::new(Some(hint_text));
            hint.add_css_class("control-hint");
            hint.set_xalign(0.0);
            hint.set_wrap(true);
            hint.set_max_width_chars(30);
            root.append(&hint);
        }
        Self {
            root,
            caption: spec.caption,
            name_of: action_value_of,
            choices,
        }
    }

    #[must_use]
    pub(crate) const fn widget(&self) -> &gtk4::Box {
        &self.root
    }

    #[must_use]
    pub(crate) fn choices(&self) -> Vec<(T, gtk4::ToggleButton)> {
        self.choices
            .iter()
            .map(|(item, button, _)| (*item, button.clone()))
            .collect()
    }

    pub(crate) fn render(&self, current: T) {
        for (item, button, handler) in &self.choices {
            let pressed = *item == current;
            if button.is_active() != pressed {
                button.block_signal(handler);
                button.set_active(pressed);
                button.unblock_signal(handler);
            }
        }
    }
}
