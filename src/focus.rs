//! Keeps keyboard focus on the same control when a page is rebuilt.
//!
//! Controls that should keep focus get a widget name containing ':' (e.g. "DP-1:scale").

use adw::prelude::*;
use gtk::glib;

/// The name of the focused named control inside `page`, if any.
pub fn focused_name(page: &impl IsA<gtk::Widget>) -> Option<glib::GString> {
    page.root()
        .and_then(|r| r.focus())
        .and_then(|w| named_ancestor(&w))
        .map(|w| w.widget_name())
}

/// Focuses the control called `name` inside `page`, if it is still there.
pub fn restore(page: &impl IsA<gtk::Widget>, name: Option<glib::GString>) {
    if let Some(name) = name {
        if let Some(w) = find_named(page.upcast_ref(), &name) {
            w.grab_focus();
        }
    }
}

fn named_ancestor(w: &gtk::Widget) -> Option<gtk::Widget> {
    let mut cur = Some(w.clone());
    while let Some(w) = cur {
        if w.widget_name().contains(':') {
            return Some(w);
        }
        cur = w.parent();
    }
    None
}

fn find_named(root: &gtk::Widget, name: &str) -> Option<gtk::Widget> {
    if root.widget_name() == name {
        return Some(root.clone());
    }
    let mut child = root.first_child();
    while let Some(c) = child {
        if let Some(found) = find_named(&c, name) {
            return Some(found);
        }
        child = c.next_sibling();
    }
    None
}
