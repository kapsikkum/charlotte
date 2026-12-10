# Charlotte binary repack. The executable is built outside rpmbuild (the
# same pattern as packaging/linux/package.sh and build-deb.sh): build-rpm.sh
# stages charlotte, the desktop entry, icon, udev rule, README, LICENSE and
# modules/ into charlotte-<version>.tar.gz, then runs rpmbuild -bb on a copy
# of this spec. Library requirements come from rpmbuild's automatic ELF
# dependency generation, so no hand-listed sonames are needed here.
#
# On a version bump, update Version below and add a %changelog entry;
# build-rpm.sh --version rewrites the Version line in its working copy.
Name:           charlotte
Version:        0.1.0
Release:        1%{?dist}
Summary:        Vendor-neutral control for Razer and Logitech gaming peripherals
License:        MIT
URL:            https://github.com/kapsikkum/charlotte
Source0:        charlotte-%{version}.tar.gz
BuildArch:      x86_64

%description
Charlotte configures Razer and Logitech gaming peripherals without the
vendor's software. Device support ships as out-of-process modules under
/usr/lib/charlotte/modules; Charlotte itself knows no vendor names.

Installed layout: %{_bindir}/charlotte, bundled modules in
/usr/lib/charlotte/modules, desktop entry and icon under %{_datadir},
and the uaccess udev rule in /usr/lib/udev/rules.d (Logitech 046d,
Razer 1532).

# Modules go to /usr/lib/charlotte/modules literally, not %%{_libdir}:
# on Fedora/RHEL %%{_libdir} is /usr/lib64, which Charlotte does not
# search (its system paths are /usr/lib/charlotte/modules and
# /usr/local/lib/charlotte/modules).

%prep
%setup -q

%install
install -Dm0755 charlotte %{buildroot}%{_bindir}/charlotte
install -Dm0644 charlotte.desktop %{buildroot}%{_datadir}/applications/charlotte.desktop
install -Dm0644 charlotte.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/charlotte.svg
install -Dm0644 60-charlotte.rules %{buildroot}/usr/lib/udev/rules.d/60-charlotte.rules
install -dm0755 %{buildroot}/usr/lib/charlotte
cp -R modules %{buildroot}/usr/lib/charlotte/

%files
%license LICENSE
%doc README.md
%{_bindir}/charlotte
/usr/lib/charlotte/modules
%{_datadir}/applications/charlotte.desktop
%{_datadir}/icons/hicolor/scalable/apps/charlotte.svg
/usr/lib/udev/rules.d/60-charlotte.rules

%post
# Reload udev rules so the shipped 60-charlotte.rules takes effect without
# a reboot. Best-effort: minimal systems may have no udevadm.
if command -v udevadm >/dev/null 2>&1; then
	udevadm control --reload-rules || true
	udevadm trigger || true
fi

%postun
if [ "$1" -eq 0 ] && command -v udevadm >/dev/null 2>&1; then
	udevadm control --reload-rules || true
	udevadm trigger || true
fi

%changelog
* Thu Dec 10 2026 Charlotte contributors <https://github.com/kapsikkum/charlotte> - 0.1.0-1
- Initial packaging (binary repack; built externally, see build-rpm.sh)
