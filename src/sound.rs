//! Sound devices and the apps using them, through `pactl`.
//!
//! `pactl` talks to PipeWire (through pipewire-pulse) or PulseAudio, and prints JSON with `-f json`,
//! so this works on either without linking an audio library.

use std::process::Command;

use serde_json::Value as Json;

/// A speaker, headset, microphone or other sound device.
#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    pub index: u32,
    pub name: String,
    pub description: String,
    /// Volume in percent, averaged over the channels. Can be above 100.
    pub volume: u32,
    pub muted: bool,
    /// Connectors on the device (e.g. speakers and headphones on one sound card), plugged in or not
    /// known to be unplugged.
    pub ports: Vec<Port>,
    pub active_port: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Port {
    pub name: String,
    pub description: String,
}

/// An app playing or recording sound.
#[derive(Debug, Clone, PartialEq)]
pub struct Stream {
    pub index: u32,
    pub app: String,
    pub media: String,
    pub volume: u32,
    pub muted: bool,
    /// Index of the device it plays on or records from.
    pub device: u32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub outputs: Vec<Device>,
    pub inputs: Vec<Device>,
    pub default_output: Option<String>,
    pub default_input: Option<String>,
    pub playing: Vec<Stream>,
    pub recording: Vec<Stream>,
}

/// Which kind of thing a command acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Output,
    Input,
    Playing,
    Recording,
}

impl Target {
    fn noun(self) -> &'static str {
        match self {
            Target::Output => "sink",
            Target::Input => "source",
            Target::Playing => "sink-input",
            Target::Recording => "source-output",
        }
    }
}

impl Snapshot {
    pub fn default_output(&self) -> Option<&Device> {
        find_default(&self.outputs, self.default_output.as_deref())
    }

    pub fn default_input(&self) -> Option<&Device> {
        find_default(&self.inputs, self.default_input.as_deref())
    }

    pub fn device(&self, target: Target, name: &str) -> Option<&Device> {
        let list = if target == Target::Input {
            &self.inputs
        } else {
            &self.outputs
        };
        list.iter().find(|d| d.name == name)
    }

    pub fn stream(&self, target: Target, index: u32) -> Option<&Stream> {
        let list = if target == Target::Recording {
            &self.recording
        } else {
            &self.playing
        };
        list.iter().find(|s| s.index == index)
    }

    /// What the page is built from, without volumes and mutes. When this is unchanged, a refresh
    /// only updates values instead of rebuilding the page.
    pub fn shape(&self) -> String {
        let devs = |l: &[Device]| {
            l.iter()
                .map(|d| format!("{}={:?}/{}", d.name, d.active_port, d.ports.len()))
                .collect::<Vec<_>>()
                .join(",")
        };
        let streams = |l: &[Stream]| {
            l.iter()
                .map(|s| format!("{}@{}:{}", s.index, s.device, s.media))
                .collect::<Vec<_>>()
                .join(",")
        };
        format!(
            "{}|{:?}|{}|{:?}|{}|{}",
            devs(&self.outputs),
            self.default_output,
            devs(&self.inputs),
            self.default_input,
            streams(&self.playing),
            streams(&self.recording)
        )
    }
}

fn find_default<'a>(list: &'a [Device], name: Option<&str>) -> Option<&'a Device> {
    name.and_then(|n| list.iter().find(|d| d.name == n))
        .or(list.first())
}

fn pactl(args: &[&str]) -> Result<String, String> {
    let out = Command::new("pactl")
        .args(args)
        .output()
        .map_err(|e| format!("Could not run pactl: {e}. Install the libpulse package."))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(err.lines().next().unwrap_or("pactl failed").to_string())
    }
}

/// Reads everything from the sound server.
pub fn query() -> Result<Snapshot, String> {
    let list = |what: &str| pactl(&["-f", "json", "list", what]);
    Ok(Snapshot {
        outputs: parse_devices(&list("sinks")?, false)?,
        inputs: parse_devices(&list("sources")?, true)?,
        default_output: pactl(&["get-default-sink"])
            .ok()
            .map(|s| s.trim().to_string()),
        default_input: pactl(&["get-default-source"])
            .ok()
            .map(|s| s.trim().to_string()),
        playing: parse_streams(&list("sink-inputs")?, "sink")?,
        recording: parse_streams(&list("source-outputs")?, "source")?,
    })
}

pub fn set_default(target: Target, name: &str) -> Result<(), String> {
    pactl(&[&format!("set-default-{}", target.noun()), name]).map(drop)
}

/// `id` is a device name or a stream index.
pub fn set_volume(target: Target, id: &str, percent: u32) -> Result<(), String> {
    pactl(&[
        &format!("set-{}-volume", target.noun()),
        id,
        &format!("{percent}%"),
    ])
    .map(drop)
}

pub fn set_mute(target: Target, id: &str, muted: bool) -> Result<(), String> {
    pactl(&[
        &format!("set-{}-mute", target.noun()),
        id,
        if muted { "1" } else { "0" },
    ])
    .map(drop)
}

pub fn set_port(target: Target, device: &str, port: &str) -> Result<(), String> {
    pactl(&[&format!("set-{}-port", target.noun()), device, port]).map(drop)
}

/// Moves an app's stream to another device.
pub fn move_stream(target: Target, index: u32, device: &str) -> Result<(), String> {
    pactl(&[
        &format!("move-{}", target.noun()),
        &index.to_string(),
        device,
    ])
    .map(drop)
}

fn parse_list(json: &str) -> Result<Vec<Json>, String> {
    match serde_json::from_str(json) {
        Ok(Json::Array(a)) => Ok(a),
        Ok(_) => Err("pactl did not print a list".into()),
        Err(e) => Err(format!("Could not read pactl's output: {e}")),
    }
}

fn str_of(v: &Json, key: &str) -> String {
    v.get(key)
        .and_then(Json::as_str)
        .unwrap_or_default()
        .to_string()
}

fn prop(v: &Json, key: &str) -> Option<String> {
    v.get("properties")?.get(key)?.as_str().map(str::to_string)
}

/// Averages `{"front-left": {"value_percent": "65%"}, ...}`.
fn volume(v: &Json) -> u32 {
    let Some(chans) = v.get("volume").and_then(Json::as_object) else {
        return 0;
    };
    let pcts: Vec<u32> = chans
        .values()
        .filter_map(|c| {
            c.get("value_percent")?
                .as_str()?
                .trim_end_matches('%')
                .trim()
                .parse()
                .ok()
        })
        .collect();
    if pcts.is_empty() {
        0
    } else {
        (pcts.iter().sum::<u32>() as f64 / pcts.len() as f64).round() as u32
    }
}

fn parse_devices(json: &str, inputs: bool) -> Result<Vec<Device>, String> {
    Ok(parse_list(json)?
        .iter()
        // A sink's "monitor" source records what it plays; it isn't a microphone.
        .filter(|v| !(inputs && is_monitor(v)))
        .map(|v| {
            let ports = v
                .get("ports")
                .and_then(Json::as_array)
                .map(|ps| {
                    ps.iter()
                        .filter(|p| str_of(p, "availability") != "not available")
                        .map(|p| Port {
                            name: str_of(p, "name"),
                            description: str_of(p, "description"),
                        })
                        .collect()
                })
                .unwrap_or_default();
            let name = str_of(v, "name");
            let description = Some(str_of(v, "description"))
                .filter(|d| !d.is_empty())
                .unwrap_or(name.clone());
            Device {
                index: v.get("index").and_then(Json::as_u64).unwrap_or(0) as u32,
                name,
                description,
                volume: volume(v),
                muted: v.get("mute").and_then(Json::as_bool).unwrap_or(false),
                ports,
                active_port: v
                    .get("active_port")
                    .and_then(Json::as_str)
                    .map(str::to_string),
            }
        })
        .collect())
}

fn is_monitor(v: &Json) -> bool {
    v.get("monitor_source_of_sink")
        .or(v.get("monitor_of_sink"))
        .is_some_and(|m| !m.is_null())
        || str_of(v, "name").ends_with(".monitor")
        || prop(v, "device.class").as_deref() == Some("monitor")
}

fn parse_streams(json: &str, device_key: &str) -> Result<Vec<Stream>, String> {
    Ok(parse_list(json)?
        .iter()
        // Level meters (e.g. in pavucontrol) record from every device; they aren't real apps.
        .filter(|v| prop(v, "stream.monitor").as_deref() != Some("true"))
        .map(|v| {
            let app = prop(v, "application.name")
                .or_else(|| prop(v, "application.process.binary"))
                .or_else(|| prop(v, "node.name"))
                .unwrap_or_else(|| "Unknown app".into());
            Stream {
                index: v.get("index").and_then(Json::as_u64).unwrap_or(0) as u32,
                app,
                media: prop(v, "media.name").unwrap_or_default(),
                volume: volume(v),
                muted: v.get("mute").and_then(Json::as_bool).unwrap_or(false),
                device: v
                    .get(device_key)
                    .and_then(Json::as_u64)
                    .unwrap_or(u32::MAX as u64) as u32,
            }
        })
        .collect())
}

/// Whether a line from `pactl subscribe` is worth refreshing for.
pub fn is_relevant_event(line: &str) -> bool {
    ["sink", "source", "server", "card"]
        .iter()
        .any(|w| line.contains(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SINKS: &str = r#"[
      {"index":50,"name":"alsa_output.example","description":"Example Sound Card","mute":false,
       "volume":{"front-left":{"value":42598,"value_percent":"65%"},"front-right":{"value":45875,"value_percent":"70%"}},
       "ports":[{"name":"analog-output-speaker","description":"Speakers","availability":"availability unknown"},
                {"name":"analog-output-headphones","description":"Headphones","availability":"not available"}],
       "active_port":"analog-output-speaker","properties":{}},
      {"index":57,"name":"bluez_output.example","description":"","mute":true,
       "volume":{"mono":{"value":65536,"value_percent":"100%"}},"ports":[],"active_port":null,"properties":{}}
    ]"#;

    const SOURCES: &str = r#"[
      {"index":51,"name":"alsa_output.example.monitor","description":"Monitor of Example Sound Card",
       "monitor_source_of_sink":"alsa_output.example","mute":false,"volume":{},"ports":[],"properties":{"device.class":"monitor"}},
      {"index":64,"name":"alsa_input.example","description":"Desk Microphone","monitor_source_of_sink":null,
       "mute":false,"volume":{"front-left":{"value_percent":"40%"}},"ports":[],"properties":{}}
    ]"#;

    const INPUTS: &str = r#"[
      {"index":90,"sink":50,"mute":false,"volume":{"front-left":{"value_percent":"80%"},"front-right":{"value_percent":"80%"}},
       "properties":{"application.name":"Example Player","media.name":"Song"}},
      {"index":91,"sink":57,"mute":true,"volume":{},"properties":{"application.process.binary":"beeper"}},
      {"index":92,"source":64,"mute":false,"volume":{},"properties":{"application.name":"Meter","stream.monitor":"true"}}
    ]"#;

    #[test]
    fn reads_devices() {
        let d = parse_devices(SINKS, false).unwrap();
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].volume, 68, "65% and 70% average to 67.5, rounded");
        assert_eq!(d[0].ports.len(), 1, "unplugged headphones are left out");
        assert_eq!(d[0].active_port.as_deref(), Some("analog-output-speaker"));
        assert_eq!(
            d[1].description, "bluez_output.example",
            "an empty description falls back to the name"
        );
        assert!(d[1].muted);
        assert_eq!(d[1].volume, 100);
    }

    #[test]
    fn leaves_out_monitor_sources() {
        let d = parse_devices(SOURCES, true).unwrap();
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].description, "Desk Microphone");
        assert_eq!(d[0].volume, 40);
    }

    #[test]
    fn reads_streams_and_skips_level_meters() {
        let s = parse_streams(INPUTS, "sink").unwrap();
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].app, "Example Player");
        assert_eq!(s[0].media, "Song");
        assert_eq!(s[0].device, 50);
        assert_eq!(s[1].app, "beeper", "falls back to the program name");
        assert!(s[1].muted);
    }

    #[test]
    fn default_falls_back_to_first() {
        let snap = Snapshot {
            outputs: parse_devices(SINKS, false).unwrap(),
            default_output: Some("bluez_output.example".into()),
            ..Default::default()
        };
        assert_eq!(snap.default_output().unwrap().index, 57);
        let snap = Snapshot {
            default_output: Some("gone".into()),
            ..snap
        };
        assert_eq!(snap.default_output().unwrap().index, 50);
    }

    #[test]
    fn shape_ignores_volume() {
        let mut snap = Snapshot {
            outputs: parse_devices(SINKS, false).unwrap(),
            ..Default::default()
        };
        let before = snap.shape();
        snap.outputs[0].volume = 10;
        snap.outputs[0].muted = true;
        assert_eq!(snap.shape(), before);
        snap.default_output = Some("bluez_output.example".into());
        assert_ne!(snap.shape(), before);
    }
}
