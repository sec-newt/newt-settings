# newt-settings

The settings app for [newt-wm](https://github.com/sec-newt/newt-wm), an accessible Wayland
window manager. It covers the whole machine (sound, displays, network, Bluetooth and more), not
only newt-wm's own config, and talks to the standard services directly (PipeWire,
NetworkManager, BlueZ) without needing a desktop environment.

Built for low vision first: GTK4 and libadwaita for screen reader support, full keyboard
navigation, large text, and a high-contrast Black ICE theme.

## Panels

| Panel | Status |
|---|---|
| Window manager | Native. Edits newt-wm's config in place (only shown under newt-wm) |
| Sound | Native. Output and input device, connector (e.g. speakers or headphones), volume and mute; per-app volume, mute and device for apps playing or recording. Changes take effect right away and the page follows the sound server live. Works with PipeWire or PulseAudio through `pactl` |
| Displays | Native. Resolution, refresh rate, scale, rotation, position and on/off, saved as `output` sections in newt-wm's config. Every change asks "Keep these display settings?" and goes back by itself after 15 seconds. Monitors to the right slide over to stay touching when one changes size |
| Network | Opens `nm-connection-editor` for now |
| Bluetooth | Opens `blueman-manager` for now |
| Printers | Opens `system-config-printer` for now |

## How config editing works

The Window manager panel changes your own config files, not a separate file of its own:

- Each value is changed where it is set now. With `include`, the last file that sets it wins,
  so that's the one edited. A value that isn't set anywhere is added to the last section that
  holds it, or to the end of the main config.
- Only the bytes of that value change. Comments, order and formatting stay as they are.
- Every change is checked with `niri validate` before it is written, so a bad value never
  reaches the running compositor. Rejected changes are explained in a message.
- Before the first change to a file in a session, a `.bak` copy is saved next to it.
- Symlinked configs (for example from GNU Stow) stay symlinks.

## Installing

```sh
./install.sh             # build, then install to ~/.local/bin with a launcher entry
./install.sh uninstall   # remove it
```

No root needed. Run it again after `git pull` to update. To open it from newt-wm with a key,
add a bind such as `Mod+Ctrl+Comma { spawn "newt-settings"; }`, or `spawn "newt-settings" "--page" "sound"`
to open one page.

## Running from the source tree

```sh
cargo run --release
cargo run --release -- --page window-manager   # open straight to a page
```

Needs `gtk4` and `libadwaita` (1.6 or newer). The Sound page needs `pactl` (the `libpulse`
package) and PipeWire with `pipewire-pulse`, or PulseAudio.

`NEWT_SETTINGS_DEBUG_FOCUS=1` prints each control that gets keyboard focus, for checking Tab
order in headless tests.

## Tests

```sh
cargo test
# Also check edits against a real newt-wm binary:
NEWT_SETTINGS_TEST_NIRI=/usr/bin/niri cargo test
```

## License

GPL-3.0-or-later.
