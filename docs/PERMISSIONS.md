# HID permissions

Charlotte talks to devices through user-space HID. On Linux that means
`/dev/hidraw*`, which most distributions create as `root:root 0600` or
`root:plugdev 0660`. Without a udev rule, the app sees the device and then gets
`permission denied`.

Nothing in Charlotte needs root after this one step.

## Linux

Check the state:

```sh
charlotte --permissions
```

It lists every Logitech/Razer hidraw node and whether the current user can open
it. Exit code `3` means at least one device is blocked.

Grant access, one of:

```sh
charlotte --install-udev          # polkit prompt, writes the rule, reloads udev
```

If `pkexec` is not available, the command prints the exact `sudo` lines. The rule
is:

```udev
SUBSYSTEM=="hidraw", ATTRS{idVendor}=="046d", TAG+="uaccess"
SUBSYSTEM=="hidraw", ATTRS{idVendor}=="1532", TAG+="uaccess"
```

Installed at `/etc/udev/rules.d/60-charlotte.rules`. Reload and re-plug:

```sh
sudo udevadm control --reload-rules
sudo udevadm trigger --subsystem-match=hidraw
```

`uaccess` grants the currently seated user, not every user and not the whole
`plugdev` group, so the rule stays narrow. It covers Logitech (`046d`) and Razer
(`1532`) only.

In the app, the empty Devices view has a **Grant HID access** button that runs the
same helper.

### Packages

- **NixOS / Arch / tarball:** the package installs the rule; the NixOS module adds
  it to `services.udev.extraRules`.
- **AppImage:** no package manager, so run `charlotte --install-udev` once.
- **Flatpak:** the manifest uses `--device=all`, which exposes `/dev/hidraw*`.
  No host udev rule is required inside the sandbox.

## Windows

HID feature reports through `hidapi` do not need administrator rights. Windows
UAC is only relevant if the vendor driver is missing and has to be installed.

- Run Charlotte as the normal user. Do not "Run as administrator": the tray,
  autostart, and config paths are per-user.
- If a device is missing, check Device Manager and install the vendor driver for
  that model once. After that, no elevation is needed.
- Vendor apps (Synapse, G HUB, LGS) can hold the device. Charlotte detects them
  and shows a warning on the device page; quitting the vendor app is enough.

## macOS

Not supported. The module host runs, but no backend claims devices.

## Why not a background service

A system daemon would need its own IPC, authentication, and update path. The udev
rule plus per-user `hidraw` access gives the same result with one prompt, and the
app never runs as root.
