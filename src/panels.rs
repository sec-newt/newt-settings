//! The list of panels shown in the sidebar.
//!
//! A panel is either *native* (built here, accessible and themed) or a *launch-out*: a button
//! that opens an existing tool until a native panel replaces it.

use std::env;
use std::path::Path;

pub enum Kind {
    /// Built into newt-settings. `summary` says what the panel will hold.
    Native { summary: &'static str },
    /// Opens an existing program.
    LaunchOut {
        program: &'static str,
        args: &'static [&'static str],
        /// Arch package that provides `program`, shown when it is missing.
        package: &'static str,
    },
}

pub struct Panel {
    pub id: &'static str,
    pub title: &'static str,
    pub icon: &'static str,
    pub kind: Kind,
    /// Only show the panel when this returns true.
    pub available: fn() -> bool,
}

fn always() -> bool {
    true
}

/// newt-wm is a niri fork and keeps niri's IPC socket variable.
pub fn running_newt_wm() -> bool {
    env::var_os("NIRI_SOCKET").is_some()
}

pub fn all() -> Vec<Panel> {
    vec![
        Panel {
            id: "sound",
            title: "Sound",
            icon: "audio-speakers-symbolic",
            kind: Kind::Native {
                summary: "Output and input devices, per-app volume, and the notification sound device.",
            },
            available: always,
        },
        Panel {
            id: "window-manager",
            title: "Window manager",
            icon: "preferences-desktop-display-symbolic",
            kind: Kind::Native {
                summary: "newt-wm settings: zoom, focus highlight, speech and Black ICE. Changes are made in your config files, where each value is set now.",
            },
            available: running_newt_wm,
        },
        Panel {
            id: "displays",
            title: "Displays",
            icon: "video-display-symbolic",
            kind: Kind::Native {
                summary: "Monitor layout, resolution and scale, through the standard Wayland output protocol.",
            },
            available: always,
        },
        Panel {
            id: "network",
            title: "Network",
            icon: "network-wireless-symbolic",
            kind: Kind::LaunchOut {
                program: "nm-connection-editor",
                args: &[],
                package: "network-manager-applet",
            },
            available: always,
        },
        Panel {
            id: "bluetooth",
            title: "Bluetooth",
            icon: "bluetooth-symbolic",
            kind: Kind::LaunchOut {
                program: "blueman-manager",
                args: &[],
                package: "blueman",
            },
            available: always,
        },
        Panel {
            id: "printers",
            title: "Printers",
            icon: "printer-symbolic",
            kind: Kind::LaunchOut {
                program: "system-config-printer",
                args: &[],
                package: "system-config-printer",
            },
            available: always,
        },
    ]
}

/// Finds `program` on `PATH`.
pub fn installed(program: &str) -> bool {
    let Some(path) = env::var_os("PATH") else {
        return false;
    };
    env::split_paths(&path).any(|dir| is_executable(&dir.join(program)))
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique() {
        let panels = all();
        let mut ids: Vec<_> = panels.iter().map(|p| p.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), panels.len());
    }

    #[test]
    fn finds_sh_but_not_nonsense() {
        assert!(installed("sh"));
        assert!(!installed("newt-settings-no-such-program"));
    }
}
