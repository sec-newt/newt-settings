//! Monitors as newt-wm reports them (`niri msg --json outputs`), and how to name them in the
//! config.

use std::collections::BTreeMap;
use std::process::Command;

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct Output {
    pub name: String,
    pub make: String,
    pub model: String,
    pub serial: Option<String>,
    pub modes: Vec<Mode>,
    pub current_mode: Option<usize>,
    #[serde(default)]
    pub vrr_supported: bool,
    #[serde(default)]
    pub vrr_enabled: bool,
    pub logical: Option<Logical>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Mode {
    pub width: u16,
    pub height: u16,
    /// In millihertz.
    pub refresh_rate: u32,
    pub is_preferred: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Logical {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale: f64,
    pub transform: String,
}

/// Rotation choices: (value in the config, value in newt-wm's JSON, label).
pub const TRANSFORMS: &[(&str, &str, &str)] = &[
    ("normal", "Normal", "Normal"),
    ("90", "90", "Rotated 90°"),
    ("180", "180", "Upside down (180°)"),
    ("270", "270", "Rotated 270°"),
    ("flipped", "Flipped", "Mirrored"),
    ("flipped-90", "Flipped90", "Mirrored, 90°"),
    ("flipped-180", "Flipped180", "Mirrored, 180°"),
    ("flipped-270", "Flipped270", "Mirrored, 270°"),
];

impl Mode {
    /// The form the config's `mode` takes: `2560x1440@143.912`.
    pub fn config_string(&self) -> String {
        format!("{}x{}@{:.3}", self.width, self.height, self.refresh_rate as f64 / 1000.0)
    }

    pub fn refresh_label(&self) -> String {
        let hz = self.refresh_rate as f64 / 1000.0;
        let mut s = format!("{hz:.2} Hz");
        if self.is_preferred {
            s.push_str(" (recommended)");
        }
        s
    }
}

impl Output {
    pub fn current(&self) -> Option<Mode> {
        self.current_mode.and_then(|i| self.modes.get(i).copied())
    }

    pub fn is_on(&self) -> bool {
        self.logical.is_some()
    }

    /// "Make Model Serial", the stable name newt-wm also accepts in `output "..."`.
    pub fn full_name(&self) -> String {
        format!("{} {} {}", self.make, self.model, self.serial.as_deref().unwrap_or("Unknown"))
    }

    /// A friendly title: the model, or the connector if the monitor doesn't say.
    pub fn title(&self) -> String {
        if self.model.is_empty() || self.model == "Unknown" {
            self.name.clone()
        } else {
            self.model.clone()
        }
    }

    /// Which `output "..."` name to edit: an existing section that already matches this
    /// monitor (by connector or full name), otherwise the connector.
    pub fn config_name(&self, existing: &[String]) -> String {
        let full = self.full_name();
        existing
            .iter()
            .rev()
            .find(|e| e.eq_ignore_ascii_case(&self.name) || e.eq_ignore_ascii_case(&full))
            .cloned()
            .unwrap_or_else(|| self.name.clone())
    }

    /// Distinct resolutions, largest first.
    pub fn resolutions(&self) -> Vec<(u16, u16)> {
        let mut r: Vec<_> = self.modes.iter().map(|m| (m.width, m.height)).collect();
        r.sort_by(|a, b| (b.0 as u32 * b.1 as u32).cmp(&(a.0 as u32 * a.1 as u32)).then(b.cmp(a)));
        r.dedup();
        r
    }

    /// Modes at one resolution, fastest first.
    pub fn rates(&self, res: (u16, u16)) -> Vec<Mode> {
        let mut m: Vec<_> = self.modes.iter().copied().filter(|m| (m.width, m.height) == res).collect();
        m.sort_by(|a, b| b.refresh_rate.cmp(&a.refresh_rate));
        m.dedup_by_key(|m| m.refresh_rate);
        m
    }

    /// The mode to use after switching to `res`: the same refresh rate if it exists there,
    /// otherwise the recommended one, otherwise the fastest.
    pub fn best_mode(&self, res: (u16, u16)) -> Option<Mode> {
        let rates = self.rates(res);
        let cur = self.current().map(|m| m.refresh_rate);
        rates
            .iter()
            .find(|m| Some(m.refresh_rate) == cur)
            .or_else(|| rates.iter().find(|m| m.is_preferred))
            .or_else(|| rates.first())
            .copied()
    }
}

/// Logical size (width, height) a monitor gets with this mode, scale and rotation, the way
/// newt-wm works it out.
pub fn logical_size(mode: Mode, scale: f64, transform: &str) -> (i32, i32) {
    let (w, h) = (mode.width as f64 / scale, mode.height as f64 / scale);
    let (w, h) = (w.round() as i32, h.round() as i32);
    let sideways = matches!(transform, "90" | "270" | "flipped-90" | "flipped-270" | "Flipped90" | "Flipped270");
    if sideways { (h, w) } else { (w, h) }
}

/// New x positions that keep monitors touching after `changed` becomes `new_width` wide:
/// every monitor that started at or past its right edge moves by the difference.
pub fn repack(outputs: &[Output], changed: &str, new_width: i32) -> Vec<(String, i32, i32)> {
    let Some(l) = outputs.iter().find(|o| o.name == changed).and_then(|o| o.logical.as_ref()) else {
        return Vec::new();
    };
    let right = l.x + l.width as i32;
    let delta = new_width - l.width as i32;
    if delta == 0 {
        return Vec::new();
    }
    outputs
        .iter()
        .filter(|o| o.name != changed)
        .filter_map(|o| {
            let ol = o.logical.as_ref()?;
            (ol.x >= right).then(|| (o.name.clone(), ol.x + delta, ol.y))
        })
        .collect()
}

pub fn parse(json: &str) -> Result<Vec<Output>, String> {
    let map: BTreeMap<String, Output> = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let mut v: Vec<Output> = map.into_values().collect();
    // Left to right, the way they sit on the desk; monitors that are off go last.
    v.sort_by_key(|o| o.logical.as_ref().map_or((i32::MAX, 0), |l| (l.x, l.y)));
    Ok(v)
}

/// Asks the running newt-wm. `NEWT_SETTINGS_OUTPUTS_JSON` points at a saved reply instead,
/// for tests and screenshots.
pub fn query() -> Result<Vec<Output>, String> {
    if let Some(path) = std::env::var_os("NEWT_SETTINGS_OUTPUTS_JSON") {
        let json = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        return parse(&json);
    }
    let out = Command::new("niri")
        .args(["msg", "--json", "outputs"])
        .output()
        .map_err(|e| format!("could not run niri msg: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    parse(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(test)]
mod tests {
    use super::*;

    const JSON: &str = r#"{
      "DP-1": {"name":"DP-1","make":"Example Co","model":"Big 32","serial":null,
        "physical_size":[700,400],
        "modes":[{"width":3840,"height":2160,"refresh_rate":59997,"is_preferred":true},
                 {"width":3840,"height":2160,"refresh_rate":143912,"is_preferred":false},
                 {"width":2560,"height":1440,"refresh_rate":59951,"is_preferred":false}],
        "current_mode":0,"is_custom_mode":false,"vrr_supported":true,"vrr_enabled":false,
        "logical":{"x":2560,"y":0,"width":3072,"height":1728,"scale":1.25,"transform":"Normal"}},
      "DP-2": {"name":"DP-2","make":"Other","model":"Small 27","serial":"ABC123",
        "physical_size":[600,340],
        "modes":[{"width":2560,"height":1440,"refresh_rate":59951,"is_preferred":true}],
        "current_mode":0,"is_custom_mode":false,"vrr_supported":false,"vrr_enabled":false,
        "logical":{"x":0,"y":0,"width":1707,"height":960,"scale":1.5,"transform":"90"}},
      "HDMI-A-1": {"name":"HDMI-A-1","make":"Unknown","model":"Unknown","serial":null,
        "physical_size":null,"modes":[],"current_mode":null,"is_custom_mode":false,
        "vrr_supported":false,"vrr_enabled":false,"logical":null}
    }"#;

    #[test]
    fn parses_and_sorts_left_to_right() {
        let o = parse(JSON).unwrap();
        let names: Vec<_> = o.iter().map(|o| o.name.as_str()).collect();
        assert_eq!(names, ["DP-2", "DP-1", "HDMI-A-1"]);
        assert!(!o[2].is_on());
        assert_eq!(o[2].title(), "HDMI-A-1");
        assert_eq!(o[0].title(), "Small 27");
    }

    #[test]
    fn mode_strings() {
        let o = parse(JSON).unwrap();
        assert_eq!(o[1].current().unwrap().config_string(), "3840x2160@59.997");
        assert_eq!(o[1].resolutions(), [(3840, 2160), (2560, 1440)]);
        assert_eq!(o[1].rates((3840, 2160))[0].refresh_rate, 143912);
        assert_eq!(o[1].best_mode((2560, 1440)).unwrap().refresh_rate, 59951);
    }

    #[test]
    fn repack_keeps_monitors_touching() {
        let o = parse(JSON).unwrap();
        // DP-2 is 1707 wide at x=0, DP-1 starts at 2560 (a gap in this sample; it moves anyway
        // because it sits to the right).
        let moved = repack(&o, "DP-2", 1500);
        assert_eq!(moved, [("DP-1".to_string(), 2560 - 207, 0)]);
        assert!(repack(&o, "DP-1", 4000).is_empty());
        let m = o[1].current().unwrap();
        assert_eq!(logical_size(m, 1.25, "normal"), (3072, 1728));
        assert_eq!(logical_size(m, 1.25, "90"), (1728, 3072));
    }

    #[test]
    fn config_name_reuses_an_existing_section() {
        let o = parse(JSON).unwrap();
        assert_eq!(o[0].full_name(), "Other Small 27 ABC123");
        assert_eq!(o[0].config_name(&[]), "DP-2");
        assert_eq!(o[0].config_name(&["other small 27 abc123".into()]), "other small 27 abc123");
        assert_eq!(o[1].config_name(&["dp-1".into()]), "dp-1");
    }
}
