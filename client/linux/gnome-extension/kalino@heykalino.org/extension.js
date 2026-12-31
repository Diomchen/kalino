// SPDX-License-Identifier: Apache-2.0
// Optional GNOME Shell companion extension for Kalino (GNOME 45–48, ESM).
//
// Exports a minimal, read-only/UI-local session D-Bus service at:
//   Bus name:    org.heykalino.Shell
//   Object path: /org/heykalino/Shell
//   Interface:   org.heykalino.Shell
//
// No network calls, no subprocess execution, and no eval/shell injection.

import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Graphene from 'gi://Graphene';
import Meta from 'gi://Meta';
import Shell from 'gi://Shell';
import St from 'gi://St';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

const BUS_NAME = 'org.heykalino.Shell';
const OBJECT_PATH = '/org/heykalino/Shell';
const STOP_SHORTCUT_KEY = 'stop-shortcut';
const ACTIVE_STOP_SHORTCUT_KEY = 'active-stop-shortcut';
const TOGGLE_SHORTCUT_KEY = 'toggle-shortcut';

const HIDDEN_SAFETY_TIMEOUT_MS = 10000;

const RING_SIZE = 36;
const RING_DURATION_MS = 300;
const RING_CLEANUP_SAFETY_MS = 450;
const MAX_ACTIVE_RINGS = 8;

const DBUS_IFACE_XML = `
<node>
  <interface name="org.heykalino.Shell">
    <method name="ListWindows">
      <arg type="s" direction="out" name="windows_json"/>
    </method>
    <method name="FocusWindow">
      <arg type="u" direction="in" name="id"/>
      <arg type="b" direction="out" name="ok"/>
    </method>
    <method name="SetAbove">
      <arg type="u" direction="in" name="id"/>
      <arg type="b" direction="in" name="above"/>
      <arg type="b" direction="out" name="ok"/>
    </method>
    <method name="GetWorkArea">
      <arg type="u" direction="in" name="id"/>
      <arg type="i" direction="out" name="x"/>
      <arg type="i" direction="out" name="y"/>
      <arg type="i" direction="out" name="width"/>
      <arg type="i" direction="out" name="height"/>
    </method>
    <method name="MoveWindow">
      <arg type="u" direction="in" name="id"/>
      <arg type="i" direction="in" name="x"/>
      <arg type="i" direction="in" name="y"/>
      <arg type="b" direction="out" name="ok"/>
    </method>
    <method name="ShowClickRing">
      <arg type="i" direction="in" name="x"/>
      <arg type="i" direction="in" name="y"/>
      <arg type="b" direction="out" name="ok"/>
    </method>
    <method name="SetActive">
      <arg type="b" direction="in" name="active"/>
      <arg type="b" direction="out" name="ok"/>
    </method>
    <method name="SetWindowHidden">
      <arg type="u" direction="in" name="id"/>
      <arg type="b" direction="in" name="hidden"/>
      <arg type="b" direction="in" name="passthrough"/>
      <arg type="b" direction="out" name="ok"/>
    </method>
    <signal name="StopRequested"/>
    <signal name="ToggleRequested"/>
  </interface>
</node>
`;

class KalinoShellService {
    constructor(extension) {
        this._extension = extension;
    }

    /**
     * Return a JSON array of visible normal windows on the active workspace in
     * front-to-back stacking order.
     *
     * @returns {string}
     */
    ListWindows() {
        const activeWorkspace = global.workspace_manager.get_active_workspace();
        const actors = global.get_window_actors();
        const candidates = [];

        for (const actor of actors) {
            const win = actor.get_meta_window?.();
            if (!win)
                continue;
            if (win.get_window_type() !== Meta.WindowType.NORMAL)
                continue;
            if (win.minimized || !win.showing_on_its_workspace())
                continue;
            if (activeWorkspace && !win.located_on_workspace(activeWorkspace))
                continue;
            candidates.push(win);
        }

        if (candidates.length === 0)
            return '[]';

        // sort_windows_by_stacking returns back-to-front; reverse for front-to-back.
        const ordered = global.display.sort_windows_by_stacking(candidates).reverse();
        const result = [];

        for (const win of ordered) {
            const rect = win.get_frame_rect();
            if (!rect || rect.width <= 0 || rect.height <= 0)
                continue;

            const rawPid = win.get_pid();
            const pid = Number.isFinite(rawPid) && rawPid > 0 ? rawPid : 0;

            result.push({
                id: win.get_id(),
                title: win.get_title() ?? '',
                wm_class: win.get_wm_class() ?? win.get_wm_class_instance() ?? '',
                pid,
                x: Math.round(rect.x),
                y: Math.round(rect.y),
                width: Math.round(rect.width),
                height: Math.round(rect.height),
                focused: Boolean(win.has_focus()),
                minimized: Boolean(win.minimized),
                above: Boolean(win.is_above()),
            });
        }

        return JSON.stringify(result);
    }

    /**
     * Activate and raise a window by its stable MetaWindow ID.
     *
     * @param {number} id
     * @returns {boolean}
     */
    FocusWindow(id) {
        const win = this._findWindowById(id);
        if (!win)
            return false;

        if (win.minimized)
            win.unminimize();

        win.activate(global.get_current_time());
        return true;
    }

    /**
     * Toggle always-on-top state for a window by its stable MetaWindow ID.
     *
     * @param {number} id
     * @param {boolean} above
     * @returns {boolean}
     */
    SetAbove(id, above) {
        const win = this._findWindowById(id);
        if (!win)
            return false;

        if (above)
            win.make_above();
        else
            win.unmake_above();

        return true;
    }

    /**
     * Return the logical work area [x, y, width, height] for the monitor
     * containing the window `id` (or the primary monitor if `id` is 0 or unknown).
     *
     * @param {number} id
     * @returns {[number, number, number, number]}
     */
    GetWorkArea(id) {
        const win = id ? this._findWindowById(id) : null;
        let monitorIdx = win ? win.get_monitor() : Main.layoutManager.primaryIndex;
        if (!Number.isInteger(monitorIdx) ||
            monitorIdx < 0 ||
            monitorIdx >= Main.layoutManager.monitors.length)
            monitorIdx = Main.layoutManager.primaryIndex;

        const area = Main.layoutManager.getWorkAreaForMonitor(monitorIdx);
        if (!area)
            return [0, 0, 0, 0];

        return [
            Math.round(area.x),
            Math.round(area.y),
            Math.round(area.width),
            Math.round(area.height),
        ];
    }

    /**
     * Move a normal, non-minimized, non-fullscreen, non-maximized window to
     * global logical coordinates (x, y) by its stable MetaWindow ID.
     *
     * @param {number} id
     * @param {number} x
     * @param {number} y
     * @returns {boolean}
     */
    MoveWindow(id, x, y) {
        if (!Number.isFinite(x) || !Number.isFinite(y))
            return false;

        const win = this._findWindowById(id);
        if (!win)
            return false;
        if (win.get_window_type() !== Meta.WindowType.NORMAL)
            return false;
        if (win.minimized || win.is_fullscreen() ||
            win.maximized_horizontally || win.maximized_vertically)
            return false;

        win.move_frame(false, Math.round(x), Math.round(y));
        return true;
    }

    /**
     * Render a transient, non-reactive click ring at global logical coordinates (x, y).
     *
     * @param {number} x
     * @param {number} y
     * @returns {boolean}
     */
    ShowClickRing(x, y) {
        return this._extension.showClickRing(x, y);
    }

    /**
     * Toggle active-run single-key Esc capture on behalf of the calling D-Bus client.
     * Uses the GJS *Async convention so we receive `invocation` and can track
     * `invocation.get_sender()` for automatic cleanup if the client disconnects or crashes.
     *
     * @param {[boolean]} params
     * @param {Gio.DBusMethodInvocation} invocation
     */
    SetActiveAsync([active], invocation) {
        const sender = invocation.get_sender();
        const ok = this._extension.setActive(sender, Boolean(active));
        invocation.return_value(new GLib.Variant('(b)', [ok]));
    }

    /**
     * Temporarily hide a normal window from compositor rendering (and optionally pointer
     * hit-testing when `passthrough` is true) on behalf of the calling D-Bus client.
     * Tracks `invocation.get_sender()` and arms a safety timeout so the window can never
     * stay stuck hidden if the client disconnects, crashes, or hangs.
     *
     * @param {[number, boolean, boolean]} params
     * @param {Gio.DBusMethodInvocation} invocation
     */
    SetWindowHiddenAsync([id, hidden, passthrough], invocation) {
        const sender = invocation.get_sender();
        const ok = this._extension.setWindowHidden(
            sender,
            id,
            Boolean(hidden),
            Boolean(passthrough),
        );
        invocation.return_value(new GLib.Variant('(b)', [ok]));
    }

    _findWindowById(id) {
        for (const actor of global.get_window_actors()) {
            const win = actor.get_meta_window?.();
            if (win && win.get_id() === id)
                return win;
        }
        return null;
    }
}

export default class KalinoShellExtension extends Extension {
    enable() {
        this._activeRings = new Set();
        this._activeSenders = new Map();
        this._hiddenWindows = new Map();
        this._hiddenSenderWatches = new Map();
        this._activeKeybindingRegistered = false;
        this._toggleKeybindingRegistered = false;
        this._service = new KalinoShellService(this);
        this._dbusObj = Gio.DBusExportedObject.wrapJSObject(DBUS_IFACE_XML, this._service);
        this._dbusObj.export(Gio.DBus.session, OBJECT_PATH);
        this._ownerId = Gio.bus_own_name(
            Gio.BusType.SESSION,
            BUS_NAME,
            Gio.BusNameOwnerFlags.NONE,
            null,
            null,
            null,
        );
        this._registerShortcuts();
    }

    disable() {
        this._restoreAllHiddenWindows();
        this._clearActiveSenders();
        this._unregisterActiveStopShortcut();
        this._unregisterShortcuts();
        this._clearClickRings();

        if (this._dbusObj) {
            this._dbusObj.unexport();
            this._dbusObj = null;
        }

        if (this._ownerId) {
            Gio.bus_unown_name(this._ownerId);
            this._ownerId = 0;
        }

        this._service = null;
    }

    _registerShortcuts() {
        this._keybindingRegistered = false;
        this._toggleKeybindingRegistered = false;
        this._settings = null;

        try {
            this._settings = this.getSettings();
        } catch (err) {
            console.warn(
                `Kalino: failed to load GSettings schema ` +
                `(compile schemas with 'glib-compile-schemas schemas/' to enable shortcuts): ${err.message}`,
            );
            this._settings = null;
            return;
        }

        try {
            Main.wm.addKeybinding(
                STOP_SHORTCUT_KEY,
                this._settings,
                Meta.KeyBindingFlags.NONE,
                Shell.ActionMode.NORMAL | Shell.ActionMode.OVERVIEW,
                () => this._onStopShortcut(),
            );
            this._keybindingRegistered = true;
        } catch (err) {
            console.warn(
                `Kalino: failed to register '${STOP_SHORTCUT_KEY}' keybinding ` +
                `(compile schemas with 'glib-compile-schemas schemas/' to enable): ${err.message}`,
            );
            this._keybindingRegistered = false;
        }

        try {
            Main.wm.addKeybinding(
                TOGGLE_SHORTCUT_KEY,
                this._settings,
                Meta.KeyBindingFlags.IGNORE_AUTOREPEAT,
                Shell.ActionMode.NORMAL | Shell.ActionMode.OVERVIEW,
                () => this._onToggleShortcut(),
            );
            this._toggleKeybindingRegistered = true;
        } catch (err) {
            console.warn(
                `Kalino: failed to register '${TOGGLE_SHORTCUT_KEY}' keybinding ` +
                `(recompile schemas with 'glib-compile-schemas schemas/' to enable): ${err.message}`,
            );
            this._toggleKeybindingRegistered = false;
        }
    }

    _unregisterShortcuts() {
        if (this._keybindingRegistered) {
            Main.wm.removeKeybinding(STOP_SHORTCUT_KEY);
            this._keybindingRegistered = false;
        }
        if (this._toggleKeybindingRegistered) {
            Main.wm.removeKeybinding(TOGGLE_SHORTCUT_KEY);
            this._toggleKeybindingRegistered = false;
        }
        this._settings = null;
    }

    /**
     * Track whether a D-Bus client (`sender`) currently has an active agent run.
     * Single-key Esc capture is bound only while at least one tracked client is active,
     * and is immediately released if the client calls SetActive(false) or vanishes from D-Bus.
     *
     * @param {string|null} sender
     * @param {boolean} active
     * @returns {boolean}
     */
    setActive(sender, active) {
        if (!sender || !this._activeSenders)
            return false;

        if (active) {
            if (!this._settings)
                return false;

            if (!this._activeSenders.has(sender)) {
                const watchId = Gio.bus_watch_name(
                    Gio.BusType.SESSION,
                    sender,
                    Gio.BusNameWatcherFlags.NONE,
                    null,
                    () => this._onActiveSenderVanished(sender),
                );
                this._activeSenders.set(sender, watchId);
            }
            return this._registerActiveStopShortcut();
        }

        this._removeActiveSender(sender);
        if (this._activeSenders.size === 0)
            this._unregisterActiveStopShortcut();
        return true;
    }

    _onActiveSenderVanished(sender) {
        if (!this._activeSenders?.has(sender))
            return;

        this._removeActiveSender(sender);
        if (this._activeSenders.size === 0)
            this._unregisterActiveStopShortcut();
    }

    _removeActiveSender(sender) {
        if (!this._activeSenders)
            return;

        const watchId = this._activeSenders.get(sender);
        if (watchId !== undefined) {
            this._activeSenders.delete(sender);
            if (watchId)
                Gio.bus_unwatch_name(watchId);
        }
    }

    _clearActiveSenders() {
        if (!this._activeSenders)
            return;

        for (const watchId of this._activeSenders.values()) {
            if (watchId)
                Gio.bus_unwatch_name(watchId);
        }
        this._activeSenders.clear();
        this._activeSenders = null;
    }

    _registerActiveStopShortcut() {
        if (this._activeKeybindingRegistered)
            return true;
        if (!this._settings)
            return false;

        try {
            Main.wm.addKeybinding(
                ACTIVE_STOP_SHORTCUT_KEY,
                this._settings,
                Meta.KeyBindingFlags.IGNORE_AUTOREPEAT,
                Shell.ActionMode.NORMAL | Shell.ActionMode.OVERVIEW,
                () => this._onStopShortcut(),
            );
            this._activeKeybindingRegistered = true;
            return true;
        } catch (err) {
            console.warn(
                `Kalino: failed to register dynamic '${ACTIVE_STOP_SHORTCUT_KEY}' keybinding: ${err.message}`,
            );
            this._activeKeybindingRegistered = false;
            return false;
        }
    }

    _unregisterActiveStopShortcut() {
        if (this._activeKeybindingRegistered) {
            Main.wm.removeKeybinding(ACTIVE_STOP_SHORTCUT_KEY);
            this._activeKeybindingRegistered = false;
        }
    }

    _onStopShortcut() {
        if (!this._dbusObj)
            return;

        try {
            this._dbusObj.emit_signal('StopRequested', null);
        } catch (err) {
            console.warn(`Kalino: failed to emit StopRequested signal: ${err.message}`);
        }
    }

    _onToggleShortcut() {
        if (!this._dbusObj)
            return;

        try {
            this._dbusObj.emit_signal('ToggleRequested', null);
        } catch (err) {
            console.warn(`Kalino: failed to emit ToggleRequested signal: ${err.message}`);
        }
    }

    /**
     * Temporarily hide or restore a normal window on behalf of `sender`.
     *
     * - When `passthrough` is false (screenshot capture): hides the compositor actor
     *   (`actor.hide()`) and queues a stage redraw so PipeWire ScreenCast captures a clean
     *   frame without focus changes or minimize animations.
     * - When `passthrough` is true (overlapping pointer action): also minimizes the window
     *   (suppressing WM transitions) so Mutter stops routing Wayland pointer events to it.
     *
     * @param {string|null} sender
     * @param {number} id
     * @param {boolean} hidden
     * @param {boolean} passthrough
     * @returns {boolean}
     */
    setWindowHidden(sender, id, hidden, passthrough) {
        if (!sender || !this._hiddenWindows || !this._hiddenSenderWatches)
            return false;

        if (hidden) {
            const pair = this._findActorAndWindowById(id);
            if (!pair)
                return false;
            const {actor, win} = pair;
            if (win.get_window_type() !== Meta.WindowType.NORMAL)
                return false;

            let entry = this._hiddenWindows.get(id);
            if (!entry) {
                entry = {
                    senderCounts: new Map(),
                    passthrough: false,
                    wasAbove: Boolean(win.is_above()),
                    wasMinimizedByUs: false,
                    timeoutId: 0,
                };
                this._hiddenWindows.set(id, entry);
            }

            const prevCount = entry.senderCounts.get(sender) ?? 0;
            entry.senderCounts.set(sender, prevCount + 1);
            this._watchHiddenSender(sender, id);

            // Apply visual hide on the compositor actor immediately.
            actor.remove_all_transitions();
            actor.hide();

            // Upgrade to input passthrough when requested by temporarily minimizing the window
            // so Mutter's Wayland pointer hit-testing routes events to the window underneath.
            if (passthrough && !entry.passthrough) {
                entry.passthrough = true;
                if (!win.minimized) {
                    entry.wasMinimizedByUs = true;
                    win.minimize();
                    actor.remove_all_transitions();
                    actor.hide();
                }
            }

            this._armHiddenSafetyTimeout(id, entry);
            global.stage.queue_redraw();
            return true;
        }

        // Release hide reference for this sender (idempotent if already restored).
        const entry = this._hiddenWindows.get(id);
        if (!entry)
            return true;

        const prevCount = entry.senderCounts.get(sender) ?? 0;
        if (prevCount <= 1) {
            entry.senderCounts.delete(sender);
            this._untrackHiddenSenderWindow(sender, id);
        } else {
            entry.senderCounts.set(sender, prevCount - 1);
        }

        if (entry.senderCounts.size === 0)
            this._restoreHiddenWindow(id);

        return true;
    }

    _findActorAndWindowById(id) {
        for (const actor of global.get_window_actors()) {
            const win = actor.get_meta_window?.();
            if (win && win.get_id() === id)
                return {actor, win};
        }
        return null;
    }

    _armHiddenSafetyTimeout(id, entry) {
        if (entry.timeoutId) {
            GLib.source_remove(entry.timeoutId);
            entry.timeoutId = 0;
        }
        entry.timeoutId = GLib.timeout_add(
            GLib.PRIORITY_DEFAULT,
            HIDDEN_SAFETY_TIMEOUT_MS,
            () => {
                entry.timeoutId = 0;
                this._restoreHiddenWindow(id);
                return GLib.SOURCE_REMOVE;
            },
        );
    }

    _watchHiddenSender(sender, id) {
        let info = this._hiddenSenderWatches.get(sender);
        if (!info) {
            const watchId = Gio.bus_watch_name(
                Gio.BusType.SESSION,
                sender,
                Gio.BusNameWatcherFlags.NONE,
                null,
                () => this._onHiddenSenderVanished(sender),
            );
            info = {watchId, windowIds: new Set()};
            this._hiddenSenderWatches.set(sender, info);
        }
        info.windowIds.add(id);
    }

    _untrackHiddenSenderWindow(sender, id) {
        const info = this._hiddenSenderWatches?.get(sender);
        if (!info)
            return;
        info.windowIds.delete(id);
        if (info.windowIds.size === 0) {
            this._hiddenSenderWatches.delete(sender);
            if (info.watchId)
                Gio.bus_unwatch_name(info.watchId);
        }
    }

    _onHiddenSenderVanished(sender) {
        const info = this._hiddenSenderWatches?.get(sender);
        if (!info)
            return;

        this._hiddenSenderWatches.delete(sender);
        if (info.watchId)
            Gio.bus_unwatch_name(info.watchId);

        for (const id of [...info.windowIds]) {
            const entry = this._hiddenWindows?.get(id);
            if (!entry)
                continue;
            entry.senderCounts.delete(sender);
            if (entry.senderCounts.size === 0)
                this._restoreHiddenWindow(id);
        }
    }

    _restoreHiddenWindow(id) {
        const entry = this._hiddenWindows?.get(id);
        if (!entry)
            return;

        this._hiddenWindows.delete(id);
        if (entry.timeoutId) {
            GLib.source_remove(entry.timeoutId);
            entry.timeoutId = 0;
        }
        for (const sender of [...entry.senderCounts.keys()])
            this._untrackHiddenSenderWindow(sender, id);
        entry.senderCounts.clear();

        const pair = this._findActorAndWindowById(id);
        if (!pair)
            return;

        const {actor, win} = pair;
        if (entry.wasMinimizedByUs && win.minimized)
            win.unminimize();

        actor.remove_all_transitions();
        actor.set_scale(1.0, 1.0);
        actor.opacity = 255;
        actor.show();

        if (entry.wasAbove && !win.is_above())
            win.make_above();

        global.stage.queue_redraw();
    }

    _restoreAllHiddenWindows() {
        if (this._hiddenWindows) {
            for (const id of [...this._hiddenWindows.keys()])
                this._restoreHiddenWindow(id);
            this._hiddenWindows.clear();
            this._hiddenWindows = null;
        }
        if (this._hiddenSenderWatches) {
            for (const info of this._hiddenSenderWatches.values()) {
                if (info.watchId)
                    Gio.bus_unwatch_name(info.watchId);
            }
            this._hiddenSenderWatches.clear();
            this._hiddenSenderWatches = null;
        }
    }

    showClickRing(x, y) {
        if (!Number.isFinite(x) || !Number.isFinite(y))
            return false;

        if (!this._activeRings)
            return false;

        while (this._activeRings.size >= MAX_ACTIVE_RINGS) {
            const oldest = this._activeRings.values().next().value;
            if (oldest)
                oldest();
            else
                break;
        }

        const half = Math.floor(RING_SIZE / 2);
        const ring = new St.Widget({
            reactive: false,
            can_focus: false,
            track_hover: false,
            width: RING_SIZE,
            height: RING_SIZE,
            x: Math.round(x) - half,
            y: Math.round(y) - half,
            opacity: 235,
            scale_x: 0.85,
            scale_y: 0.85,
            pivot_point: new Graphene.Point({x: 0.5, y: 0.5}),
            style: 'border: 3px solid #1468ed; border-radius: 999px; background-color: transparent;',
        });

        let cleaned = false;
        let timeoutId = 0;

        const cleanup = () => {
            if (cleaned)
                return;
            cleaned = true;

            if (timeoutId) {
                GLib.source_remove(timeoutId);
                timeoutId = 0;
            }

            this._activeRings?.delete(cleanup);

            if (ring.get_parent())
                ring.get_parent().remove_child(ring);
            ring.destroy();
        };

        this._activeRings.add(cleanup);
        Main.uiGroup.add_child(ring);

        timeoutId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, RING_CLEANUP_SAFETY_MS, () => {
            timeoutId = 0;
            cleanup();
            return GLib.SOURCE_REMOVE;
        });

        ring.ease({
            scale_x: 1.35,
            scale_y: 1.35,
            opacity: 0,
            duration: RING_DURATION_MS,
            mode: Clutter.AnimationMode.EASE_OUT_QUAD,
            onComplete: cleanup,
        });

        return true;
    }

    _clearClickRings() {
        if (!this._activeRings)
            return;

        for (const cleanup of [...this._activeRings])
            cleanup();

        this._activeRings.clear();
        this._activeRings = null;
    }
}
