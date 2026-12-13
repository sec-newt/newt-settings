//! newt-settings: an accessible settings app for the whole machine, not tied to a desktop
//! environment.

mod displays_panel;
mod focus;
mod sound_panel;
mod wm_panel;

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use newt_settings::panels::{self, Kind, Panel};

const APP_ID: &str = "io.github.secnewt.Settings";

fn main() -> glib::ExitCode {
    // `newt-settings --page window-manager` opens straight to a page, e.g. from a keybind.
    let args: Vec<String> = std::env::args().collect();
    let start_page = args.iter().position(|a| a == "--page").and_then(|i| args.get(i + 1)).cloned();
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_startup(|app| {
        adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
        load_css();
        app.set_accels_for_action("app.quit", &["<Ctrl>q"]);
        let quit = gio::ActionEntry::builder("quit")
            .activate(|app: &adw::Application, _, _| app.quit())
            .build();
        app.add_action_entries([quit]);
    });
    app.connect_activate(move |app| build_window(app, start_page.as_deref()));
    app.run_with_args(&args[..1])
}

fn load_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(include_str!("style.css"));
    gtk::style_context_add_provider_for_display(
        &gdk::Display::default().expect("no display"),
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

fn build_window(app: &adw::Application, start_page: Option<&str>) {
    let panels: Vec<Panel> = panels::all().into_iter().filter(|p| (p.available)()).collect();

    let split = adw::NavigationSplitView::builder()
        .min_sidebar_width(240.0)
        .max_sidebar_width(320.0)
        .build();

    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .css_classes(["navigation-sidebar"])
        .build();
    list.update_property(&[gtk::accessible::Property::Label("Settings pages")]);
    for panel in &panels {
        list.append(&sidebar_row(panel));
    }

    let sidebar_view = adw::ToolbarView::new();
    sidebar_view.add_top_bar(&adw::HeaderBar::new());
    sidebar_view.set_content(Some(
        &gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&list)
            .build(),
    ));
    split.set_sidebar(Some(&adw::NavigationPage::new(&sidebar_view, "newt-settings")));

    let toasts = adw::ToastOverlay::new();
    let on_active: Rc<RefCell<Vec<Box<dyn Fn()>>>> = Rc::default();
    let pages: Vec<adw::NavigationPage> =
        panels.iter().map(|p| panel_page(p, &toasts, &on_active)).collect();
    split.set_content(Some(&pages[0]));

    list.connect_row_selected(glib::clone!(
        #[weak]
        split,
        move |_, row| {
            if let Some(row) = row {
                split.set_content(Some(&pages[row.index() as usize]));
                split.set_show_content(true);
            }
        }
    ));
    let start = start_page.and_then(|id| panels.iter().position(|p| p.id == id)).unwrap_or(0);
    list.select_row(list.row_at_index(start as i32).as_ref());

    // Arrow keys move between pages; Tab jumps into the page's settings, like other settings apps.
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(glib::clone!(
        #[weak] split,
        #[upgrade_or] glib::Propagation::Proceed,
        move |_, key, _, mods| {
            if key == gdk::Key::Tab && !mods.contains(gdk::ModifierType::SHIFT_MASK) {
                if let Some(content) = split.content() {
                    split.set_show_content(true);
                    content.child_focus(gtk::DirectionType::TabForward);
                    return glib::Propagation::Stop;
                }
            }
            glib::Propagation::Proceed
        }
    ));
    list.add_controller(keys);

    // Below this width the sidebar folds away and one page fills the window, which is also what
    // happens at large text sizes.
    let fold = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        600.0,
        adw::LengthUnit::Sp,
    ));
    fold.add_setter(&split, "collapsed", Some(&true.to_value()));

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("newt-settings")
        .default_width(1000)
        .default_height(720)
        .content(&toasts)
        .build();
    window.add_breakpoint(fold);
    toasts.set_child(Some(&split));
    // Coming back to the window re-reads the config, so edits made by hand meanwhile show up.
    window.connect_is_active_notify(move |w| {
        if w.is_active() {
            for f in on_active.borrow().iter() {
                f();
            }
        }
    });
    // For headless tests: prints each control that gets keyboard focus.
    if std::env::var_os("NEWT_SETTINGS_DEBUG_FOCUS").is_some() {
        window.connect_focus_widget_notify(|w| {
            if let Some(f) = gtk::prelude::GtkWindowExt::focus(w) {
                eprintln!("focus: {} name={}", f.type_().name(), f.widget_name());
            }
        });
    }
    window.present();
}

fn sidebar_row(panel: &Panel) -> gtk::Widget {
    let row = gtk::Box::builder()
        .spacing(12)
        .css_classes(["sidebar-row"])
        .build();
    row.append(&gtk::Image::from_icon_name(panel.icon));
    row.append(&gtk::Label::builder().label(panel.title).xalign(0.0).build());
    row.upcast()
}

type Hooks = Rc<RefCell<Vec<Box<dyn Fn()>>>>;

fn panel_page(panel: &Panel, toasts: &adw::ToastOverlay, on_active: &Hooks) -> adw::NavigationPage {
    if panel.id == "window-manager" {
        let hooks = on_active.clone();
        let prefs = wm_panel::page(toasts, move |f| hooks.borrow_mut().push(f));
        return wrap(panel, &prefs);
    }
    if panel.id == "sound" {
        let hooks = on_active.clone();
        let prefs = sound_panel::page(toasts, move |f| hooks.borrow_mut().push(f));
        return wrap(panel, &prefs);
    }
    if panel.id == "displays" {
        let hooks = on_active.clone();
        let prefs = displays_panel::page(toasts, move |f| hooks.borrow_mut().push(f));
        return wrap(panel, &prefs);
    }
    let prefs = adw::PreferencesPage::new();
    let group = adw::PreferencesGroup::new();

    match &panel.kind {
        Kind::Native { summary } => {
            let row = adw::ActionRow::builder()
                .title("Built in")
                .subtitle(*summary)
                .subtitle_lines(0)
                .build();
            row.add_prefix(&gtk::Label::builder().label("●").css_classes(["native-tag"]).build());
            group.add(&row);
            group.add(
                &adw::ActionRow::builder()
                    .title("Not built yet")
                    .subtitle("This panel is on the plan but has no settings in it yet.")
                    .subtitle_lines(0)
                    .build(),
            );
        }
        Kind::LaunchOut { program, args, package } => {
            let present = panels::installed(program);
            let row = adw::ActionRow::builder()
                .title(format!("Opens {program}"))
                .subtitle(if present {
                    format!("{} is handled by {program} for now.", panel.title)
                } else {
                    format!("Not installed. Install the {package} package to use it.")
                })
                .subtitle_lines(0)
                .build();
            if !present {
                row.add_css_class("missing");
            }
            let button = gtk::Button::builder()
                .label("Open")
                .valign(gtk::Align::Center)
                .sensitive(present)
                .css_classes(["suggested-action"])
                .build();
            button.update_property(&[gtk::accessible::Property::Label(&format!(
                "Open {program}"
            ))]);
            let program = program.to_string();
            let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            button.connect_clicked(move |_| {
                if let Err(err) = std::process::Command::new(&program).args(&args).spawn() {
                    eprintln!("newt-settings: could not start {program}: {err}");
                }
            });
            row.add_suffix(&button);
            row.set_activatable_widget(Some(&button));
            group.add(&row);
        }
    }

    prefs.add(&group);
    wrap(panel, &prefs)
}

fn wrap(panel: &Panel, prefs: &adw::PreferencesPage) -> adw::NavigationPage {
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(prefs));
    adw::NavigationPage::builder()
        .title(panel.title)
        .tag(panel.id)
        .child(&view)
        .build()
}
