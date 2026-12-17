# Linux port engineering notes

Status: working Linux build of `rustyfiles` and `directlook`, with Debian, AppImage and
Fedora RPM packaging.

This document is the reference for the Linux port branch. It explains the design, the
scope and non-goals, how the shared code behaves on each operating system, how to build
and package it, what has been verified, and what remains to be implemented natively.

## Downloads (pre-built Linux packages)

Published packages are attached to the latest GitHub Release:
<https://github.com/mesangbedo-source/rustyfiles/releases/latest>

| Format | Package | Direct download |
| --- | --- | --- |
| Debian / Ubuntu / Mint | `rustyfiles_1.3.0.beta.2_amd64.deb` | <https://github.com/mesangbedo-source/rustyfiles/releases/download/v1.3.0-beta.2-linux/rustyfiles_1.3.0.beta.2_amd64.deb> |
| Fedora 45 | `rustyfiles-1.3.0.beta.2-1.fc45.x86_64.rpm` | <https://github.com/mesangbedo-source/rustyfiles/releases/download/v1.3.0-beta.2-linux/rustyfiles-1.3.0.beta.2-1.fc45.x86_64.rpm> |
| Portable | `rustyfiles-1.3.0-beta.2-x86_64.AppImage` | <https://github.com/mesangbedo-source/rustyfiles/releases/download/v1.3.0-beta.2-linux/rustyfiles-1.3.0-beta.2-x86_64.AppImage> |
| Checksums | `SHA256SUMS` | <https://github.com/mesangbedo-source/rustyfiles/releases/download/v1.3.0-beta.2-linux/SHA256SUMS> |

GitHub normalizes `~` to `.` in uploaded asset filenames; the package metadata keeps the
Debian/RPM pre-release ordering `1.3.0~beta.2`.

Quick install:

```bash
# Debian / Ubuntu / Mint
sudo dpkg -i rustyfiles_1.3.0.beta.2_amd64.deb

# Fedora
sudo dnf install ./rustyfiles-1.3.0.beta.2-1.fc45.x86_64.rpm

# AppImage
chmod +x rustyfiles-1.3.0-beta.2-x86_64.AppImage
./rustyfiles-1.3.0-beta.2-x86_64.AppImage
```

## 1. Summary

The application is written as a shared Rust workspace whose interface (`rf-app`) was
originally built against the Windows platform crate `rf-win`. `rf-linux` already existed
as the Linux platform layer, but only a subset of the `rf-win` API was mirrored there and
`rf-app` itself was never built on Linux.

This branch makes `rf-app` compile, link and run on Linux while keeping the Windows build
path unchanged:

- On Linux, `rf-app` wires `rf-linux` in under the name `rf_win`, so all existing
  `rf_win::` calls in shared code resolve to the Linux implementation.
- Small Linux stand-in crates provide the few other Windows-only crates that shared code
  names directly (`windows`, `gpui_windows`, `rf_elevate`, `windows_registry`).
- The `rf-linux` platform layer is completed with signature-accurate stubs for the
  remaining `rf-win` API used by `rf-app`, split into maintainable per-module files.
- `rustdecoder` gains Linux-only video decoder/window/present stand-ins so DirectLook and
  thumbnail code compile; video decoding is not available on Linux yet and fails cleanly.
- Windows-only OS calls in shared code are guarded with `cfg(windows)` and cross-platform
  equivalents so the Windows behaviour is preserved unchanged.
- Reproducible packaging scripts build `.deb`, AppImage and `.rpm` artifacts.

No Windows-specific code paths are changed for Windows builds. The Linux-specific
dependencies are declared under `cfg(target_os = "linux")` and the new workspace members
compile as empty crates on non-Linux targets, matching the existing `rf-linux` pattern.

## 2. Goals and non-goals

### Goals

- Build `rf-app` (`rustyfiles` and `directlook`) on Linux with the upstream toolchain and
  workspace layout.
- Keep the diff to shared code small and mechanical: configuration, `cfg` gates and
  platform-neutral helpers only; no behavioural changes on Windows.
- Provide signature-accurate Linux stubs rather than changing the shared interface, so
  platform-specific modules can be implemented natively later without touching `rf-app`.
- Produce installable Linux packages using standard tooling:
  - Debian package with `dpkg-deb`
  - type-2 AppImage with `appimagetool`
  - RPM with `rpmbuild` (verified on Fedora 45)
- Document runtime requirements, known limitations and verification evidence.

### Non-goals (this branch)

- Reimplementing Windows-only integrations natively on Linux (Explorer shell integration,
  Windows dock/taskbar APIs, tray host, key hooks, jump lists, administrator helper, MFT
  file-table scanning, Windows search/Everything integration, Velopack Windows updater).
- A native Linux desktop shell integration layer (GTK/XDG portals, tray icons, global
  shortcuts). The shared UI runs through GPUI's Linux backend; platform features are
  stubs for now.
- Changing the upstream Windows installer/release pipeline or existing translations.

## 3. Architecture

### 3.1 Dependency wiring

```
                 Windows build                         Linux build
                 -------------                         -----------

  rf-app ───────► rf-win                                rf-app ───────► rf-linux (as rf_win)
                │                                                      ├─► rf-linux-shims-windows       (as windows)
                ├─► windows (crates.io, cfg windows)                    ├─► rf-linux-shims-gpui-windows  (as gpui_windows)
                ├─► gpui-pre-windows (goldberg API gpui_windows)         ├─► rf-linux-shims-rf-elevate    (as rf_elevate)
                ├─► rf-elevate (cfg windows)                            ├─► rf-linux-shims-registry      (as windows_registry)
                └─► windows-registry (cfg windows)                      └─► velopack (existing workspace patch)
```

In `crates/rf-app/Cargo.toml`:

- `rf-win` is only a Windows target dependency; on Linux `rf_win` resolves to the
  `rf-linux` package via a dependency rename.
- The four shim crates are only Linux target dependencies. They use package names
  `rf-linux-shims-*` and `[lib] name` values matching the original crate names, so the
  source keeps using `windows::...`, `gpui_windows::...`, etc. without conditional
  imports.
- `velopack` is cross-platform in the vendored tree; on Linux it finds no Velopack install
  and the app runs without updates. Velopack's Windows-only fast callbacks are gated in
  `installer.rs`.

### 3.2 Crate responsibilities

| Crate / directory | Purpose on Linux |
| --- | --- |
| `crates/rf-linux/` | Platform layer (`rf_win` alias): real freedesktop/Linux implementations where they already exist, plus parity stubs for the remaining `rf-win` API. |
| `crates/rf-linux/src/platform.rs` | Existing Linux implementations (drives, clipboard, file operations, recycle, thumbnails, shell helpers, etc.). |
| `crates/rf-linux/src/stubs.rs` + `crates/rf-linux/src/stubs/` | One file per `rf-win` module containing signature-accurate stubs: `dock`, `desktop`, `sysstatus`, `toasts`, `snip`, `switcher`, `shellhost`, `glass`, `inputlang`, `weather`, `trayhost`, and others. |
| `crates/rf-linux-shims/windows/` | Minimal `windows` crate stand-in: the handful of Win32 types/functions referenced by shared `rf-app` code (RECT/POINT/HWND/HANDLE, console helpers, cursor/keyboard queries, etc.). Calls return harmless defaults or "unavailable". |
| `crates/rf-linux-shims/gpui-windows/` | Stand-ins for the gpui-pre-windows extension points used by shared code: `KEEP_ACTIVE_LOOK`, `SMOOTH_SCROLL`, `dnd_hint`, `hybrid` renderer status. |
| `crates/rf-linux-shims/rf-elevate/` | Administrator helper API surface; helper is unavailable so the feature remains off. |
| `crates/rf-linux-shims/windows-registry/` | Registry API stand-in; reads fail cleanly so registry-backed optional features are skipped. |
| `crates/rustdecoder/src/linux.rs` | Linux-only `decoder`, `video::VideoDecoder`, `present`, `window` stand-ins. Opening a video returns a typed `Unsupported` error; shared callers fall back. |
| `crates/rf-app/src/proc_ext.rs` | Cross-platform `Command` extension for `creation_flags` and `raw_arg` (real on Windows, no-op/plain argument elsewhere). |

### 3.3 Stub semantics

Stubs follow two rules:

1. **Public API parity:** names, fields, enum variants, constants, function signatures,
   generic bounds and derives mirror `crates/rf-win/src/`. Data-only types match exactly
   so call sites and future native implementations do not need edits.
2. **No misleading success:** where a Windows call has a meaningful side effect (clipboard,
   shell menus, registry reads, elevation, file-table scanning), the Linux stub reports
   failure/no-result so existing fallback paths run. Pure helpers (layout geometry, sorting,
   time formatting, parsing) are implemented directly, which also keeps UI state
   consistent.

Stubs never call into Windows APIs and contain no platform FFI.

### 3.4 Shared-code guards

The following shared files received small, isolated cross-platform changes:

| File | Change |
| --- | --- |
| `crates/rf-app/src/lib.rs` | Registers `proc_ext`; `FileLock` keeps its Windows sharing-lock path under `cfg(windows)` and is a no-op elsewhere. |
| `crates/rf-app/src/proc_ext.rs` | New: `Command::creation_flags` / `Command::raw_arg` compatibility trait. |
| `crates/rf-app/src/installer.rs` | Velopack fast callbacks (Windows-only methods) gated with `#[cfg(windows)]`. |
| `crates/rf-app/src/state_api.rs` | Windows console attach/stdout redirection gated; non-Windows writes to stdout. |
| `crates/rf-app/src/program_launch.rs`, `seer.rs`, `video_thumb.rs`, `bench.rs` | UTF-16 path/argument helpers and platform-specific imports gated; Windows implementations unchanged. |
| `crates/rf-app/src/properties_view.rs` | NTFS junction `file_attributes` check gated to Windows. |
| `crates/rf-app/src/convert_*.rs`, `cursor_blur.rs`, `dock/control.rs`, `shell/desktop/operations.rs` | Use `proc_ext::CommandExt` instead of `std::os::windows::process::CommandExt`. |

## 4. Compatibility

| Platform | Status |
| --- | --- |
| Linux x86_64 (X11/Wayland via GPUI Linux backend, Vulkan/GL renderer) | Builds, links, launches and renders. Verified with `.deb`, AppImage and Fedora RPM. |
| Windows x86_64 / ARM64 | Shared code keeps its original Windows branches; Linux-only dependencies are target-gated and new workspace crates are empty on Windows. Upstream Windows CI is the authoritative check. |
| macOS | Not touched; `crates/rf-mac` and `macos/` are excluded from this workspace. |

### Runtime requirements (Linux)

- X11 or Wayland session; X11 is tested here.
- Vulkan or OpenGL driver (`mesa-vulkan-drivers` / `lavapipe` fallback works for
  rendering).
- Shared libraries (Debian names): `libc6`, `libgcc-s1`, `libxcb1`, `libxau6`,
  `libxdmcp6`, `libxcb-xkb1`, `libxkbcommon0`, `libxkbcommon-x11-0`, `libbsd0`, `libmd0`.
- DirectLook's media paths use FilmCraft/rf-player where available; `rustdecoder` GPU video
  decoding is not available yet.

## 5. Build from source

Prerequisites (Debian/Ubuntu/Mint names):

```bash
sudo apt install build-essential pkg-config \
  libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev
```

Rust stable toolchain (the workspace uses edition 2024; development was checked with
rustc 1.100.1).

```bash
cargo build --release -p rf-app
```

Outputs:

- `target/release/rustyfiles`
- `target/release/directlook`

Build notes:

- The workspace pins `gpui-kit = "=0.9.0"` and fetches `gpui-pre-windows` from the
  project's fork; the dependency graph is unchanged from upstream except for the Linux
  target wiring described above.
- On networks that require a proxy, export `https_proxy`/`http_proxy` before Cargo fetches
  crates; `socks5h://` is supported.

## 6. Packaging

All packaging scripts are reproducible from the repository root and write to `target/`.
Desktop entry, Debian copyright and RPM spec live in `packaging/linux/`.

### 6.1 Debian package (`.deb`)

```bash
packaging/linux/build-deb.sh
```

- Builds `rustyfiles` and `directlook` in release mode.
- Stages `/usr/bin/rustyfiles`, `/usr/bin/directlook`, desktop entry, hicolor icons and
  copyright under an FHS-compliant tree.
- Writes `DEBIAN/control` with a computed `Installed-Size` and shared-library `Depends`
  matching the ELF `DT_NEEDED` entries.
- Converts the Cargo semver pre-release `1.3.0-beta.1` to the Debian order-preserving
  `1.3.0~beta.1`.

Output: `target/linux-deb/rustyfiles_1.3.0~beta.1_amd64.deb`

```bash
sudo dpkg -i target/linux-deb/rustyfiles_1.3.0~beta.1_amd64.deb
```

### 6.2 AppImage

```bash
packaging/linux/build-appimage.sh
```

- Downloads `appimagetool` and the type-2 `runtime-x86_64` once into
  `${APPIMAGE_TOOLS_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/rustyfiles-appimage}`
  (override `APPIMAGE_TOOLS_DIR` to reuse an existing cache).
- Builds `RustyFiles.AppDir` with both binaries, `AppRun`, desktop entry, PNG/SVG icons and
  copyright.
- Embeds the runtime with `--no-appstream` so packaging does not require network access
  after the tool download.

Output: `target/linux-appimage/rustyfiles-1.3.0-beta.1-x86_64.AppImage`

```bash
./rustyfiles-1.3.0-beta.1-x86_64.AppImage
```

`AppRun` resolves the bundled `usr/bin` on `PATH` and execs `rustyfiles "$@"`. On systems
without FUSE, run with `APPIMAGE_EXTRACT_AND_RUN=1`.

### 6.3 Fedora RPM (`.rpm`)

```bash
packaging/linux/build-rpm.sh
```

- Builds the release binaries and invokes `rpmbuild -bb` with
  `packaging/linux/rustyfiles.spec`.
- The spec packages both binaries, desktop entry, icons and copyright; RPM's automatic
  dependency generator records the ELF shared-library requirements (glibc, libgcc, libxcb,
  libxkbcommon, libxkbcommon-x11).
- Version uses RPM's tilde pre-release ordering (`1.3.0~beta.1`).

Output: `target/linux-rpm/rpmbuild/RPMS/x86_64/rustyfiles-1.3.0~beta.1-1.<dist>.x86_64.rpm`

```bash
sudo dnf install ./target/linux-rpm/rpmbuild/RPMS/x86_64/rustyfiles-*.rpm
```

Verified inside a Fedora 45 podman container:

```bash
podman run -dit --name fedora-rustyfiles --network=host \
  registry.fedoraproject.org/fedora:45 sleep infinity
podman exec fedora-rustyfiles dnf install -y rpm-build
# copy sources into /tmp/rpmbuild, then:
podman exec fedora-rustyfiles rpmbuild -bb --define "_topdir /tmp/rpmbuild" \
  --define "rfver 1.3.0~beta.1" /tmp/rpmbuild/SPECS/rustyfiles.spec
podman exec fedora-rustyfiles dnf install -y /tmp/rpmbuild/RPMS/x86_64/rustyfiles-*.rpm
```

### 6.4 Artifact checksums

For release distribution, generate checksums for the built artifacts:

```bash
cd target
sha256sum linux-deb/rustyfiles_*.deb \
          linux-appimage/rustyfiles-*.AppImage \
          linux-rpm/rpmbuild/RPMS/x86_64/rustyfiles-*.rpm > SHA256SUMS
```

### 6.5 Automated publishing (GitHub Actions)

`.github/workflows/linux-packages.yml` builds and publishes the Linux packages:

- **Triggers:** pushing a tag matching `v*-linux*` (for example
  `v1.3.0-beta.1-linux`), or manual `workflow_dispatch`.
- **Build job (ubuntu-latest):** installs the Linux build dependencies
  (`libxcb1-dev`, `libxkbcommon-dev`, `libxkbcommon-x11-dev`, `libfreetype-dev`,
  `libfontconfig1-dev`, `rpm`), sets up stable Rust with a cached Cargo build, then runs
  `packaging/linux/build-deb.sh`, `build-appimage.sh` (extract-and-run mode, no FUSE) and
  `build-rpm.sh` with `RPM_DIST=.fc45`.
- **Checksums:** `SHA256SUMS` is generated in `dist/` using the asset names GitHub serves
  (`~` normalized to `.`).
- **Artifacts:** the packages and checksum file are attached to the workflow run via
  `actions/upload-artifact`.
- **Publishing:** on a tag push, or a manual dispatch with the optional `tag` input, the
  workflow creates the GitHub release when it does not exist, uploads/replaces the assets
  with `gh release upload --clobber`, and marks the release as latest with
  `gh api PATCH repos/<owner>/<repo>/releases/<release-id>`.
- A manual dispatch with no `tag` input only builds and uploads the workflow artifacts,
  which is useful for testing packaging changes without publishing.

## 7. Verification

All commands were run from the repository root. Results below reflect the final tree.

### Static and CI-equivalent checks

| Command | Result |
| --- | --- |
| `cargo check --locked -p rf-linux --target x86_64-unknown-linux-gnu` | Pass (upstream Ubuntu CI command) |
| `cargo test --locked -p rf-linux --target x86_64-unknown-linux-gnu` | Pass — 47 passed, 0 failed (upstream Ubuntu CI command) |
| `cargo check -p rf-app` | Pass, 0 errors |
| `cargo build --release -p rf-app` | Pass; both binaries produced |

### Packaging and runtime checks

- `.deb` installed with `dpkg -i`; `dpkg -l rustyfiles` showed
  `ii  rustyfiles 1.3.0~beta.1 amd64`.
- `.deb` smoke test: `DISPLAY=:1`, isolated `RUSTYFILES_CONFIG_DIR`, and
  `RUSTYFILES_MULTI_INSTANCE=1` for 10 seconds. The process created its X11 window,
  selected a Vulkan adapter, and remained running until the timeout (exit 124, no crash).
- AppImage: `--appimage-version` prints the bundled type-2 runtime version; the same
  smoke test ran under the AppImage runtime until timeout (exit 124).
- Fedora 45 container: `rpm -q rustyfiles` and `rpm -V rustyfiles` clean; `ldd
  /usr/bin/rustyfiles` resolved all libraries; `rustyfiles --state` executed the CLI path
  and printed the expected JSON error when no instance was running (exit 1 by design).
- Automated CI workflow: the `Linux packages` GitHub Actions workflow was dispatched for
  tag `v1.3.0-beta.1-linux` and completed successfully, building all three packages,
  uploading the workflow artifact (`rustyfiles-linux-packages`), and publishing/replacing
  the release assets and `SHA256SUMS`.

### Not verified here

- Windows x86_64/ARM64 builds and tests (handled by upstream Windows CI; Windows code paths
  were kept behaviourally identical and only Linux-targeted dependencies/guards were
  added).
- Native Wayland session (X11 was tested).
- GPU-accelerated video decoding (`rustdecoder` is stubbed on Linux).

## 8. Known limitations and roadmap

Windows-only features are intentionally inactive on Linux in this first port:

- Explorer shell integration: context menus, property sheets, "Open with", default file
  manager registration, jump lists, shell namespace folders.
- Windows dock/taskbar integration, tray host hosting Windows `Shell_TrayWnd` clients,
  Windows keyboard hooks, Windows window-move helpers.
- Administrator helper (`rf_elevate`): unavailable, feature stays off.
- MFT file-table scanning, USN journal, Windows Search / Everything integration.
- Velopack Windows update hooks (Linux runs without self-updates for now).
- Registry-backed discovery (WSL distributions, packaged apps, system proxy).
- `rustdecoder` GPU video decode/playback; DirectLook's other preview routes remain
  available.

Future work can replace stubs module by module without touching `rf-app`: implement the
Linux behaviour in `crates/rf-linux/src/stubs/<module>.rs` or move it to `platform.rs`,
keeping the same public API. Similarly, `rustdecoder/src/linux.rs` is the place for a
native Vulkan/VA-API video backend.

## 9. Security and safety notes

- New crates contain no FFI and no unsafe Windows calls; they only expose inert types and
  no-op functions. The `windows` shim is a pure-Rust type/function surface.
- Failure-returning stubs (`windows_registry`, `rf_elevate`, clipboard, registry-backed
  discovery) cause existing optional features to be skipped rather than claiming success.
- The state API's non-Windows output path writes to stdout only; the Windows console
  attach logic is unchanged under `cfg(windows)`.
- No new third-party dependencies were introduced beyond wiring an existing workspace
  dependency (`crossbeam-channel`) into `rf-linux`; the four shim crates are internal
  path crates.
- No changes to authentication, update signing, elevation or credential handling on
  Windows.

## 10. Review guide

Suggested review order for maintainers:

1. `crates/rf-app/Cargo.toml`, root `Cargo.toml`, `Cargo.lock` — target-gated wiring and
   workspace members.
2. `crates/rf-app/src/` diff — fourteen small `cfg`/helper edits; inspect Windows branches
   for unchanged behaviour.
3. `crates/rf-linux/src/stubs/` — parity stubs, grouped by `rf-win` module; `stubs.rs`
   contains only module declarations.
4. `crates/rf-linux-shims/` and `crates/rustdecoder/src/linux.rs` — small stand-in crates
   and video stubs.
5. `crates/rf-linux/src/platform.rs` — additions completing the existing Linux platform
   layer.
6. `packaging/linux/` and this document — packaging and verification notes.

The Windows CI jobs (`cargo test --workspace`, release builds, ARM64 cross-build) remain
the compatibility gate; Linux CI (`cargo check/test --locked -p rf-linux`) was reproduced
locally as listed above.
