//! The Window manager panel: newt-wm's settings, edited in your own config files.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};
use newt_settings::wmconfig::{self, Config, Value};
use newt_settings::wmsettings::{self, Current, Kind, Setting};

struct State {
    config: RefCell<Config>,
    toasts: adw::ToastOverlay,
    /// Re-reads each row from the config; run after every save and when the window regains
    /// focus, so hand edits show up.
    refreshers: RefCell<Vec<Box<dyn Fn()>>>,
}

impl State {
    fn refresh_all(&self) {
        if let Err(e) = self.config.borrow_mut().reload() {
            self.toast(&format!("Could not re-read the config: {e}"));
            return;
        }
        for r in self.refreshers.borrow().iter() {
            r();
        }
    }

    fn toast(&self, msg: &str) {
        let t = adw::Toast::builder().title(glib::markup_escape_text(msg)).timeout(6).build();
        self.toasts.add_toast(t);
    }

    /// Saves one setting. Returns false (and says why) when newt-wm rejects it.
    fn save(&self, setting: &Setting, value: &Value) -> bool {
        let result = (|| {
            let mut config = self.config.borrow_mut();
            config.reload()?;
            let plan = setting.plan(&config, value)?;
            let files: Vec<String> = plan.iter().map(|(f, _)| config.file_name(*f)).collect();
            config.apply(plan)?;
            Ok::<_, wmconfig::Error>(files)
        })();
        match result {
            Ok(files) => {
                if !files.is_empty() {
                    self.toast(&format!("Saved to {}", files.join(", ")));
                }
                for r in self.refreshers.borrow().iter() {
                    r();
                }
                true
            }
            Err(e) => {
                self.toast(&e.to_string());
                self.refresh_all();
                false
            }
        }
    }
}

fn where_set(config: &Config, cur: &Current) -> String {
    match cur.at {
        Some(at) => format!("{}, line {}", config.file_name(at.file), config.line_of(at)),
        None => "Default (not in your config)".into(),
    }
}

fn subtitle(setting: &Setting, config: &Config, cur: &Current) -> String {
    let at = glib::markup_escape_text(&where_set(config, cur));
    if setting.help.is_empty() {
        format!("<tt>{at}</tt>")
    } else {
        format!("{}\n<tt>{at}</tt>", glib::markup_escape_text(setting.help))
    }
}

pub fn page(toasts: &adw::ToastOverlay, window_active: impl Fn(Box<dyn Fn()>)) -> adw::PreferencesPage {
    let prefs = adw::PreferencesPage::new();
    let path = wmconfig::default_path();
    let config = match Config::load(&path) {
        Ok(c) => c,
        Err(e) => {
            let group = adw::PreferencesGroup::new();
            group.add(
                &adw::ActionRow::builder()
                    .title("Could not read your newt-wm config")
                    .subtitle(glib::markup_escape_text(&e.to_string()))
                    .subtitle_lines(0)
                    .css_classes(["missing"])
                    .build(),
            );
            prefs.add(&group);
            return prefs;
        }
    };

    let state = Rc::new(State {
        config: RefCell::new(config),
        toasts: toasts.clone(),
        refreshers: RefCell::new(Vec::new()),
    });

    let intro = adw::PreferencesGroup::builder()
        .description(glib::markup_escape_text(&format!(
            "Changes are saved straight into your config ({}), where each value is set now, and newt-wm applies them at once. Each file you change gets a .bak copy of how it was before.",
            path.display()
        )))
        .build();
    if state.config.borrow().validator.is_none() {
        intro.add(
            &adw::ActionRow::builder()
                .title("newt-wm not found")
                .subtitle("Changes are only checked for typos, not by newt-wm itself.")
                .css_classes(["missing"])
                .build(),
        );
    }
    prefs.add(&intro);

    for group in wmsettings::groups() {
        let g = adw::PreferencesGroup::builder().title(group.title).build();
        for setting in group.settings {
            g.add(&row(&state, Rc::new(setting)));
        }
        prefs.add(&g);
    }

    let s = state.clone();
    window_active(Box::new(move || s.refresh_all()));
    prefs
}

fn row(state: &Rc<State>, setting: Rc<Setting>) -> gtk::Widget {
    let cur = setting.read(&state.config.borrow());
    // Set while the app itself changes a widget, so that change isn't saved back.
    let updating = Rc::new(Cell::new(false));

    let row: adw::PreferencesRow = match &setting.kind {
        Kind::Bool { .. } | Kind::Flag { .. } => {
            let r = adw::SwitchRow::builder().title(setting.title).build();
            r.set_active(cur.value == Value::Bool(true));
            r.connect_active_notify(glib::clone!(
                #[strong] state, #[strong] setting, #[strong] updating,
                move |r| {
                    if !updating.get() {
                        state.save(&setting, &Value::Bool(r.is_active()));
                    }
                }
            ));
            register(state, &setting, &updating, glib::clone!(
                #[weak] r,
                move |cur: &Current| r.set_active(cur.value == Value::Bool(true))
            ));
            r.upcast()
        }
        Kind::Int { .. } | Kind::Float { .. } => {
            let (min, max, step, digits) = match setting.kind {
                Kind::Int { min, max, .. } => (min as f64, max as f64, 1.0, 0),
                Kind::Float { min, max, step, digits, .. } => (min, max, step, digits),
                _ => unreachable!(),
            };
            let adj = gtk::Adjustment::new(as_f64(&cur.value), min, max, step, step * 10.0, 0.0);
            let r = adw::SpinRow::builder().title(setting.title).adjustment(&adj).digits(digits).build();
            // Holding an arrow key would otherwise write the file on every step.
            let pending: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
            adj.connect_value_changed(glib::clone!(
                #[strong] state, #[strong] setting, #[strong] updating,
                move |adj| {
                    if updating.get() {
                        return;
                    }
                    if let Some(id) = pending.borrow_mut().take() {
                        id.remove();
                    }
                    let v = adj.value();
                    let value = match setting.kind {
                        Kind::Int { .. } => Value::Int(v.round() as i64),
                        _ => Value::Float(v),
                    };
                    let (state, setting, p2) = (state.clone(), setting.clone(), pending.clone());
                    *pending.borrow_mut() = Some(glib::timeout_add_local_once(
                        std::time::Duration::from_millis(400),
                        move || {
                            p2.borrow_mut().take();
                            state.save(&setting, &value);
                        },
                    ));
                }
            ));
            register(state, &setting, &updating, glib::clone!(
                #[weak] adj,
                move |cur: &Current| adj.set_value(as_f64(&cur.value))
            ));
            r.upcast()
        }
        Kind::Choice { options, .. } => {
            let options: &'static [(&'static str, &'static str)] = options;
            let labels: Vec<&str> = options.iter().map(|(_, l)| *l).collect();
            let r = adw::ComboRow::builder()
                .title(setting.title)
                .model(&gtk::StringList::new(&labels))
                .build();
            let index_of = move |cur: &Current| match &cur.value {
                Value::Str(s) => options.iter().position(|(v, _)| v == s).unwrap_or(0) as u32,
                _ => 0,
            };
            r.set_selected(index_of(&cur));
            r.connect_selected_notify(glib::clone!(
                #[strong] state, #[strong] setting, #[strong] updating,
                move |r| {
                    if !updating.get() {
                        let v = options[r.selected() as usize].0;
                        state.save(&setting, &Value::Str(v.into()));
                    }
                }
            ));
            register(state, &setting, &updating, glib::clone!(
                #[weak] r,
                move |cur: &Current| r.set_selected(index_of(cur))
            ));
            r.upcast()
        }
        Kind::Color { .. } => {
            let r = adw::ActionRow::builder().title(setting.title).build();
            let button = gtk::ColorDialogButton::builder()
                .dialog(&gtk::ColorDialog::builder().with_alpha(false).build())
                .valign(gtk::Align::Center)
                .build();
            button.update_property(&[gtk::accessible::Property::Label(&format!("Choose {}", setting.title))]);
            let hex = gtk::Label::builder().css_classes(["monospace"]).build();
            let show = glib::clone!(
                #[weak] button, #[weak] hex,
                move |cur: &Current| {
                    if let Value::Str(s) = &cur.value {
                        hex.set_label(s);
                        if let Ok(c) = gdk::RGBA::parse(s.as_str()) {
                            button.set_rgba(&c);
                        }
                    }
                }
            );
            show(&cur);
            button.connect_rgba_notify(glib::clone!(
                #[strong] state, #[strong] setting, #[strong] updating,
                move |b| {
                    if !updating.get() {
                        state.save(&setting, &Value::Str(to_hex(&b.rgba())));
                    }
                }
            ));
            r.add_suffix(&hex);
            r.add_suffix(&button);
            r.set_activatable_widget(Some(&button));
            register(state, &setting, &updating, show);
            r.upcast()
        }
    };

    if let Some(r) = row.downcast_ref::<adw::ActionRow>() {
        r.set_use_markup(true);
        r.set_subtitle_lines(0);
        r.set_subtitle(&subtitle(&setting, &state.config.borrow(), &cur));
    }
    // Keep the "where it's set" line current.
    let r = row.clone();
    let s2 = setting.clone();
    let st = Rc::downgrade(state);
    state.refreshers.borrow_mut().push(Box::new(move || {
        let (Some(state), Some(r)) = (st.upgrade(), r.downcast_ref::<adw::ActionRow>()) else {
            return;
        };
        let config = state.config.borrow();
        r.set_subtitle(&subtitle(&s2, &config, &s2.read(&config)));
    }));
    row.upcast()
}

/// Adds a refresher that puts the config's current value into the widget.
fn register(state: &Rc<State>, setting: &Rc<Setting>, updating: &Rc<Cell<bool>>, apply: impl Fn(&Current) + 'static) {
    let st = Rc::downgrade(state);
    let (setting, updating) = (setting.clone(), updating.clone());
    state.refreshers.borrow_mut().push(Box::new(move || {
        let Some(state) = st.upgrade() else { return };
        let cur = setting.read(&state.config.borrow());
        updating.set(true);
        apply(&cur);
        updating.set(false);
    }));
}

fn as_f64(v: &Value) -> f64 {
    match v {
        Value::Int(i) => *i as f64,
        Value::Float(f) => *f,
        _ => 0.0,
    }
}

fn to_hex(c: &gdk::RGBA) -> String {
    let b = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", b(c.red()), b(c.green()), b(c.blue()))
}
