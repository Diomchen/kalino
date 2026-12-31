# Kalino GNOME Shell Companion Extension (Optional)

An optional, opt-in GNOME Shell extension (`kalino@heykalino.org`) for GNOME 45–48 on Wayland.

Kalino works out of the box on GNOME Wayland without this extension using XDG Desktop Portal + PipeWire + AT-SPI2. Installing and enabling this extension restores full parity with the X11 backend:

- Global window list, geometry, and front-to-back stacking order (for occlusion-aware AT-SPI2 targeting)
- Window focus / activation by app class, title, or window ID
- Floating panel always-on-top (`SetAbove`) and right-edge panel positioning/docking (`GetWorkArea` + `MoveWindow`) on GNOME Wayland
- Floating window anti-occlusion during screenshots and pointer passthrough during overlapping clicks/moves/drags/scrolls (`SetWindowHidden`, with automatic client-disconnect and 10s safety-timeout recovery so the window can never stay stuck hidden)
- Lightweight, non-reactive click-ring visual feedback at click coordinates
- Global show/hide toggle shortcut (`toggle-shortcut`, default `<Super>k`, emitting `ToggleRequested`) so Kalino's floating window can be toggled and refocused anytime on native GNOME without an AppIndicator tray icon
- Global stop/takeover shortcuts:
  - Dynamic single-key `Esc` (`active-stop-shortcut`) temporarily captured **only while a Kalino agent run is active** (via `SetActive(true)` on `org.heykalino.Shell`), supporting both single-`Esc` stop and double-`Esc` within 0.5s halt, and released immediately when idle or if `kalino-agent` disconnects/crashes so normal applications receive `Esc` undisturbed
  - Always-on `<Super>Escape` fallback (`stop-shortcut`), enabling reliable takeover on GNOME 45–48 even without `GlobalShortcuts` Portal

The extension is strictly local to GNOME Shell: it makes no network calls, spawns no subprocesses, and executes no `eval`.

## Install

Compile the GSettings schema (required for the `<Super>Escape` global stop shortcut; `schemas/gschemas.compiled` is a build artifact and is intentionally not committed to git):

```sh
glib-compile-schemas client/linux/gnome-extension/kalino@heykalino.org/schemas/
```

Link (recommended for development) or copy `kalino@heykalino.org` into your user GNOME Shell extensions directory:

```sh
mkdir -p ~/.local/share/gnome-shell/extensions
ln -s "$(pwd)/client/linux/gnome-extension/kalino@heykalino.org" \
  ~/.local/share/gnome-shell/extensions/kalino@heykalino.org
```

Or copy it (compile schemas inside the installed directory if you didn't compile them beforehand):

```sh
mkdir -p ~/.local/share/gnome-shell/extensions
cp -r client/linux/gnome-extension/kalino@heykalino.org \
  ~/.local/share/gnome-shell/extensions/kalino@heykalino.org
glib-compile-schemas ~/.local/share/gnome-shell/extensions/kalino@heykalino.org/schemas/
```

If `schemas/gschemas.compiled` is missing, the extension still loads cleanly and logs a warning while keeping window geometry, focus, and click-ring support active.

## Enable

On GNOME Wayland, newly added extensions are discovered after logging out and logging back in. Once discovered, enable it:

```sh
gnome-extensions enable kalino@heykalino.org
```

## Verify

Check that the extension is active:

```sh
gnome-extensions info kalino@heykalino.org
```

Query the exported session D-Bus service (`org.heykalino.Shell`):

```sh
gdbus call --session \
  --dest org.heykalino.Shell \
  --object-path /org/heykalino/Shell \
  --method org.heykalino.Shell.ListWindows
```

Query the monitor work area for a window (pass `0` for the primary monitor) or move a window to logical coordinates `(x, y)`:

```sh
gdbus call --session \
  --dest org.heykalino.Shell \
  --object-path /org/heykalino/Shell \
  --method org.heykalino.Shell.GetWorkArea 0
```

Test the click ring at logical coordinates `(400, 300)`:

```sh
gdbus call --session \
  --dest org.heykalino.Shell \
  --object-path /org/heykalino/Shell \
  --method org.heykalino.Shell.ShowClickRing 400 300
```

To keep window geometry/focus enabled while disabling the click-ring overlay in `kalino-agent`, set `KALINO_CLICK_RING=0` in the agent's environment.

Monitor the global shortcut signals (`StopRequested` and `ToggleRequested`), then press `<Super>Escape` or `<Super>k`:

```sh
gdbus monitor --session \
  --dest org.heykalino.Shell \
  --object-path /org/heykalino/Shell
```

Customize the always-on fallback stop shortcut, the dynamic active-run single-key shortcut, or the global show/hide window toggle shortcut (or disable any of them with `[]`):

```sh
gsettings --schemadir ~/.local/share/gnome-shell/extensions/kalino@heykalino.org/schemas \
  set org.gnome.shell.extensions.kalino stop-shortcut "['<Super>Escape']"

gsettings --schemadir ~/.local/share/gnome-shell/extensions/kalino@heykalino.org/schemas \
  set org.gnome.shell.extensions.kalino active-stop-shortcut "['Escape']"

gsettings --schemadir ~/.local/share/gnome-shell/extensions/kalino@heykalino.org/schemas \
  set org.gnome.shell.extensions.kalino toggle-shortcut "['<Super>k']"
```

Test dynamic single-key `Esc` capture via D-Bus (`SetActive(true)` binds `active-stop-shortcut` for the calling bus connection; `SetActive(false)` or closing the connection immediately releases it):

```sh
gdbus call --session \
  --dest org.heykalino.Shell \
  --object-path /org/heykalino/Shell \
  --method org.heykalino.Shell.SetActive true
```

Temporarily hide a window from compositor capture (`passthrough=false`) or both capture and pointer hit-testing (`passthrough=true`) via `SetWindowHidden(id, hidden, passthrough)` (automatically restored on `hidden=false`, client D-Bus disconnect, or 10s safety timeout):

```sh
gdbus call --session \
  --dest org.heykalino.Shell \
  --object-path /org/heykalino/Shell \
  --method org.heykalino.Shell.SetWindowHidden 12345 true false
```

## Disable / Uninstall

```sh
gnome-extensions disable kalino@heykalino.org
rm -rf ~/.local/share/gnome-shell/extensions/kalino@heykalino.org
```

When disabled or uninstalled, `kalino-agent` detects the absence automatically and falls back cleanly to pure Portal + AT-SPI2 mode.
