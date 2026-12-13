//! The Sound panel: which device plays and records, their volumes, and per-app volume.
//!
//! Changes take effect right away; there is nothing to save. The page follows the sound server
//! live (through `pactl subscribe`), so a headset plugged in or an app starting to play shows up
//! without reopening it.

use std::cell::{Cell, RefCell};
use std::ffi::OsStr;
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gio, glib};
use newt_settings::sound::{self, Device, Snapshot, Stream, Target};

type Updater = Box<dyn Fn(&Snapshot)>;

struct Panel {
    page: adw::PreferencesPage,
    groups: RefCell<Vec<adw::PreferencesGroup>>,
    toasts: adw::ToastOverlay,
    /// True while the panel itself sets widgets, so those changes aren't sent back.
    building: Cell<bool>,
    /// What the page was last built from; see `Snapshot::shape`.
    shape: RefCell<String>,
    /// Put new volumes and mutes into the existing rows.
    updaters: RefCell<Vec<Updater>>,
    /// When the user last moved a control. Refreshes wait until they stop, so a slider being
    /// dragged isn't pulled back by the events its own changes cause.
    touched: Cell<Option<Instant>>,
    refresh_pending: Cell<bool>,
}

pub fn page(
    toasts: &adw::ToastOverlay,
    window_active: impl Fn(Box<dyn Fn()>),
) -> adw::PreferencesPage {
    let panel = Rc::new(Panel {
        page: adw::PreferencesPage::new(),
        groups: RefCell::default(),
        toasts: toasts.clone(),
        building: Cell::new(false),
        shape: RefCell::default(),
        updaters: RefCell::default(),
        touched: Cell::new(None),
        refresh_pending: Cell::new(false),
    });
    refresh(&panel);
    watch(&panel);
    let p = panel.clone();
    window_active(Box::new(move || schedule(&p)));
    panel.page.clone()
}

/// Follows `pactl subscribe` and refreshes on device and stream events. Restarts it if the sound
/// server goes away (e.g. restarted).
fn watch(panel: &Rc<Panel>) {
    let panel = panel.clone();
    glib::spawn_future_local(async move {
        loop {
            if let Ok(proc) = gio::Subprocess::newv(
                &[OsStr::new("pactl"), OsStr::new("subscribe")],
                gio::SubprocessFlags::STDOUT_PIPE,
            ) {
                let lines =
                    gio::DataInputStream::new(&proc.stdout_pipe().expect("stdout is piped"));
                while let Ok(Some(line)) =
                    lines.read_line_utf8_future(glib::Priority::DEFAULT).await
                {
                    if sound::is_relevant_event(&line) {
                        schedule(&panel);
                    }
                }
                proc.force_exit();
                schedule(&panel);
            }
            glib::timeout_future(Duration::from_secs(3)).await;
        }
    });
}

/// Refreshes soon, once a burst of events has passed.
fn schedule(panel: &Rc<Panel>) {
    if panel.refresh_pending.replace(true) {
        return;
    }
    let panel = panel.clone();
    glib::timeout_add_local_once(Duration::from_millis(150), move || {
        panel.refresh_pending.set(false);
        if panel
            .touched
            .get()
            .is_some_and(|t| t.elapsed() < Duration::from_millis(500))
        {
            schedule(&panel);
        } else {
            refresh(&panel);
        }
    });
}

fn refresh(panel: &Rc<Panel>) {
    let snap = sound::query();
    let shape = match &snap {
        Ok(s) => s.shape(),
        Err(e) => format!("error: {e}"),
    };
    if *panel.shape.borrow() == shape {
        if let Ok(snap) = &snap {
            panel.building.set(true);
            for u in panel.updaters.borrow().iter() {
                u(snap);
            }
            panel.building.set(false);
        }
        return;
    }
    *panel.shape.borrow_mut() = shape;

    let focused = crate::focus::focused_name(&panel.page);
    for g in panel.groups.borrow_mut().drain(..) {
        panel.page.remove(&g);
    }
    panel.updaters.borrow_mut().clear();
    panel.building.set(true);
    let groups = match &snap {
        Ok(snap) => build_groups(panel, snap),
        Err(e) => vec![message_group("Could not reach the sound server", e)],
    };
    for g in &groups {
        panel.page.add(g);
    }
    *panel.groups.borrow_mut() = groups;
    panel.building.set(false);
    crate::focus::restore(&panel.page, focused);
}

/// Runs a change the user asked for, and says so if it failed.
fn act(panel: &Rc<Panel>, result: Result<(), String>) {
    panel.touched.set(Some(Instant::now()));
    if let Err(e) = result {
        panel.toasts.add_toast(
            adw::Toast::builder()
                .title(glib::markup_escape_text(&e))
                .timeout(6)
                .build(),
        );
        schedule(panel);
    }
}

fn message_group(title: &str, body: &str) -> adw::PreferencesGroup {
    let g = adw::PreferencesGroup::new();
    g.add(
        &adw::ActionRow::builder()
            .title(glib::markup_escape_text(title))
            .subtitle(glib::markup_escape_text(body))
            .subtitle_lines(0)
            .css_classes(["missing"])
            .build(),
    );
    g
}

fn plain_row(title: &str, subtitle: &str) -> adw::ActionRow {
    adw::ActionRow::builder()
        .title(title)
        .subtitle(subtitle)
        .subtitle_lines(0)
        .use_markup(false)
        .build()
}

fn build_groups(panel: &Rc<Panel>, snap: &Snapshot) -> Vec<adw::PreferencesGroup> {
    vec![
        device_group(panel, snap, Target::Output),
        device_group(panel, snap, Target::Input),
        streams_group(panel, snap, Target::Playing),
        streams_group(panel, snap, Target::Recording),
    ]
}

struct Words {
    group: &'static str,
    choose: &'static str,
    volume: &'static str,
    mute: &'static str,
    none: &'static str,
    key: &'static str,
}

fn words(target: Target) -> Words {
    if target == Target::Output {
        Words {
            group: "Output",
            choose: "Play sound through",
            volume: "Volume",
            mute: "Mute",
            none: "No speakers or headphones found.",
            key: "out",
        }
    } else {
        Words {
            group: "Input",
            choose: "Record sound from",
            volume: "Microphone volume",
            mute: "Mute microphone",
            none: "No microphone found.",
            key: "in",
        }
    }
}

fn device_group(panel: &Rc<Panel>, snap: &Snapshot, target: Target) -> adw::PreferencesGroup {
    let w = words(target);
    let g = adw::PreferencesGroup::builder().title(w.group).build();
    let (list, current) = if target == Target::Output {
        (&snap.outputs, snap.default_output())
    } else {
        (&snap.inputs, snap.default_input())
    };
    let Some(current) = current else {
        g.add(&plain_row(w.none, ""));
        return g;
    };

    if list.len() > 1 {
        let names: Vec<&str> = list.iter().map(|d| d.description.as_str()).collect();
        let row = adw::ComboRow::builder()
            .title(w.choose)
            .model(&gtk::StringList::new(&names))
            .selected(
                list.iter()
                    .position(|d| d.name == current.name)
                    .unwrap_or(0) as u32,
            )
            .build();
        row.set_widget_name(&format!("{}:device", w.key));
        let p = panel.clone();
        let devices: Vec<String> = list.iter().map(|d| d.name.clone()).collect();
        row.connect_selected_notify(move |row| {
            if p.building.get() {
                return;
            }
            if let Some(name) = devices.get(row.selected() as usize) {
                act(&p, sound::set_default(target, name));
                schedule(&p);
            }
        });
        g.add(&row);
    } else {
        g.add(&plain_row(w.choose, &current.description));
    }

    if current.ports.len() > 1 {
        let names: Vec<&str> = current
            .ports
            .iter()
            .map(|p| p.description.as_str())
            .collect();
        let row = adw::ComboRow::builder()
            .title("Connector")
            .model(&gtk::StringList::new(&names))
            .selected(
                current
                    .ports
                    .iter()
                    .position(|p| Some(&p.name) == current.active_port.as_ref())
                    .unwrap_or(0) as u32,
            )
            .build();
        row.set_widget_name(&format!("{}:port", w.key));
        let p = panel.clone();
        let device = current.name.clone();
        let ports: Vec<String> = current.ports.iter().map(|p| p.name.clone()).collect();
        row.connect_selected_notify(move |row| {
            if p.building.get() {
                return;
            }
            if let Some(port) = ports.get(row.selected() as usize) {
                act(&p, sound::set_port(target, &device, port));
            }
        });
        g.add(&row);
    }

    let name = current.name.clone();
    let lookup = move |s: &Snapshot| {
        s.device(target, &name)
            .map(|d: &Device| (d.volume, d.muted))
    };
    g.add(&volume_row(
        panel,
        w.volume,
        &format!("{}:volume", w.key),
        current.volume,
        lookup.clone(),
        {
            let name = current.name.clone();
            move |v| sound::set_volume(target, &name, v)
        },
    ));

    let mute = adw::SwitchRow::builder()
        .title(w.mute)
        .active(current.muted)
        .build();
    mute.set_widget_name(&format!("{}:mute", w.key));
    let p = panel.clone();
    let name = current.name.clone();
    mute.connect_active_notify(move |row| {
        if !p.building.get() {
            act(&p, sound::set_mute(target, &name, row.is_active()));
        }
    });
    let m = mute.clone();
    panel.updaters.borrow_mut().push(Box::new(move |s| {
        if let Some((_, muted)) = lookup(s) {
            m.set_active(muted);
        }
    }));
    g.add(&mute);
    g
}

/// A row with a volume slider (0 to 100 percent, 5 per arrow key) and the percentage as text.
fn volume_row(
    panel: &Rc<Panel>,
    title: &str,
    widget_name: &str,
    volume: u32,
    lookup: impl Fn(&Snapshot) -> Option<(u32, bool)> + 'static,
    set: impl Fn(u32) -> Result<(), String> + 'static,
) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(title)
        .use_markup(false)
        .build();
    // Tab goes straight to the slider, not to the row around it first.
    row.set_focusable(false);
    let (scale, label) = slider(panel, title, widget_name, volume, set);
    row.add_suffix(&scale);
    row.add_suffix(&label);
    let (s, l) = (scale.clone(), label.clone());
    panel.updaters.borrow_mut().push(Box::new(move |snap| {
        if let Some((v, _)) = lookup(snap) {
            s.set_value(v.min(100) as f64);
            l.set_label(&format!("{v}%"));
        }
    }));
    row
}

fn slider(
    panel: &Rc<Panel>,
    accessible: &str,
    widget_name: &str,
    volume: u32,
    set: impl Fn(u32) -> Result<(), String> + 'static,
) -> (gtk::Scale, gtk::Label) {
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 100.0, 5.0);
    scale.set_increments(5.0, 10.0);
    scale.set_round_digits(0);
    scale.set_value(volume.min(100) as f64);
    // The same width everywhere, so the sliders line up.
    scale.set_width_request(240);
    scale.set_valign(gtk::Align::Center);
    scale.set_widget_name(widget_name);
    scale.update_property(&[gtk::accessible::Property::Label(accessible)]);
    let label = gtk::Label::builder()
        .label(format!("{volume}%"))
        .width_chars(4)
        .xalign(1.0)
        .css_classes(["numeric", "volume-pct"])
        .build();
    let p = panel.clone();
    let l = label.clone();
    scale.connect_value_changed(move |scale| {
        if p.building.get() {
            return;
        }
        let v = scale.value().round() as u32;
        l.set_label(&format!("{v}%"));
        act(&p, set(v));
    });
    (scale, label)
}

fn streams_group(panel: &Rc<Panel>, snap: &Snapshot, target: Target) -> adw::PreferencesGroup {
    let (title, none, key, streams, devices) = if target == Target::Playing {
        (
            "Apps playing sound",
            "Nothing is playing right now.",
            "play",
            &snap.playing,
            &snap.outputs,
        )
    } else {
        (
            "Apps using the microphone",
            "No app is recording right now.",
            "rec",
            &snap.recording,
            &snap.inputs,
        )
    };
    let g = adw::PreferencesGroup::builder().title(title).build();
    if streams.is_empty() {
        g.add(&plain_row(none, ""));
        return g;
    }
    for s in streams {
        stream_rows(panel, &g, s, target, key, devices);
    }
    g
}

fn stream_rows(
    panel: &Rc<Panel>,
    g: &adw::PreferencesGroup,
    s: &Stream,
    target: Target,
    key: &str,
    devices: &[Device],
) {
    let id = s.index.to_string();
    let row = plain_row(&s.app, if s.media == s.app { "" } else { &s.media });
    row.set_focusable(false);
    let (scale, label) = slider(
        panel,
        &format!("{} volume", s.app),
        &format!("{key}:{id}:volume"),
        s.volume,
        {
            let id = id.clone();
            move |v| sound::set_volume(target, &id, v)
        },
    );
    row.add_suffix(&scale);
    row.add_suffix(&label);

    let mute = gtk::ToggleButton::builder()
        .icon_name("audio-volume-muted-symbolic")
        .active(s.muted)
        .valign(gtk::Align::Center)
        .tooltip_text(format!("Mute {}", s.app))
        .css_classes(["flat", "mute-toggle"])
        .build();
    mute.set_widget_name(&format!("{key}:{id}:mute"));
    mute.update_property(&[gtk::accessible::Property::Label(&format!("Mute {}", s.app))]);
    let p = panel.clone();
    let i = id.clone();
    mute.connect_toggled(move |b| {
        if !p.building.get() {
            act(&p, sound::set_mute(target, &i, b.is_active()));
        }
    });
    row.add_suffix(&mute);

    let index = s.index;
    let (sc, l, m) = (scale.clone(), label.clone(), mute.clone());
    panel.updaters.borrow_mut().push(Box::new(move |snap| {
        if let Some(s) = snap.stream(target, index) {
            sc.set_value(s.volume.min(100) as f64);
            l.set_label(&format!("{}%", s.volume));
            m.set_active(s.muted);
        }
    }));
    g.add(&row);

    // With more than one device, each app can be sent to a different one.
    if devices.len() > 1 {
        let names: Vec<&str> = devices.iter().map(|d| d.description.as_str()).collect();
        let verb = if target == Target::Playing {
            "plays on"
        } else {
            "records from"
        };
        let to = adw::ComboRow::builder()
            .title(format!("{} {verb}", s.app))
            .use_markup(false)
            .model(&gtk::StringList::new(&names))
            .selected(
                devices
                    .iter()
                    .position(|d| d.index == s.device)
                    .unwrap_or(0) as u32,
            )
            .build();
        to.set_widget_name(&format!("{key}:{id}:device"));
        let p = panel.clone();
        let names: Vec<String> = devices.iter().map(|d| d.name.clone()).collect();
        to.connect_selected_notify(move |row| {
            if p.building.get() {
                return;
            }
            if let Some(name) = names.get(row.selected() as usize) {
                act(&p, sound::move_stream(target, index, name));
            }
        });
        g.add(&to);
    }
}
