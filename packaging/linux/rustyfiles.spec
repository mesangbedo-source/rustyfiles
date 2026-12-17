%global debug_package %{nil}
%{!?rfver:%global rfver 1.3.0~beta.2}

Name:           rustyfiles
Version:        %{rfver}
Release:        1%{?dist}
Summary:        A file manager that never waits on the disk
License:        MIT
URL:            https://github.com/gelenmedya/rustyfiles
Source0:        rustyfiles
Source1:        directlook
Source2:        rustyfiles.desktop
Source3:        rustyfiles.png
Source4:        rustyfiles.svg
Source5:        copyright

BuildArch:      x86_64

%description
rustyfiles is a file manager that never waits on the disk: tabs, dual panes,
archives that open like folders and previews.
This package is the Linux port; Windows-only integrations are stubbed.

%prep
%build

%install
rm -rf %{buildroot}
install -d %{buildroot}%{_bindir}
install -m 0755 %{SOURCE0} %{buildroot}%{_bindir}/rustyfiles
install -m 0755 %{SOURCE1} %{buildroot}%{_bindir}/directlook
install -d %{buildroot}%{_datadir}/applications
install -m 0644 %{SOURCE2} %{buildroot}%{_datadir}/applications/rustyfiles.desktop
install -d %{buildroot}%{_datadir}/icons/hicolor/256x256/apps
install -m 0644 %{SOURCE3} %{buildroot}%{_datadir}/icons/hicolor/256x256/apps/rustyfiles.png
install -d %{buildroot}%{_datadir}/icons/hicolor/scalable/apps
install -m 0644 %{SOURCE4} %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/rustyfiles.svg
install -d %{buildroot}%{_datadir}/doc/rustyfiles
install -m 0644 %{SOURCE5} %{buildroot}%{_datadir}/doc/rustyfiles/copyright

%files
%{_bindir}/rustyfiles
%{_bindir}/directlook
%{_datadir}/applications/rustyfiles.desktop
%{_datadir}/icons/hicolor/256x256/apps/rustyfiles.png
%{_datadir}/icons/hicolor/scalable/apps/rustyfiles.svg
%{_datadir}/doc/rustyfiles/copyright

%changelog
* Tue Dec 15 2026 Moses Olabhele Esangbedo <mesangbedo@gmail.com> - 1.3.0~beta.1-1
- Initial Linux RPM package
