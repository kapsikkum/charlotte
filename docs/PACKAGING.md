# Packaging and distribution

This is the concrete version of PLAN §3.10. It describes the artifacts the
repository can produce today, the exact file layout, and the parts that are
still missing. Build scripts live in [`packaging/`](../packaging/README.md) and
do not build Charlotte: each one takes an existing binary.

## Matrix

| OS | Build | Portable artifact | Installed artifact |
|---|---|---|---|
| Windows x86_64 | `cargo build --release --target x86_64-pc-windows-msvc` with `-C target-feature=+crt-static` | `charlotte-<v>-windows-x86_64.zip` (`packaging/windows/portable.ps1`) | `Charlotte-<v>-windows-x86_64-setup.exe`, Inno Setup per-user (`packaging/windows/charlotte.iss`) |
| Linux x86_64 | `cargo build --release` | `charlotte-<v>-linux-x86_64.tar.zst`, optional `Charlotte-<v>-x86_64.AppImage` (`packaging/linux/package.sh`) | distro package / Nix flake, not in this directory |
| Linux x86_64 (Flatpak) | `flatpak-builder` from `packaging/flatpak/org.charlotte.Charlotte.yml` | `charlotte-<v>-x86_64.flatpak` (`flatpak build-bundle`) | signed repo in `kapsikkum/apps` |
| Linux x86_64 (NixOS) | `nix build .#charlotte` | — | `packages.<system>.charlotte` plus a NixOS module for the udev rule, owned by `flake.nix` |

Each script is idempotent: it removes only its own named artifacts and staging
directory before rebuilding, and it fails when the binary, module source
directory, or a required packaging input is missing. Neither script creates a
"valid" archive from an empty tree.

## Checksums

Both portable scripts write `sha256sums.txt` next to the artifact, in the
format `sha256sum` understands (two spaces between hash and file name). The
file is written last so it covers every artifact produced in the same run,
including the AppImage when one was built.

## Linux artifacts

### Tarball

```
charlotte-<v>-linux-x86_64.tar.zst
charlotte-<v>-linux-x86_64/
├── charlotte                  stripped release executable
├── VERSION                    "<v>\n"
├── README.md                  generated: run command, paths, udev install
├── charlotte.desktop          desktop entry, Exec=charlotte, Icon=charlotte
├── charlotte.svg              copy of design/logo.svg
├── 60-charlotte.rules         two uaccess lines: 046d and 1532
└── modules/
    ├── <id>/module.toml
    └── <id>/...
```

Only directories containing `module.toml` are copied into `modules/`, and
`modules/mock` is always skipped: it is the developer test fixture, not a
shippable module. Pass `--include-mock` to bundle it for a dev build. The
script fails if `modules/mock` appears in the staged tree without that flag,
and warns (`no modules bundled`) when no real module was staged, still exiting
0. The tarball has no install step; the user extracts it and runs
`./charlotte --modules ./modules`. Linux module discovery checks
`/usr/lib/charlotte/modules` and `/usr/local/lib/charlotte/modules`, then the
user data directory, then `./modules`, then `CHARLOTTE_MODULE_PATH`; the last
path wins on id collisions. That is why the bundled directory sits beside the
binary but still needs `--modules` or the environment variable.

### AppImage

Built only when `appimagetool` is on `PATH`; otherwise the script prints
`skip: appimagetool not found` and exits 0 so a tarball-only CI run passes.

```
dist/Charlotte.AppDir/
├── AppRun                                  sets CHARLOTTE_MODULE_PATH, execs usr/bin/charlotte
├── charlotte.desktop -> usr/share/applications/charlotte.desktop
├── charlotte.svg -> usr/share/icons/hicolor/scalable/apps/charlotte.svg
└── usr/
    ├── bin/charlotte
    ├── lib/charlotte/modules/<id>/...
    └── share/
        ├── applications/charlotte.desktop
        └── icons/hicolor/scalable/apps/charlotte.svg
```

The resulting file is `Charlotte-<v>-x86_64.AppImage`. Modules are read-only
inside the image; user modules still go to
`$XDG_DATA_HOME/charlotte/modules`. The script builds the AppDir directly and
does not invoke linuxdeploy, so any future non-system library dependencies must
be copied into the AppDir explicitly.

### udev rule

`60-charlotte.rules` must end up at
`/etc/udev/rules.d/60-charlotte.rules`, followed by
`udevadm control --reload-rules && udevadm trigger`. It contains:

```
SUBSYSTEM=="hidraw", ATTRS{idVendor}=="046d", TAG+="uaccess"
SUBSYSTEM=="hidraw", ATTRS{idVendor}=="1532", TAG+="uaccess"
```

`uaccess` grants the logged-in seat user access to the hidraw node without
root. Portable builds have no package manager, so the generated `README.md`
gives the `sudo install` command. An installed distro/Nix package must ship the
file in `/etc/udev/rules.d/` (or `/lib/udev/rules.d/` through the package
manager) and the NixOS module must replicate that.

### Installed Linux layout (not produced here)

Distro package contents, for reference:

```
/usr/bin/charlotte
/usr/lib/charlotte/modules/<id>/...
/usr/share/applications/charlotte.desktop
/usr/share/icons/hicolor/scalable/apps/charlotte.svg
/etc/udev/rules.d/60-charlotte.rules
```

## Windows artifacts

### Portable zip

```
charlotte-<v>-windows-x86_64.zip
└── charlotte-<v>-windows-x86_64/
    ├── charlotte.exe
    ├── config.toml          comment-only seed; not read from this folder
    ├── README.txt
    ├── VERSION
    └── modules/<id>/...
```

The same bundled-module rule applies: only directories with `module.toml`,
`modules/mock` excluded unless `-IncludeMock` is passed, an error if mock is
staged without the flag, and a `no modules bundled` warning (exit 0) when no
real module was staged.

Windows module discovery looks beside the executable (`<exe dir>\modules`) and
in `%LOCALAPPDATA%\charlotte\modules`, so the portable copy works unchanged
after extraction. No registry writes are required to run it; optional autostart
is a separate `HKCU` value the app manages.

### Inno Setup installer

```
Charlotte-<v>-windows-x86_64-setup.exe
```

Per-user by design:

| Setting | Value |
|---|---|
| `PrivilegesRequired` | `lowest` (no UAC prompt) |
| `PrivilegesRequiredOverridesAllowed` | `dialog` (explicit all-users override still possible) |
| Install directory | `{localappdata}\Programs\Charlotte` = `%LOCALAPPDATA%\Programs\Charlotte` |
| Modules | `{app}\modules` |
| Start Menu | `{autoprograms}\Charlotte\Charlotte` |
| Autostart | `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value `Charlotte` = `"{app}\charlotte.exe"` |
| Uninstall entry | ARP entry under `HKCU\...\Uninstall`, created by Inno |
| Config/data | untouched: `%APPDATA%\charlotte`, `%LOCALAPPDATA%\charlotte` |
| Uninstall | keeps config and data; `/PURGE` deletes both |

Per-user is the only install mode that matches the platform layer: config is in
`%APPDATA%`, everything else in `%LOCALAPPDATA%`, HID access needs no
administrator, and an all-users install would scatter one app's state across
accounts while still writing Run keys per user. The installer sets the Run
value unconditionally; Charlotte's own autostart toggle edits the same value.

Uninstall keeps `%APPDATA%\charlotte` (config) and `%LOCALAPPDATA%\charlotte`
(data, cache, state, user modules) on purpose, so a reinstall does not lose
profiles. `Charlotte-<v>-windows-x86_64-setup.exe /S` then
`"C:\Users\<user>\AppData\Local\Programs\Charlotte\unins000.exe" /PURGE` is the
clean-wipe path.

## Signing

- Windows executable: Authenticode, SHA-256, RFC 3161 timestamp. Sign
  `target\release\charlotte.exe` before zipping so the portable zip contains a
  signed binary, then sign the installer `.exe` after `iscc`.
- Windows modules: `.py`/`.toml` data only, not PE files, so no Authenticode
  signature. Module trust is handled by the module repo index and policy, not by
  this packaging layer.
- Linux: no executable signing. Releases are verified with
  `sha256sum -c sha256sums.txt`; distro and Nix packaging add their own
  signatures.
- AppImage: unsigned, no AppStream metadata yet.

`charlotte.iss` leaves signing to CI (a `SignTool` in Inno would hard-code a
certificate thumbprint). The exact `signtool` commands are in
[`packaging/README.md`](../packaging/README.md#signing).

## Releases

`.github/workflows/release.yml` publishes one GitHub release per version:

1. Bump `[workspace.package] version` in `Cargo.toml`.
2. Push to `master`. If `v<version>` already exists the build jobs are skipped,
   so routine pushes cost one short job.
3. Linux, Flatpak and Windows build in parallel. The release job only runs when
   all three succeed, then creates `v<version>` and uploads:

   - `charlotte-<v>-linux-x86_64.tar.zst`
   - `charlotte-<v>-x86_64.flatpak`
   - `charlotte-<v>-windows-x86_64.zip`
   - `sha256sums-linux.txt`, `sha256sums-windows.txt`

The tag is created by the release job, not pushed by hand. The Flatpak bundle is
the input to the signed repository in `kapsikkum/apps`; its `apps.json` entry
downloads `charlotte-<v>-x86_64.flatpak` from the latest release. A release is
never published half-built: a failed platform blocks the release job.

## CI commands

Linux:

```sh
cargo build --release -p charlotte-app
bash -n packaging/linux/package.sh
bash packaging/linux/package.sh --bin target/release/charlotte --out dist --version "$VERSION"
tar --zstd -tf dist/charlotte-"$VERSION"-linux-x86_64.tar.zst
test -x dist/charlotte-"$VERSION"-linux-x86_64/charlotte
grep -q 'Type=Application' dist/charlotte-"$VERSION"-linux-x86_64/charlotte.desktop
grep -q 'uaccess' dist/charlotte-"$VERSION"-linux-x86_64/60-charlotte.rules
! tar --zstd -tf dist/charlotte-"$VERSION"-linux-x86_64.tar.zst | grep -q 'modules/mock'
( cd dist && sha256sum -c sha256sums.txt )
```

Windows (PowerShell):

```powershell
cargo build --release --target x86_64-pc-windows-msvc
powershell -ExecutionPolicy Bypass -File packaging\windows\portable.ps1 `
  -Bin target\x86_64-pc-windows-msvc\release\charlotte.exe -Version $env:VERSION
Expand-Archive dist\charlotte-$env:VERSION-windows-x86_64.zip $env:TEMP\charlotte-smoke
Test-Path $env:TEMP\charlotte-smoke\charlotte-$env:VERSION-windows-x86_64\charlotte.exe
iscc /DMyAppVersion=$env:VERSION `
     /DBinPath=target\x86_64-pc-windows-msvc\release\charlotte.exe `
     packaging\windows\charlotte.iss
```

Smoke tests against the mock module (`--list-modules`, `--dump`) belong in the
same job. The plan's import-table assertion
(`dumpbin /dependents` shows only system DLLs) is not in these scripts.

## Not implemented

| Missing | Reason / next step |
|---|---|
| MSI | Inno Setup covers per-user install; no WiX toolchain in this environment |
| Distro `.deb`/`.rpm` | needs maintainer scripts for the udev rule; Nix flake covers this host |
| Auto-update | v1 is a manual "check for updates" against a signed manifest; no background download |
| AppImage signing / AppStream | unsigned AppImage verified by checksum only |
| `charlotte --purge` | purge is the uninstaller's `/PURGE` argument, not an app flag |
| Module update packaging | module repo (§3.14) and `docs/MODULE-REPO.md` |
| CI import-table assertion | belongs to the release workflow, not the packaging scripts |
| Windows ARM64 / Linux ARM64 | one x86_64 build per OS in v1 |

## Untested on this host

`package.sh` is exercised with `/bin/true` as a stand-in binary.

- Windows portable: `packaging/windows/portable.ps1` runs in the `windows`
  job of `.github/workflows/release.yml`, gated on a new version being
  released (`create == 'true'`).
- Inno Setup: no workflow runs `iscc`; the installer build has not been
  executed in CI (`.github/workflows/ci.yml` and `release.yml` contain no
  `iscc` step).
- AppImage: the `appimage` job in `.github/workflows/ci.yml` runs
  `package.sh` without installing `appimagetool`, so AppImage construction is
  skipped there (`package.sh` prints `skip: appimagetool not found` and still
  produces the tarball). It builds only when `appimagetool` is on `PATH`.
