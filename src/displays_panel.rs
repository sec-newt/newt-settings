//! The Displays panel: monitor resolution, refresh rate, scale, rotation and position.
//!
//! It reads what is really running from newt-wm and saves changes as `output` sections in the
//! config, so they last. Every change asks "Keep these display settings?" and goes back by
//! itself after a countdown, in case the new setting leaves a screen blank.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;
use newt_settings::outputs::{self, Output, TRANSFORMS, logical_size, repack};
use newt_settings::wmconfig::{self, Config, Value};

const REVERT_SECS: u32 = 15;

type Plan = Vec<(usize, String)>;

struct Panel {
    page: adw::PreferencesPage,
    groups: RefCell<Vec<adw::PreferencesGroup>>,
    toasts: adw::ToastOverlay,
    /// True while the panel itself sets widgets, so those changes aren't saved back.
    building: Cell<bool>,
    /// True while a "keep these settings?" question is open.
    confirming: Cell<bool>,
}

pub fn page(toasts: &adw::ToastOverlay, window_active: impl Fn(Box<dyn Fn()>)) -> adw::PreferencesPage {
    let panel = Rc::new(Panel {
        page: adw::PreferencesPage::new(),
        groups: RefCell::default(),
        toasts: toasts.clone(),
        building: Cell::new(false),
        confirming: Cell::new(false),
    });
    rebuild(&panel);
    let p = panel.clone();
    window_active(Box::new(move || {
        if !p.confirming.get() {
            rebuild(&p);
        }
    }));
    panel.page.clone()
}

fn toast(panel: &Panel, msg: &str) {
    panel
        .toasts
        .add_toast(adw::Toast::builder().title(glib::markup_escape_text(msg)).timeout(6).build());
}

/// Rebuilds the page from newt-wm's current state, keeping keyboard focus on the same control.
fn rebuild(panel: &Rc<Panel>) {
    let focused = panel
        .page
        .root()
        .and_then(|r| r.focus())
        .and_then(|w| named_ancestor(&w))
        .map(|w| w.widget_name());

    for g in panel.groups.borrow_mut().drain(..) {
        panel.page.remove(&g);
    }
    panel.building.set(true);
    let groups = build_groups(panel);
    for g in &groups {
        panel.page.add(g);
    }
    *panel.groups.borrow_mut() = groups;
    panel.building.set(false);

    if let Some(name) = focused {
        if let Some(w) = find_named(panel.page.upcast_ref(), &name) {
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

fn build_groups(panel: &Rc<Panel>) -> Vec<adw::PreferencesGroup> {
    if !newt_settings::panels::running_newt_wm() && std::env::var_os("NEWT_SETTINGS_OUTPUTS_JSON").is_none() {
        return vec![message_group(
            "Displays needs newt-wm for now",
            "Support for other compositors (through the standard Wayland output protocol) is planned.",
        )];
    }
    let outputs = match outputs::query() {
        Ok(o) => o,
        Err(e) => return vec![message_group("Could not ask newt-wm about your monitors", &e)],
    };
    let config = Config::load(&wmconfig::default_path()).ok();
    let existing = config.as_ref().map(|c| c.section_args("output")).unwrap_or_default();

    let mut groups = vec![layout_group(&outputs)];
    let all = Rc::new(outputs.clone());
    let on_count = outputs.iter().filter(|o| o.is_on()).count();
    for (i, o) in outputs.iter().enumerate() {
        let name = o.config_name(&existing);
        let where_ = config.as_ref().and_then(|c| {
            let seg = format!("output {}", wmconfig::quote(&name));
            c.effective(&[seg.as_str()]).map(|l| format!("{}, line {}", c.file_name(l.file), c.line_of(l)))
        });
        groups.push(output_group(panel, &all, i + 1, o, &name, where_, on_count));
    }
    groups
}

/// A drawing of where the monitors sit, numbered to match the sections below.
fn layout_group(outputs: &[Output]) -> adw::PreferencesGroup {
    let g = adw::PreferencesGroup::builder().title("Arrangement").build();
    let rects: Vec<(usize, String, f64, f64, f64, f64)> = outputs
        .iter()
        .enumerate()
        .filter_map(|(i, o)| {
            let l = o.logical.as_ref()?;
            Some((i + 1, o.title(), l.x as f64, l.y as f64, l.width as f64, l.height as f64))
        })
        .collect();

    let summary = if rects.is_empty() {
        "No monitors are on.".to_string()
    } else {
        let names: Vec<String> = rects.iter().map(|r| format!("{} {}", r.0, r.1)).collect();
        format!("From left to right: {}.", names.join(", then "))
    };

    let area = gtk::DrawingArea::builder().content_height(200).hexpand(true).build();
    area.update_property(&[gtk::accessible::Property::Label(&format!("Monitor arrangement. {summary}"))]);
    area.set_draw_func(move |_, cr, w, h| {
        if rects.is_empty() {
            return;
        }
        let min_x = rects.iter().map(|r| r.2).fold(f64::MAX, f64::min);
        let min_y = rects.iter().map(|r| r.3).fold(f64::MAX, f64::min);
        let max_x = rects.iter().map(|r| r.2 + r.4).fold(f64::MIN, f64::max);
        let max_y = rects.iter().map(|r| r.3 + r.5).fold(f64::MIN, f64::max);
        let pad = 12.0;
        let s = ((w as f64 - 2.0 * pad) / (max_x - min_x)).min((h as f64 - 2.0 * pad) / (max_y - min_y));
        let ox = (w as f64 - (max_x - min_x) * s) / 2.0;
        let oy = (h as f64 - (max_y - min_y) * s) / 2.0;
        for (n, title, x, y, rw, rh) in &rects {
            let (x, y, rw, rh) = (ox + (x - min_x) * s + 4.0, oy + (y - min_y) * s + 4.0, rw * s - 8.0, rh * s - 8.0);
            cr.rectangle(x, y, rw, rh);
            cr.set_source_rgb(0x0F as f64 / 255.0, 0x16 as f64 / 255.0, 0x22 as f64 / 255.0);
            let _ = cr.fill_preserve();
            cr.set_source_rgb(0.0, 0xF0 as f64 / 255.0, 1.0);
            cr.set_line_width(4.0);
            let _ = cr.stroke();
            // Big number, then the model, both in near-white.
            cr.set_source_rgb(0xE6 as f64 / 255.0, 0xF7 as f64 / 255.0, 1.0);
            cr.select_font_face("sans-serif", gtk::cairo::FontSlant::Normal, gtk::cairo::FontWeight::Bold);
            cr.set_font_size((rh * 0.4).min(56.0));
            let num = n.to_string();
            if let Ok(ext) = cr.text_extents(&num) {
                cr.move_to(x + (rw - ext.width()) / 2.0, y + rh / 2.0);
                let _ = cr.show_text(&num);
            }
            cr.set_font_size((rh * 0.14).clamp(12.0, 20.0));
            if let Ok(ext) = cr.text_extents(title) {
                cr.move_to(x + ((rw - ext.width()) / 2.0).max(6.0), y + rh / 2.0 + rh * 0.25);
                let _ = cr.show_text(title);
            }
        }
    });
    let frame = gtk::Frame::builder().child(&area).css_classes(["view"]).build();
    g.add(&frame);
    g.set_description(Some(&glib::markup_escape_text(&summary)));
    g
}

fn output_group(
    panel: &Rc<Panel>,
    all: &Rc<Vec<Output>>,
    number: usize,
    o: &Output,
    name: &str,
    where_: Option<String>,
    on_count: usize,
) -> adw::PreferencesGroup {
    let seg = format!("output {}", wmconfig::quote(name));
    let mut desc = format!("{} · {} {}", o.name, o.make, o.model);
    desc.push_str(&match &where_ {
        Some(w) => format!("\nSaved in {w}"),
        None => "\nNot in your config yet; newt-wm picks its settings".into(),
    });
    let g = adw::PreferencesGroup::builder()
        .title(glib::markup_escape_text(&format!("{number}. {}", o.title())))
        .description(glib::markup_escape_text(&desc))
        .build();
    let key = |field: &str| format!("{}:{field}", o.name);

    // On / off.
    let on = adw::SwitchRow::builder()
        .title("On")
        .active(o.is_on())
        .name(key("on"))
        .build();
    {
        let (panel, o, seg) = (panel.clone(), o.clone(), seg.clone());
        on.connect_active_notify(move |r| {
            if panel.building.get() {
                return;
            }
            if !r.is_active() && o.is_on() && on_count <= 1 {
                toast(&panel, "That's your only monitor that's on, so it stays on.");
                rebuild(&panel);
                return;
            }
            let active = r.is_active();
            let seg = seg.clone();
            change(&panel, move |c| {
                let p = c.plan_flag(&[seg.as_str(), "off"], !active)?;
                c.stage(p)
            });
        });
    }
    g.add(&on);
    if !o.is_on() || o.modes.is_empty() {
        return g;
    }
    let cur = o.current();
    let logical = o.logical.clone().unwrap();

    // Resolution.
    let resolutions = o.resolutions();
    let labels: Vec<String> = resolutions.iter().map(|(w, h)| format!("{w} × {h}")).collect();
    let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    let res_row = adw::ComboRow::builder()
        .title("Resolution")
        .model(&gtk::StringList::new(&label_refs))
        .name(key("resolution"))
        .build();
    if let Some(m) = cur {
        if let Some(i) = resolutions.iter().position(|r| *r == (m.width, m.height)) {
            res_row.set_selected(i as u32);
        }
    }
    {
        let (panel, o, seg, all, l) = (panel.clone(), o.clone(), seg.clone(), all.clone(), logical.clone());
        res_row.connect_selected_notify(move |r| {
            if panel.building.get() {
                return;
            }
            let Some(m) = o.best_mode(resolutions[r.selected() as usize]) else { return };
            let (seg, all, name) = (seg.clone(), all.clone(), o.name.clone());
            let width = logical_size(m, l.scale, &l.transform).0;
            change(&panel, move |c| {
                let p = c.plan_set(&[seg.as_str(), "mode"], &Value::Str(m.config_string()))?;
                c.stage(p)?;
                keep_touching(c, &all, &name, width)
            });
        });
    }
    g.add(&res_row);

    // Refresh rate at the current resolution.
    if let Some(m) = cur {
        let rates = o.rates((m.width, m.height));
        let labels: Vec<String> = rates.iter().map(|r| r.refresh_label()).collect();
        let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        let rate_row = adw::ComboRow::builder()
            .title("Refresh rate")
            .model(&gtk::StringList::new(&label_refs))
            .name(key("refresh"))
            .build();
        if let Some(i) = rates.iter().position(|r| r.refresh_rate == m.refresh_rate) {
            rate_row.set_selected(i as u32);
        }
        let (panel, seg) = (panel.clone(), seg.clone());
        rate_row.connect_selected_notify(move |r| {
            if panel.building.get() {
                return;
            }
            let m = rates[r.selected() as usize];
            let seg = seg.clone();
            change(&panel, move |c| {
                let p = c.plan_set(&[seg.as_str(), "mode"], &Value::Str(m.config_string()))?;
                c.stage(p)
            });
        });
        g.add(&rate_row);
    }

    // Scale: the one that matters most for reading.
    let scale_adj = gtk::Adjustment::new(logical.scale, 0.5, 4.0, 0.25, 0.25, 0.0);
    let scale_row = adw::SpinRow::builder()
        .title("Scale")
        .subtitle("Makes everything on this monitor bigger. 1.00 is actual size.")
        .adjustment(&scale_adj)
        .digits(2)
        .name(key("scale"))
        .build();
    {
        let (seg, all, name, l) = (seg.clone(), all.clone(), o.name.clone(), logical.clone());
        debounced(panel, &scale_adj, move |panel, v| {
            let v = (v * 100.0).round() / 100.0;
            let (seg, all, name) = (seg.clone(), all.clone(), name.clone());
            let width = cur.map(|m| logical_size(m, v, &l.transform).0);
            change(panel, move |c| {
                let p = c.plan_set(&[seg.as_str(), "scale"], &Value::Float(v))?;
                c.stage(p)?;
                match width {
                    Some(w) => keep_touching(c, &all, &name, w),
                    None => Ok(()),
                }
            });
        });
    }
    g.add(&scale_row);

    // Rotation.
    let rot_labels: Vec<&str> = TRANSFORMS.iter().map(|t| t.2).collect();
    let rot_row = adw::ComboRow::builder()
        .title("Rotation")
        .model(&gtk::StringList::new(&rot_labels))
        .name(key("rotation"))
        .build();
    if let Some(i) = TRANSFORMS.iter().position(|t| t.1 == logical.transform) {
        rot_row.set_selected(i as u32);
    }
    {
        let (panel, seg, all, name, l) = (panel.clone(), seg.clone(), all.clone(), o.name.clone(), logical.clone());
        rot_row.connect_selected_notify(move |r| {
            if panel.building.get() {
                return;
            }
            let t = TRANSFORMS[r.selected() as usize].0;
            let (seg, all, name) = (seg.clone(), all.clone(), name.clone());
            let width = cur.map(|m| logical_size(m, l.scale, t).0);
            change(&panel, move |c| {
                let p = c.plan_set(&[seg.as_str(), "transform"], &Value::Str(t.into()))?;
                c.stage(p)?;
                match width {
                    Some(w) => keep_touching(c, &all, &name, w),
                    None => Ok(()),
                }
            });
        });
    }
    g.add(&rot_row);

    // Position, in the same units the arrangement uses.
    let pos_x = gtk::Adjustment::new(logical.x as f64, -32768.0, 32767.0, 10.0, 100.0, 0.0);
    let pos_y = gtk::Adjustment::new(logical.y as f64, -32768.0, 32767.0, 10.0, 100.0, 0.0);
    for (title, adj, field) in [("Position from left", &pos_x, "x"), ("Position from top", &pos_y, "y")] {
        g.add(
            &adw::SpinRow::builder()
                .title(title)
                .adjustment(adj)
                .digits(0)
                .name(key(field))
                .build(),
        );
        let (seg, px, py) = (seg.clone(), pos_x.clone(), pos_y.clone());
        debounced(panel, adj, move |panel, _| {
            let line = format!("position x={} y={}", px.value() as i32, py.value() as i32);
            let seg = seg.clone();
            change(panel, move |c| {
                let p = c.plan_set_node(&[seg.as_str(), "position"], &line)?;
                c.stage(p)
            });
        });
    }

    if o.vrr_supported {
        let vrr = adw::SwitchRow::builder()
            .title("Variable refresh rate")
            .subtitle("Smoother games and video on monitors that support it.")
            .active(o.vrr_enabled)
            .name(key("vrr"))
            .build();
        let (panel, seg) = (panel.clone(), seg.clone());
        vrr.connect_active_notify(move |r| {
            if panel.building.get() {
                return;
            }
            let (active, seg) = (r.is_active(), seg.clone());
            change(&panel, move |c| {
                let p = c.plan_flag(&[seg.as_str(), "variable-refresh-rate"], active)?;
                c.stage(p)
            });
        });
        g.add(&vrr);
    }
    g
}

/// Moves the monitors to the right of `changed` so they still touch it at its new width.
fn keep_touching(c: &mut Config, all: &[Output], changed: &str, new_width: i32) -> Result<(), wmconfig::Error> {
    let existing = c.section_args("output");
    for (name, x, y) in repack(all, changed, new_width) {
        let Some(other) = all.iter().find(|o| o.name == name) else { continue };
        let seg = format!("output {}", wmconfig::quote(&other.config_name(&existing)));
        let p = c.plan_set_node(&[seg.as_str(), "position"], &format!("position x={x} y={y}"))?;
        c.stage(p)?;
    }
    Ok(())
}

/// Calls `f` once the value has stopped changing for a moment, so holding an arrow key
/// doesn't flip the monitor through every step.
fn debounced(panel: &Rc<Panel>, adj: &gtk::Adjustment, f: impl Fn(&Rc<Panel>, f64) + 'static) {
    let pending: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
    let f = Rc::new(f);
    let panel = Rc::downgrade(panel);
    adj.connect_value_changed(move |adj| {
        let Some(p) = panel.upgrade() else { return };
        if p.building.get() {
            return;
        }
        if let Some(id) = pending.borrow_mut().take() {
            id.remove();
        }
        let (v, f, p2, pend) = (adj.value(), f.clone(), p.clone(), pending.clone());
        *pending.borrow_mut() = Some(glib::timeout_add_local_once(Duration::from_millis(700), move || {
            pend.borrow_mut().take();
            f(&p2, v);
        }));
    });
}

/// Saves a change, then asks whether to keep it, going back on its own after a countdown.
fn change(panel: &Rc<Panel>, edit: impl FnOnce(&mut Config) -> Result<(), wmconfig::Error>) {
    let result = (|| {
        let mut config = Config::load(&wmconfig::default_path())?;
        let originals: Vec<String> = config.files.iter().map(|f| f.text.clone()).collect();
        edit(&mut config)?;
        let plan = config.take_staged();
        let before: Plan = plan.iter().map(|(f, _)| (*f, originals[*f].clone())).collect();
        config.apply(plan)?;
        Ok::<_, wmconfig::Error>((config, before))
    })();
    let (config, before) = match result {
        Ok(r) => r,
        Err(e) => {
            toast(panel, &e.to_string());
            rebuild(panel);
            return;
        }
    };
    if before.is_empty() {
        return;
    }
    ask_to_keep(panel, config, before);
}

fn ask_to_keep(panel: &Rc<Panel>, config: Config, before: Plan) {
    panel.confirming.set(true);
    let body = |n: u32| format!("Going back to the old settings in {n} seconds.");
    let dialog = adw::AlertDialog::new(Some("Keep these display settings?"), Some(&body(REVERT_SECS)));
    dialog.add_responses(&[("revert", "_Go back"), ("keep", "_Keep")]);
    dialog.set_response_appearance("keep", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("keep"));
    dialog.set_close_response("revert");

    let left = Rc::new(Cell::new(REVERT_SECS));
    let timer = Rc::new(RefCell::new(None::<glib::SourceId>));
    *timer.borrow_mut() = Some(glib::timeout_add_seconds_local(
        1,
        glib::clone!(
            #[weak] dialog,
            #[strong] left,
            #[strong] timer,
            #[upgrade_or] glib::ControlFlow::Break,
            move || {
                let n = left.get().saturating_sub(1);
                left.set(n);
                if n == 0 {
                    timer.borrow_mut().take();
                    dialog.close();
                    return glib::ControlFlow::Break;
                }
                dialog.set_body(&body(n));
                glib::ControlFlow::Continue
            }
        ),
    ));

    let config = RefCell::new(Some(config));
    let panel2 = panel.clone();
    dialog.connect_response(None, move |_, response| {
        if let Some(id) = timer.borrow_mut().take() {
            id.remove();
        }
        let Some(mut config) = config.borrow_mut().take() else { return };
        if response == "keep" {
            toast(&panel2, "Display settings saved.");
        } else if let Err(e) = config.apply(before.clone()) {
            toast(&panel2, &format!("Could not go back: {e}. Your old settings are in the .bak file."));
        } else {
            toast(&panel2, "Went back to the old display settings.");
        }
        panel2.confirming.set(false);
        // Give newt-wm a moment to apply the config before reading it back.
        let p = panel2.clone();
        glib::timeout_add_local_once(Duration::from_millis(800), move || rebuild(&p));
    });
    dialog.present(Some(&panel.page));
}
