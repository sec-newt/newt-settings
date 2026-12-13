//! The newt-wm settings the Window manager panel shows, with newt-wm's own defaults.

use crate::wmconfig::{Config, Location, Value};

pub enum Kind {
    /// `name true|false`
    Bool { default: bool },
    /// A node that is on when present, like `invert`. With `inverted`, the switch reads the
    /// other way: `off` present means the switch shows "off".
    Flag { inverted: bool },
    Int { min: i64, max: i64, default: i64 },
    Float { min: f64, max: f64, step: f64, digits: u32, default: f64 },
    Choice { options: &'static [(&'static str, &'static str)], default: &'static str },
    Color { default: &'static str },
}

pub struct Setting {
    pub path: &'static [&'static str],
    pub title: &'static str,
    pub help: &'static str,
    pub kind: Kind,
}

pub struct Group {
    pub title: &'static str,
    pub settings: Vec<Setting>,
}

/// What the panel shows for one setting.
#[derive(Debug, Clone, PartialEq)]
pub struct Current {
    pub value: Value,
    /// Where it is set, or `None` when newt-wm's default applies.
    pub at: Option<Location>,
}

impl Setting {
    pub fn read(&self, config: &Config) -> Current {
        if let Kind::Flag { inverted } = self.kind {
            let at = config.flag(self.path);
            return Current { value: Value::Bool(at.is_some() != inverted), at };
        }
        let found = config.raw_value(self.path);
        let at = found.as_ref().map(|(_, l)| *l);
        let raw = found.map(|(v, _)| v);
        let value = match &self.kind {
            Kind::Bool { default } => Value::Bool(raw.and_then(|r| r.parse().ok()).unwrap_or(*default)),
            Kind::Int { default, .. } => Value::Int(raw.and_then(|r| parse_int(&r)).unwrap_or(*default)),
            Kind::Float { default, .. } => Value::Float(raw.and_then(|r| r.parse().ok()).unwrap_or(*default)),
            Kind::Choice { default, .. } | Kind::Color { default } => {
                Value::Str(raw.unwrap_or_else(|| default.to_string()))
            }
            Kind::Flag { .. } => unreachable!(),
        };
        Current { value, at }
    }

    /// Plans the file change that makes this setting `value`.
    pub fn plan(&self, config: &Config, value: &Value) -> Result<Vec<(usize, String)>, crate::wmconfig::Error> {
        match (&self.kind, value) {
            (Kind::Flag { inverted }, Value::Bool(on)) => config.plan_flag(self.path, *on != *inverted),
            (Kind::Float { digits, .. }, Value::Float(f)) => {
                let scale = 10f64.powi(*digits as i32);
                config.plan_set(self.path, &Value::Float((f * scale).round() / scale))
            }
            _ => config.plan_set(self.path, value),
        }
    }
}

fn parse_int(s: &str) -> Option<i64> {
    s.parse().ok().or_else(|| s.parse::<f64>().ok().map(|f| f as i64))
}

pub fn groups() -> Vec<Group> {
    use Kind::*;
    vec![
        Group {
            title: "Zoom",
            settings: vec![
                Setting {
                    path: &["zoom", "step"],
                    title: "Zoom step",
                    help: "How much each zoom in or out changes the level.",
                    kind: Float { min: 0.1, max: 10.0, step: 0.1, digits: 1, default: 1.0 },
                },
                Setting {
                    path: &["zoom", "max"],
                    title: "Maximum zoom",
                    help: "The highest zoom level.",
                    kind: Float { min: 1.0, max: 100.0, step: 1.0, digits: 0, default: 10.0 },
                },
            ],
        },
        Group {
            title: "Focus highlight",
            settings: vec![
                Setting {
                    path: &["focus-highlight", "off"],
                    title: "Focus highlight",
                    help: "Marks the control that has keyboard focus inside apps.",
                    kind: Flag { inverted: true },
                },
                Setting {
                    path: &["focus-highlight", "shape"],
                    title: "Shape",
                    help: "How the focused control is marked.",
                    kind: Choice {
                        options: &[("outline", "Outline"), ("underline", "Underline"), ("block", "Block")],
                        default: "outline",
                    },
                },
                Setting {
                    path: &["focus-highlight", "color"],
                    title: "Color",
                    help: "Color of the highlight.",
                    kind: Color { default: "#ffb340" },
                },
                Setting {
                    path: &["focus-highlight", "width"],
                    title: "Line width",
                    help: "Thickness of the outline or underline, in pixels.",
                    kind: Int { min: 1, max: 32, default: 4 },
                },
                Setting {
                    path: &["focus-highlight", "padding"],
                    title: "Gap",
                    help: "Space between the control and the highlight, in pixels.",
                    kind: Int { min: 0, max: 64, default: 3 },
                },
                Setting {
                    path: &["focus-highlight", "only-when-zoomed"],
                    title: "Only while zoomed in",
                    help: "Hide the highlight at normal size.",
                    kind: Flag { inverted: false },
                },
                Setting {
                    path: &["focus-highlight", "keyboard-only"],
                    title: "Hide when the mouse moves",
                    help: "It comes back the next time keyboard focus moves.",
                    kind: Flag { inverted: false },
                },
                Setting {
                    path: &["focus-highlight", "zoom-follow"],
                    title: "Zoom follows focus",
                    help: "When zoomed in, pan to the focused control.",
                    kind: Bool { default: true },
                },
            ],
        },
        Group {
            title: "Screen filter",
            settings: vec![
                Setting {
                    path: &["screen-filter", "invert"],
                    title: "Start inverted",
                    help: "Invert colors when newt-wm starts. Your toggle key still works.",
                    kind: Flag { inverted: false },
                },
                Setting {
                    path: &["screen-filter", "dim-brightness"],
                    title: "Dim brightness",
                    help: "How bright the screen is while dimmed. 1.00 is full brightness.",
                    kind: Float { min: 0.0, max: 1.0, step: 0.05, digits: 2, default: 0.35 },
                },
                Setting {
                    path: &["screen-filter", "crt", "mode"],
                    title: "CRT effect at startup",
                    help: "Black ICE CRT look. Your toggle key still works.",
                    kind: Choice {
                        options: &[("off", "Off"), ("flat", "Flat"), ("curved", "Curved")],
                        default: "off",
                    },
                },
                Setting {
                    path: &["screen-filter", "crt", "scanlines"],
                    title: "Scanline depth",
                    help: "0 turns scanlines off.",
                    kind: Float { min: 0.0, max: 1.0, step: 0.01, digits: 2, default: 0.16 },
                },
                Setting {
                    path: &["screen-filter", "crt", "glow"],
                    title: "Phosphor glow",
                    help: "0 turns the glow off.",
                    kind: Float { min: 0.0, max: 1.0, step: 0.01, digits: 2, default: 0.22 },
                },
            ],
        },
        Group {
            title: "Speech",
            settings: vec![
                Setting {
                    path: &["speech", "off"],
                    title: "Speech",
                    help: "newt-speak announcements.",
                    kind: Flag { inverted: true },
                },
                Setting {
                    path: &["speech", "backend"],
                    title: "Voice engine",
                    help: "Which program does the talking.",
                    kind: Choice {
                        options: &[
                            ("speech-dispatcher", "Speech Dispatcher"),
                            ("piper", "Piper"),
                            ("command", "Custom command"),
                        ],
                        default: "speech-dispatcher",
                    },
                },
                Setting {
                    path: &["speech", "volume"],
                    title: "Volume",
                    help: "newt-speak only. 0 is normal.",
                    kind: Int { min: -100, max: 100, default: 0 },
                },
                Setting {
                    path: &["speech", "rate"],
                    title: "Speaking rate",
                    help: "0 is normal.",
                    kind: Int { min: -100, max: 100, default: 0 },
                },
                Setting {
                    path: &["speech", "announce-focus"],
                    title: "Announce focused window",
                    help: "Say the window title when focus changes.",
                    kind: Bool { default: false },
                },
                Setting {
                    path: &["speech", "announce-workspace"],
                    title: "Announce workspace",
                    help: "",
                    kind: Bool { default: true },
                },
                Setting {
                    path: &["speech", "announce-mode"],
                    title: "Announce modes",
                    help: "",
                    kind: Bool { default: true },
                },
                Setting {
                    path: &["speech", "announce-minimize"],
                    title: "Announce minimize",
                    help: "",
                    kind: Bool { default: true },
                },
                Setting {
                    path: &["speech", "announce-scratchpad"],
                    title: "Announce scratchpads",
                    help: "",
                    kind: Bool { default: true },
                },
                Setting {
                    path: &["speech", "quiet-when-orca"],
                    title: "Quiet while Orca runs",
                    help: "Skip what Orca already says.",
                    kind: Bool { default: true },
                },
            ],
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn load(text: &str) -> (std::path::PathBuf, Config) {
        let dir = std::env::temp_dir().join(format!(
            "newt-settings-ws-{}-{}",
            std::process::id(),
            text.len()
        ));
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.kdl");
        fs::write(&p, text).unwrap();
        let c = Config::load(&p).unwrap();
        (dir, c)
    }

    fn find(path: &[&str]) -> Setting {
        groups().into_iter().flat_map(|g| g.settings).find(|s| s.path == path).unwrap()
    }

    #[test]
    fn defaults_when_unset() {
        let (d, c) = load("// empty\n");
        let s = find(&["focus-highlight", "off"]);
        assert_eq!(s.read(&c), Current { value: Value::Bool(true), at: None });
        assert_eq!(find(&["zoom", "step"]).read(&c).value, Value::Float(1.0));
        assert_eq!(find(&["focus-highlight", "color"]).read(&c).value, Value::Str("#ffb340".into()));
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn inverted_flag_writes_off() {
        let (d, c) = load("speech {\n    volume 0\n}\n");
        let s = find(&["speech", "off"]);
        assert_eq!(s.read(&c).value, Value::Bool(true));
        let plan = s.plan(&c, &Value::Bool(false)).unwrap();
        assert_eq!(plan[0].1, "speech {\n    volume 0\n    off\n}\n");
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn floats_are_rounded_to_their_digits() {
        let (d, c) = load("screen-filter {\n    dim-brightness 0.35\n}\n");
        let plan = find(&["screen-filter", "dim-brightness"]).plan(&c, &Value::Float(0.4000000001)).unwrap();
        assert_eq!(plan[0].1, "screen-filter {\n    dim-brightness 0.4\n}\n");
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn paths_are_unique() {
        let all: Vec<_> = groups().into_iter().flat_map(|g| g.settings).map(|s| s.path).collect();
        for (i, a) in all.iter().enumerate() {
            assert!(!all[i + 1..].contains(a), "{a:?} twice");
        }
    }
}
