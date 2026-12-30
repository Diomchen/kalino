# Kalino GNOME Shell Companion Extension (Optional)

An optional, opt-in GNOME Shell extension (`kalino@heykalino.org`) for GNOME 45–48 on Wayland.

Kalino works out of the box on GNOME Wayland without this extension using XDG Desktop Portal + PipeWire + AT-SPI2. Installing and enabling this extension restores full parity with the X11 backend:

- Global window list, geometry, and front-to-back stacking order (for occlusion-aware AT-SPI2 targeting)
- Window focus / activation by app class, title, or window ID
- Optional always-on-top toggle (`SetAbove`)
- Lightweight, non-reactive click-ring visual feedback at click coordinates

The extension is strictly local to GNOME Shell: it makes no network calls, spawns no subprocesses, and executes no `eval`.

## Install

Link (recommended for development) or copy `kalino@heykalino.org` into your user GNOME Shell extensions directory:

```sh
mkdir -p ~/.local/share/gnome-shell/extensions
ln -s "$(pwd)/client/linux/gnome-extension/kalino@heykalino.org" \
  ~/.local/share/gnome-shell/extensions/kalino@heykalino.org
```

Or copy it:

```sh
mkdir -p ~/.local/share/gnome-shell/extensions
cp -r client/linux/gnome-extension/kalino@heykalino.org \
  ~/.local/share/gnome-shell/extensions/kalino@heykalino.org
```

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

## Disable / Uninstall

```sh
gnome-extensions disable kalino@heykalino.org
rm -rf ~/.local/share/gnome-shell/extensions/kalino@heykalino.org
```

When disabled or uninstalled, `kalino-agent` detects the absence automatically and falls back cleanly to pure Portal + AT-SPI2 mode.
