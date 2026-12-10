# Packaging

Build scripts only. The scripts do not compile Charlotte: they take an
existing binary and turn it into a portable or installed artifact. The one
exception is `linux/install-appimagetool.sh`, which downloads the pinned
appimagetool release binary (CI only) and verifies its SHA-256.
Full artifact-by-artifact reference: [`docs/PACKAGING.md`](../docs/PACKAGING.md).

| OS | Script | Output |
|---|---|---|
| Linux | `linux/package.sh` | `charlotte-<v>-linux-x86_64.tar.zst`, optional `Charlotte-<v>-x86_64.AppImage`, `sha256sums.txt` |
| Linux | `linux/build-deb.sh` | `charlotte_<v>_amd64.deb` |
| Linux | `linux/build-rpm.sh` + `linux/charlotte.spec` | `charlotte-<v>-1.x86_64.rpm` |
| Linux (CI) | `linux/install-appimagetool.sh` | pinned appimagetool 1.9.1, checksum-verified |
| Windows | `windows/portable.ps1` | `charlotte-<v>-windows-x86_64.zip`, `sha256sums.txt` |
| Windows | `windows/charlotte.iss` | `Charlotte-<v>-windows-x86_64-setup.exe` (Inno Setup) |

Both portable scripts `cd` nowhere; relative defaults resolve against the
repository root, so run them from anywhere as long as the repository layout is
intact.

## Linux

```sh
bash -n packaging/linux/package.sh
bash packaging/linux/package.sh \
  --bin target/release/charlotte \
  --out dist \
  --version 0.1.0 \
  --modules modules
```

Staged tree:

```
charlotte-0.1.0-linux-x86_64/
  charlotte                  executable
  VERSION                    version string, newline terminated
  README.md                  generated quick start
  charlotte.desktop          desktop entry (Exec=charlotte, Icon=charlotte)
  charlotte.svg              copy of design/logo.svg
  60-charlotte.rules         udev uaccess rules for 046d and 1532
  modules/
    <id>/                    only dirs with module.toml; mock excluded
      module.toml
```

`modules/` contains only directories that have a `module.toml`; anything else
(notes, wireframes, build output) stays out of the artifact. `modules/mock` is
the developer test fixture and is skipped by default; pass `--include-mock` to
bundle it for a dev build. The script fails if `modules/mock` is staged without
that flag, and warns `warn: no modules bundled` (exit 0) when no real module
was found.

The AppImage is built when `appimagetool` is on `PATH`, from
`dist/Charlotte.AppDir` (`usr/bin/charlotte`, `usr/lib/charlotte/modules`,
`usr/share/applications/charlotte.desktop`,
`usr/share/icons/hicolor/scalable/apps/charlotte.svg`, plus an `AppRun` that
exports `CHARLOTTE_MODULE_PATH`). Without `appimagetool` the script prints
`skip: appimagetool not found` and still exits 0. CI never takes that path:
the release and CI appimage jobs install pinned appimagetool 1.9.1 via
`linux/install-appimagetool.sh` (sha256-verified; `file` must also be on
`PATH`), run with `APPIMAGE_EXTRACT_AND_RUN=1`, assert the AppImage exists,
and upload it as a release asset.

Module discovery on Linux does not look beside the executable: system paths are
`/usr/lib/charlotte/modules` and `/usr/local/lib/charlotte/modules`. For the
tarball use:

```sh
./charlotte --modules ./modules
# or
CHARLOTTE_MODULE_PATH="$PWD/modules" ./charlotte
```

HID access needs the udev rule. No package manager will do it for a tarball or
AppImage:

```sh
sudo install -m 0644 60-charlotte.rules /etc/udev/rules.d/60-charlotte.rules
sudo udevadm control --reload-rules && sudo udevadm trigger
```

Distro packages (manual builds today; not yet wired into `release.yml`):

```sh
bash packaging/linux/build-deb.sh --bin target/release/charlotte \
  --out dist --version 0.1.0        # or --stage-only without dpkg-deb
bash packaging/linux/build-rpm.sh --bin target/release/charlotte \
  --out dist --version 0.1.0        # or --stage-only without rpmbuild
```

Both stage the installed layout — `/usr/bin/charlotte`,
`/usr/lib/charlotte/modules/<id>/...`, `/usr/share/applications/...`,
`/usr/share/icons/...`, and `/usr/lib/udev/rules.d/60-charlotte.rules`
(package-manager-owned under `/usr/lib`, not `/etc`) — with the same
`module.toml`-only, mock-excluded module rules as the tarball, and reload
udev rules best-effort on install/removal. The `.deb` control and maintainer
scripts are hand-written in `linux/deb/DEBIAN/`; the `.rpm` installs modules
to `/usr/lib/charlotte/modules` literally (not `%{_libdir}`, which is
`/usr/lib64` on Fedora/RHEL and not a path Charlotte searches). The Nix
flake covers this host separately.

## Windows

Portable:

```powershell
powershell -ExecutionPolicy Bypass -File packaging\windows\portable.ps1 `
  -Bin target\release\charlotte.exe -Out dist -Version 0.1.0
# add -IncludeMock for a dev build that bundles the test module
```

```
charlotte-0.1.0-windows-x86_64\
  charlotte.exe
  config.toml       comment-only seed, not the live config
  README.txt
  VERSION
  modules\
    <id>\           only dirs with module.toml; mock excluded
```

`Compress-Archive` wraps that folder as the zip root, so extracting produces one
directory and not a pile of loose files. `sha256sums.txt` holds
`<lowercase sha256>  <zip name>`. `modules\mock` is skipped unless
`-IncludeMock` is passed; the script fails if it is staged without that flag
and warns `no modules bundled` (exit 0) when no real module is found.

Installed (per user, no elevation):

```powershell
iscc /DMyAppVersion=0.1.0 `
     /DBinPath=target\release\charlotte.exe `
     /DModulesPath=modules `
     packaging\windows\charlotte.iss
```

The installer writes `%LOCALAPPDATA%\Programs\Charlotte`, a Start Menu shortcut,
the `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` value `Charlotte`, and
the ARP uninstall entry. Uninstall keeps `%APPDATA%\charlotte` (config) and
`%LOCALAPPDATA%\charlotte` (data, cache, state, user modules). Add `/PURGE` to
the uninstaller command line to delete both. Why per-user: no elevation prompt,
HID access needs no admin, and every writable path Charlotte uses is already
per-user, so a machine-wide install would only split config across accounts.

## Where files live

| Purpose | Windows | Linux |
|---|---|---|
| Config | `%APPDATA%\charlotte\config.toml` | `$XDG_CONFIG_HOME/charlotte/config.toml` (`~/.config/charlotte/config.toml`) |
| Data | `%LOCALAPPDATA%\charlotte` | `$XDG_DATA_HOME/charlotte` (`~/.local/share/charlotte`) |
| Cache | `%LOCALAPPDATA%\charlotte\cache` | `$XDG_CACHE_HOME/charlotte` (`~/.cache/charlotte`) |
| State, lock, logs | `%LOCALAPPDATA%\charlotte\state` | `$XDG_STATE_HOME/charlotte` (`~/.local/state/charlotte`) |
| User modules | `%LOCALAPPDATA%\charlotte\modules` | `$XDG_DATA_HOME/charlotte/modules` |
| Bundled modules | `<install>\modules` | AppImage: bundled, read-only; tarball: `./modules` via `--modules`/`CHARLOTTE_MODULE_PATH` |

Overrides: `CHARLOTTE_CONFIG_DIR`, `CHARLOTTE_DATA_DIR`, `CHARLOTTE_CACHE_DIR`,
`CHARLOTTE_STATE_DIR` are used verbatim, without a `charlotte` suffix.
`CHARLOTTE_MODULE_PATH` adds one module directory and wins over earlier paths.

## Signing

Windows: sign the executable before packing and sign the installer after
building. Modules are data (`.py`, `.toml`) and are not Authenticode signed;
module trust comes from the module repo index and the module policy.

```powershell
signtool sign /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 /a target\release\charlotte.exe
powershell -ExecutionPolicy Bypass -File packaging\windows\portable.ps1 -Version 0.1.0
iscc /DMyAppVersion=0.1.0 packaging\windows\charlotte.iss
signtool sign /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 /a dist\Charlotte-0.1.0-windows-x86_64-setup.exe
```

Signing the exe before zipping means the portable zip contains a signed binary;
re-zip after any re-sign. Inno Setup can sign during compile with a configured
`SignTool`, but the certificate/thumbprint is environment-specific, so the
script leaves signing to CI. Linux has no equivalent: releases are verified by
checksums, and distro/Nix packaging adds its own signatures.

## Verifying

```sh
sha256sum -c sha256sums.txt
tar --zstd -tf charlotte-0.1.0-linux-x86_64.tar.zst | head
```

```powershell
Get-Content dist\sha256sums.txt
Get-FileHash -Algorithm SHA256 dist\charlotte-0.1.0-windows-x86_64.zip
```

## Not implemented here

- MSI: out of scope, no MSI is planned and there is no WiX toolchain here;
  Inno Setup is the Windows installer. Flatpak lives in `flatpak/` with its
  own CI job. Auto-update feeds: not implemented.
- `.deb`/`.rpm` release uploads: the builders above exist and are
  smoke-tested, but `release.yml` does not build or upload them yet.
- `charlotte --install-udev`: the CLI does not have the flag yet, so the
  artifacts only ship the rule file and README instructions.
- AppImage signing, AppStream metadata and linuxdeploy-based dependency
  bundling; `package.sh` builds the AppDir directly.
- The CI import-table assertion (`dumpbin /dependents` shows only system DLLs)
  and the `-C target-feature=+crt-static` build itself; the scripts start after
  the binary exists.
