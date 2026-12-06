# LightTracker's command-line tool, desktop player and C library for Fedora, built offline with the project's Makefile
# from the release's source tarball and its vendored crates (make dist). Fedora takes no prebuilt program code, so the
# Ogg Vorbis encoder (crates/lighttracker-encoders/vendor/ogg.wasm, libvorbis compiled to WebAssembly) is removed and
# the programs are built without it (VORBIS=0): they export WAV, FLAC and MP3. packaging/fedora in the LightTracker
# repository; the %%changelog's newest entry follows CHANGELOG.md (node scripts/version.ts).
%global app_id io.github.lehonti.LightTracker
%global interface 1

Name:           lighttracker
Version:        0.1.0
Release:        1%{?dist}
Summary:        Play, render and inspect tracker music modules from the command line
# The crates the program links: test/fedora.test.ts holds each License to them (cargo metadata).
License:        Apache-2.0 AND MIT AND Unicode-3.0 AND (Apache-2.0 OR Apache-2.0 WITH LLVM-exception OR MIT) AND (Apache-2.0 OR MIT OR Zlib) AND (Apache-2.0 OR MIT) AND (MIT OR Unlicense)
URL:            https://github.com/Lehonti/LightTracker
Source0:        %{url}/releases/download/v%{version}/lighttracker-%{version}.tar.gz
Source1:        %{url}/releases/download/v%{version}/lighttracker-%{version}-vendor.tar.gz

BuildRequires:  cargo-rpm-macros >= 24
BuildRequires:  make
BuildRequires:  pkgconfig(alsa)
BuildRequires:  pkgconfig(gtk4) >= 4.10
BuildRequires:  desktop-file-utils
BuildRequires:  appstream

%global _description %{expand:
LightTracker plays tracker music modules: FastTracker 2, Impulse Tracker,
Scream Tracker 3 and 2, ProTracker, MultiTracker, UltraTracker, Composer 669
and Farandole Composer songs, each by its own tracker's rules.}

%description %{_description}

This package holds the command-line tool, which plays songs, renders them as
WAV, FLAC or MP3, and reads what they hold.

%package        gtk
Summary:        Play tracker music modules on the desktop
License:        Apache-2.0 AND MIT AND (Apache-2.0 OR MIT) AND (MIT OR Unlicense)
Requires:       hicolor-icon-theme

%description    gtk %{_description}

This package holds the desktop player: a playlist, the live pattern, an order
strip, channel mutes, every song in a file that holds several, the song's text,
and export as WAV, FLAC or MP3.

%package        libs
Summary:        Tracker music module player as a C library
License:        MIT
# The one crate the library links, which it lists in no cargo-vendor.txt (test/fedora.test.ts holds it to Cargo).
Provides:       bundled(crate(libm)) = 0.2.16

%description    libs %{_description}

This package holds the engine behind the players as a C library with a stable
interface.

%package        devel
Summary:        Development files for the LightTracker C library
License:        MIT
Requires:       %{name}-libs%{?_isa} = %{version}-%{release}

%description    devel %{_description}

This package holds the header and the pkg-config file for building against the
C library.

%prep
%autosetup -n lighttracker-%{version} -b 1
rm crates/lighttracker-encoders/vendor/ogg.wasm
%cargo_prep -v vendor

%build
%make_build CARGO="%{__cargo}" CARGO_FLAGS='--offline --locked' VORBIS=0
%{cargo_license_summary -n}
%{cargo_license -n} > LICENSE.dependencies
%cargo_vendor_manifest

%install
%{__make} install-cli install-gtk install-lib VORBIS=0 DESTDIR=%{buildroot} PREFIX=%{_prefix} LIBDIR=%{_libdir} INSTALL='%{__install} -p'
rm %{buildroot}%{_libdir}/liblighttracker_c.a

%check
desktop-file-validate %{buildroot}%{_datadir}/applications/%{app_id}.desktop
appstreamcli validate --no-net %{buildroot}%{_metainfodir}/%{app_id}.metainfo.xml
%{__cargo} test --offline --locked --profile program --lib --no-default-features -p lighttracker-engine -p lighttracker-encoders -p lighttracker-wav

%files
%license LICENSE LICENSE.dependencies cargo-vendor.txt
%doc README.md CHANGELOG.md
%{_bindir}/lighttracker
%{_mandir}/man1/lighttracker.1*
%{bash_completions_dir}/lighttracker
%{zsh_completions_dir}/_lighttracker
%{fish_completions_dir}/lighttracker.fish

%files gtk
%license LICENSE LICENSE.dependencies cargo-vendor.txt
%{_bindir}/lighttracker-gtk
%{_mandir}/man1/lighttracker-gtk.1*
%{_datadir}/applications/%{app_id}.desktop
%{_metainfodir}/%{app_id}.metainfo.xml
%{_datadir}/mime/packages/%{app_id}.xml
%{_datadir}/icons/hicolor/scalable/apps/%{app_id}.svg

%files libs
%license LICENSE
%{_libdir}/liblighttracker_c.so.%{interface}

%files devel
%{_libdir}/liblighttracker_c.so
%{_libdir}/pkgconfig/lighttracker-c.pc
%{_includedir}/lighttracker.h

%changelog
* Wed Dec 02 2026 Lehonti Ramos <lehonti@users.noreply.github.com> - 0.1.0-1
- LightTracker 0.1.0
