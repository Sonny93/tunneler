# Roadmap

What Tunneler does today, what comes next, what needs testing on real machines, and what it does not do yet. The reasons behind the main choices are on the [Design decisions](./decisions) page.

## Shipped

### Tunnels
- Local (`-L`), remote (`-R`) and dynamic SOCKS5 (`-D`) forwards.
- One SSH session per host, shared by all its tunnels and closed shortly after the last one stops.
- Automatic reconnection with exponential backoff and jitter. A lost link puts the tunnels in a reconnecting state instead of failing them.
- Per-tunnel state, byte counters, active connections and a live log.
- A passive health mark: a refused connection to the target marks it unreachable. A one-off check on request (`tunneler check`, or "Check the target" in the UI).
- Temporary tunnels, started from the CLI with OpenSSH syntax (`tunneler up <host> -L 3333`), kept only while the daemon runs and savable into the config.
- Standby: a tunnel holds its local port and opens the SSH session on the first connection, then goes back to standby after a quiet period. Optional notification or sound when it wakes or fails to wake, with a volume setting for the synthesized sounds. Awake tunnels can be sent back to standby by hand, one at a time, by tag or all at once.
- X server check: before X11 or a launcher starts, Tunneler looks for an X server on the local display. When none runs, it can start an installed VcXsrv or Xming (ask, always or never), or warns that windows will not appear.
- X11 forwarding without the `xauth` binary, with an anchor per host and saved launchers.

### SSH
- Embedded client: no system `ssh` needed.
- A complete `ssh_config` parser, checked against `ssh -G`: `Host`, `Match`, `Include`, tokens, `ProxyJump`, `ProxyCommand`, keepalive options.
- Authentication in OpenSSH order: agent (Unix socket, OpenSSH named pipe or Pageant), key files (OpenSSH, PKCS#8, PuTTY), keyboard-interactive, password.
- Key passphrases can be remembered for the session or in the OS keyring. Passwords are never remembered.
- A `known_hosts` parser with wildcards, negation, hashed entries, `@revoked` and `StrictHostKeyChecking`. A changed host key is a hard failure.

### Tunnels started outside Tunneler
- Detection of `ssh` processes that hold a configured tunnel's port, and of `ssh` tunnels that are not configured at all.
- Adopt, kill, ignore or import them as a configured tunnel.
- Ports held by other programs are shown as conflicts, with the program and its pid.

### Interface
- Tray icon: the Tunneler logo, coloured by the global state, with a tooltip that sums it up and a menu to toggle tags.
- On-demand window: the process exits when the window closes, the tunnels keep running in the daemon.
- Tunnel list grouped by host, with tags, multi-selection, context menus and a command palette (Ctrl+K).
- Detail drawer with live logs and metrics, an "Import and export" drawer (`ssh_config`, pasted `ssh -L` scripts, devslot and files). The drawers slide in and out.
- A settings window with vertical tabs (General, Connection, Standby, Opening, Secrets), one "Save" for everything including your applications, a count of errors on each tab, a confirmation before discarding changes however you close the window (Cancel, Escape, a click outside or the close button), and one command per tab in the palette.
- Open a tunnel in the browser or in an application picked from the target port (VNC, RDP, any command you add). A detected application can be customized, for example to point at a portable copy. A setting makes tunnels without a saved application always open in the browser, and a double-click on a row opens the tunnel.
- This documentation, in English and French, opened from the app with F1.
- Dark and light themes that follow the system.
- English and French, for the window, the tray and the notifications. The language follows the system or is picked in the settings.

### Command line
- `tunneler up`, `down`, `status`, `list`, `open`, `check`, `export`, `import`, `devslot`, `quit` and `purge`, with `--json` output and documented exit codes.
- `tunneler desktop-entry install` gives the Linux archive an application menu entry and icons; the daemon keeps the entry pointing at the current `tunneler-ui`, and `tunneler purge` removes it.
- Tunnels are selected by port, by `host:port` or by tag.

### Export and import
- Move tunnels to another computer: `tunneler export` and the "File" tab of the "Import and export" drawer write tunnels, with their tags, open options and standby, to a file, and `tunneler import` or the same tab reads it back with a preview. See [Move tunnels to another computer](/guide/export-import).
- The import only adds: a tunnel you already have is never changed or removed. Identical tunnels and port conflicts are skipped and named, hosts can be remapped, an application missing here is dropped, and risky tunnels start unchecked. A raw `tunnels.toml` is accepted too.
- The conflict detection (already configured, port already used, repeated in the import) lives in the daemon and is shared by every import source: the file, `ssh_config`, pasted scripts and devslot.
- Host name rule: an alias that is not made of letters, digits and `. _ - : @ [ ]`, or that starts with `-`, is refused when creating or importing a tunnel, and never resolved or connected (stricter than the OpenSSH 9.6 rule, CVE-2023-51385).

### devslot
- Discovery from the "Import and export" drawer: list the instances of a host with `ds ls --json`, start tunnels to their ports (temporary or saved, tagged `devslot` and `ds-<project>`), open web ports at `http://<label>.localhost:<port>`, and clean up the tunnels whose port is gone. See [Tunnels from devslot](/guide/devslot).
- One-step open: `tunneler devslot <host> <instance>`, or a `tunneler://devslot/<host>/<instance>` link that opens Tunneler and asks for confirmation first, tunnels the web ports of the instance and opens the browser. The short form `tunneler://ds/<host>/<code>` names the instance by the hexadecimal end of its name and is resolved on the host after the confirmation (protocol version 8). A host can be trusted from that confirmation (opt-in checkbox): its links then open without asking, 3 per 60 seconds at most, with a toast to undo; the list is managed in Settings, General.
- The server test: before opening the browser, the application port is tested once through the tunnel. When nothing listens, the browser stays closed, the tunnels stay up, and the command exits with 7 (the window shows the message).

### Distribution
- Install from a clone on Linux: `scripts/install.sh` builds the daemon and the window, installs them in `~/.cargo/bin` and writes the menu entry.
- Windows installer (per user or per machine), Debian package, portable zip, tar.gz, and an AppImage of the UI.
- Portable mode: everything lives next to the executables. The Windows zip is portable; the Linux tar.gz is not, unless you create the `portable` file. The daemon copies the tunnels of a single earlier portable copy next to it, and `tunneler status` shows the configuration file in use.
- `tunneler purge` removes every trace the program left on the machine.
- Signed updates from GitHub releases, applied automatically for the Windows installer and offered as a link for the other forms. A check runs when the window opens, or on demand from the settings and the palette.
- Daemon memory: about 17 to 25 MiB. The UI only uses memory while its window is open.

## Next

- Whatever the [Needs testing](#needs-testing) section turns up.

## Needs testing

Most of the code runs in automated tests against an in-process SSH server. Real machines are what is missing. If you try any of these, an issue with the result, good or bad, helps.

### Windows
- **Installer.** Install for the current user and for all users, with and without the shortcuts. Update from the previous version (the tunnels should come back). Uninstall with and without the "remove my tunnels and settings" box: nothing should be left behind.
- **Everything the daemon does on Windows.** It compiles and passes lint but has not been exercised on every path: the named pipe, the tray, launch at login, the credential manager, the OpenSSH agent and Pageant, `ProxyCommand` and `Match exec`, detection of VNC and RDP clients, detached launch.
- **Notifications.** A toast should appear under the name Tunneler without a Start menu shortcut.
- **Standby sounds.** Listen to all of them, including with the "Notification" sound set to "(None)" in the Windows sound scheme. Check that none ends abruptly (each rings out, then 150 ms of silence) and that the volume slider is neither too quiet at 5 % nor too loud at 100 %.
- **X server start.** Starting VcXsrv from the "Ask me" dialog and from the X11 drawer was checked: windows forwarded to it appear. Still to try: Xming, the "Start it" and "Don't start it" values, and an X11 launcher drawing through the started server.
- **Screen reader and display.** NVDA with the UI, Windows high contrast mode, and 200% zoom with no horizontal scrolling.

### Linux
- **Debian package.** Install, run, update and remove the `.deb`.
- **Tar.gz upgrade under mise.** Install a version that still ships `portable`, add tunnels, then `mise upgrade` to the new one: the daemon should copy `tunnels.toml` and `state.toml` to the user's directories and log it, and the old folder should stay untouched. Then check that `mise upgrade --no-prune` keeps the old version.
- **Sounds and notifications.** Standby sounds on a real desktop with PipeWire (`pw-play -`), and with PulseAudio only (`paplay`, never tried). D-Bus notifications.
- **Tray under KDE.**
- **Application menu entry of the archive.** Checked on KDE, installed by the mise `postinstall` line of the [getting started](/guide/getting-started#linux) page: the entry, its icon, and the window grouping under it. Still to try: GNOME, and a `mise upgrade` from a version that already has the entry (the `postinstall` line should point it at the new folder).
- **Screen reader.** Orca, listened to by a person. The keyboard pass and the accessibility tree were checked.
- **Memory.** The UI weighs about 410 MiB PSS under Xvfb with software rendering. A real desktop with a GPU should be lower: a measurement would confirm it.

### Both
- **devslot discovery.** Checked against a real host: discover, start temporary tunnels (including on a port already used locally), open a web port in the browser. Still to check: saved tunnels, stop an instance and discover again (the stale tunnels should go or be asked about), a host where `ds` is missing from the non-interactive `PATH` (with and without `devslot_path`), and an instance with a forced port.
- **devslot link.** Checked on Linux with `tunneler desktop-entry install`: `tunneler devslot` against a real host (a main checkout and a worktree, run twice), and a link opened with `xdg-open`. Still to check: click a `tunneler://devslot/...` link after installing the Windows installer and the `.deb`: the confirmation should name the host and the instance. The prompts Chrome and Firefox show before opening an external application. In claude.ai and in Claude Code Remote Control, a `tunneler://devslot/...` link and a short `tunneler://ds/<host>/<hash>` link should be clickable and open the confirmation. When the window is already open on Windows, it should come to the front. With NVDA and Orca: the confirmation, the busy state and a failure (read once, starting with what went wrong). And `tunneler devslot --no-open`. The server test: on a stopped instance the command prints the message and exits with 7, and after `ds up` the same command opens the browser. Short link: click a `tunneler://ds/<host>/<hash>` link against a real host (one match, none, and two instances with the same ending). Trusted host: check the box once, click a second link (it opens without a dialog, the toast offers the undo and only removes what the link created), click four links in a minute (the fourth asks), remove the host in the settings (the next link asks again), with NVDA and Orca on the checkbox, the toast and the settings list.
- **Export and import.** The native file dialogs of the "File" tab on Windows and on Linux: cancelling, a long path, a file that cannot be written. A real move from a Windows computer to a Linux laptop: export, copy, import, host remapping, the risky tunnels, then start the tunnels. A screen reader pass on the "File" tab: the filters, the preview with its statuses and risks read as text, the alias choice, and the announced result.
- **X11.** VcXsrv on Windows and Xorg or Xwayland on Linux, against a real `sshd`: a remote `xeyes` should show up without `xauth`.
- **Applications installed while Tunneler runs.** Install TigerVNC, Remmina or FreeRDP while Tunneler runs, then open the window: the application should show in Settings › Opening without a restart, and a tunnel on its port should open in it.
- **SOCKS.** `curl --socks5` through a dynamic tunnel to a real `sshd`.
- **The UI as a person sees it.** Forced standby (menu, selection bar, right-click on "All tunnels", tray entry), the drawers, the settings window and its tabs, the command palette, the collapsed side panel, tag rename and delete, the opening form and the applications section, standby badges, tooltips, right-click and multi-selection.
- **Closing the settings window with unsaved changes.** Escape, a click outside and the close button should each ask "Discard your changes?". "Keep editing" should put the focus back on the field you were editing.
- **Notifications.** With Orca (Linux) or NVDA (Windows): toasts are announced, including while a drawer or a dialog is open, warnings politely and errors assertively. F8 should reach the toasts and take you back, and Escape should close the focused one. At the minimum window size, a toast that stays until closed should not fully hide the focused control of an open drawer.
- **Passphrase prompt.** Pressing Enter should submit it. The test environment cannot check it.
- **Accessibility pass on the release binaries.** WCAG 2.2 AA, on both systems. Beyond the points above: focus ring visibility in both themes, the arrow keys and Enter in the palette, the passphrase prompt taking focus, field errors being read when the field gets focus, the import checkboxes and warnings, system colour scheme, touch target size, and the CLI with `NO_COLOR=1`, `TERM=dumb` and without a terminal. The [accessibility rules](/contributing/accessibility) say what is expected.

## Known limitations

### SSH
- `ssh_config`: named ports, `~user/` paths, file permission checks and `CanonicalizeHostname` are not supported. `localnetwork`, `version`, `sessiontype` and `command` never match in a `Match` line. `~` expands from `$HOME`, not from the passwd entry. The Windows behaviours (`%PROGRAMDATA%`, `cmd /C`, globs) are untested.
- Host certificates are refused, so `@cert-authority` entries cannot be used. Revocation of the key inside a certificate is not checked, only that of the CA.
- `AddKeysToAgent` is not implemented. User certificates are wired in without an integration test. Only the OpenSSH key format is tested end to end.
- A jump host is not shared between two targets: each target opens its own connection to it.

### Tunnels
- Standby works for local and dynamic tunnels only. A remote tunnel listens on the server, so it needs a session.
- There is no periodic health probe, so a dead target is only noticed when a connection to it fails or when you ask for a check.
- Reloading a config where a setting goes from absent to its explicit default restarts the tunnel.
- X11: a host with no tunnel has no group, so no X11 access in the UI. The display of launchd on macOS is not supported, and X11 anchors are not restored at launch.

### Tunnels started elsewhere
- Without an open UI there is no periodic scan: `tunneler status` shows the last one.
- The `ssh` destination is not compared when matching a tunnel.
- On Linux, sockets of another user show no pid without root.
- There is no `adopt`, `kill` or `ignore` on the command line.

### devslot discovery
- The `tunneler://` link is not registered by the Windows portable zip, the AppImage or macOS: use the command there. Browsers usually ask before opening an external application, and a terminal may not make the link clickable.
- The alias in a link comes from the server's devslot configuration. A computer that knows the server under another alias gets links that fail as an unknown alias: type `tunneler devslot` with its own alias.
- `tunneler devslot` tunnels web ports only, and not those below 1024. Services such as a database, and stale saved tunnels that need a decision, are left to the "Import and export" drawer.
- A link to a trusted host shows nothing on screen while it opens, and the opening cannot be cancelled: screen readers hear an announcement, then one notification gives the result, with "Stop and remove".
- `devslot_path` and `devslot_persist` of a host are edited by hand in `tunnels.toml`; the window does not write them.
- When the local port differs from the remote one, links the app builds (absolute URLs in a page) still point at the remote port and do not work.

### Export and import
- There is no replace mode: an import never changes or removes a tunnel. To change one, edit it in the window.
- A tunnel whose port is already used is skipped, not moved to another port. Change the port in the file, or add the tunnel by hand.
- Settings, applications, X11 launchers and per-host settings are not carried. Copy them by hand from `tunnels.toml`.
- Two tunnels that listen on `127.0.0.1:P` and on `0.0.0.0:P` clash at the system level, but the import does not detect it: the second one fails when it starts.

### Interface and command line
- The import from a pasted script does not take `$env:DISPLAY` into `x11_display`, and the command line has no import from `ssh_config` or from scripts (`tunneler import` reads a file).
- Health times on the command line are in UTC.
- A `tunnels.toml` with CRLF line endings is not guaranteed to be rewritten identically outside the lines Tunneler changes.
- The borders of some controls from the component library are below 3:1 contrast (WCAG 1.4.11). This is accepted for now.
- WebKitGTK exposes the actions menu button as a combo box.
- The "English" and "Français" choices of the language setting are not marked with their language for screen readers: the component library cannot set `lang` on an option yet.
- Windows toasts carry the name Tunneler but no icon.
- Binaries and installers are not signed: Windows SmartScreen warns on first run.
- macOS is not maintained: no package, no CI, no tray.
