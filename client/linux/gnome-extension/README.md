# Kalino GNOME Shell Companion Extension (Optional)

An optional, opt-in GNOME Shell extension (`kalino@heykalino.org`) for GNOME 45–48 on Wayland.

Kalino works out of the box on GNOME Wayland without this extension using XDG Desktop Portal + PipeWire + AT-SPI2. Installing and enabling this extension restores full parity with the X11 backend:

- Global window list, geometry, and front-to-back stacking order (for occlusion-aware AT-SPI2 targeting)
- Window focus / activation by app class, title, or window ID
- Optional always-on-top toggle (`SetAbove`)
- Lightweight, non-reactive click-ring visual feedback at click coordinates
- Global stop/takeover shortcut (`<Super>Escape` by default), enabling reliable takeover on GNOME 45–47 without requiring GNOME 48's `GlobalShortcuts` Portal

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

Test the click ring at logical coordinates `(400, 300)`:

```sh
gdbus call --session \
  --dest org.heykalino.Shell \
  --object-path /org/heykalino/Shell \
  --method org.heykalino.Shell.ShowClickRing 400 300
```

To keep window geometry/focus enabled while disabling the click-ring overlay in `kalino-agent`, set `KALINO_CLICK_RING=0` in the agent's environment.

Monitor the global stop shortcut signal (`StopRequested`), then press `<Super>Escape`:

```sh
gdbus monitor --session \
  --dest org.heykalino.Shell \
  --object-path /org/heykalino/Shell
```

Customize the global stop shortcut (or disable it with `[]`):

```sh
gsettings --schemadir ~/.local/share/gnome-shell/extensions/kalino@heykalino.org/schemas \
  set org.gnome.shell.extensions.kalino stop-shortcut "['<Super>Escape']"
```

## Disable / Uninstall

```sh
gnome-extensions disable kalino@heykalino.org
rm -rf ~/.local/share/gnome-shell/extensions/kalino@heykalino.org
```

When disabled or uninstalled, `kalino-agent` detects the absence automatically and falls back cleanly to pure Portal + AT-SPI2 mode.
