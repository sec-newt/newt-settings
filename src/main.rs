//! newt-settings: an accessible settings app for the whole machine, not tied to a desktop
//! environment.

mod panels;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use panels::{Kind, Panel};

const APP_ID: &str = "io.github.secnewt.Settings";

fn main() -> glib::ExitCode {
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
    app.connect_activate(build_window);
    app.run()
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

fn build_window(app: &adw::Application) {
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

    let pages: Vec<adw::NavigationPage> = panels.iter().map(panel_page).collect();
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
    list.select_row(list.row_at_index(0).as_ref());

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
        .content(&split)
        .build();
    window.add_breakpoint(fold);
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

fn panel_page(panel: &Panel) -> adw::NavigationPage {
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
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&prefs));
    adw::NavigationPage::builder()
        .title(panel.title)
        .tag(panel.id)
        .child(&view)
        .build()
}
