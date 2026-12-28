# Upstream package for Fedora 44 x86-64, not a Fedora distribution submission.
# Cargo's release profile strips the binary already.
%global debug_package %{nil}
# Without a debug package, Fedora's default debug info only makes the
# whole-program link run out of memory on a 16 GB machine.
%global rustflags_debuginfo 0

Name:           shoutkit
Version:        0.5.1
Release:        1%{?dist}
Summary:        Internet radio desktop player
License:        MIT AND ISC AND Apache-2.0 AND 0BSD AND BSD-2-Clause AND BSD-3-Clause AND BSL-1.0 AND CC0-1.0 AND MPL-2.0 AND Unicode-3.0 AND Zlib
URL:            https://github.com/KevinTCoughlin/radio-slate
Source0:        %{name}-%{version}.tar.gz
ExclusiveArch:  x86_64

# Fedora 44 packages cargo 1.100.1. rpmbuild checks RPM Provides, so the
# 1.101.0 compiler pin is enforced in %build after CI installs rustup.
BuildRequires:  cargo
BuildRequires:  gcc
BuildRequires:  desktop-file-utils
BuildRequires:  pkgconfig(fontconfig)
BuildRequires:  pkgconfig(gtk+-3.0)
BuildRequires:  pkgconfig(xkbcommon-x11)

Requires:       curl
Requires:       mpv
# GPUI loads Vulkan at runtime, so ELF dependency scanning won't find it.
Requires:       vulkan-loader%{?_isa}
Requires:       hicolor-icon-theme
Recommends:     mesa-vulkan-drivers%{?_isa}
# The Wayland backend loads these dynamically; X11 does not need them.
Recommends:     libwayland-client%{?_isa}
Recommends:     libwayland-cursor%{?_isa}

%description
ShoutKit is the GPUI desktop player for Radio Slate. It can discover, save,
and play internet radio stations using the same library as the Radio Slate CLI.
It does not install the CLI or the GTK tray launcher.

%prep
%autosetup
# Keep the RPM version in sync with the application version.
grep -Fx 'version = "%{version}"' Cargo.toml

%build
rustc_version=$(rustc --version | awk '{print $2}')
if [ "$(printf '%s\n' "$rustc_version" "1.101.0" | sort -V | head -n1)" != "1.101.0" ]; then
  echo "rustc $rustc_version is older than 1.101.0" >&2
  exit 1
fi
cargo build --locked --release --features desktop --bin shoutkit --target-dir target

%install
install -Dm755 target/release/shoutkit %{buildroot}%{_bindir}/shoutkit
install -Dm644 packaging/fedora/shoutkit.desktop %{buildroot}%{_datadir}/applications/shoutkit.desktop
desktop-file-validate %{buildroot}%{_datadir}/applications/shoutkit.desktop
install -Dm644 assets/shoutkit.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/shoutkit.svg

%files
%license LICENSE assets/LICENSE-LUCIDE assets/LICENSE-APACHE assets/LICENSES-THIRD-PARTY.txt
%doc README.md
%{_bindir}/shoutkit
%{_datadir}/applications/shoutkit.desktop
%{_datadir}/icons/hicolor/scalable/apps/shoutkit.svg
