# OpenScreenRec — Phase 9 Architecture & Planning
## Windows Packaging, Installation & Distribution

**Status:** Design & Planning Complete (Awaiting Architecture Review; No Production Code Modified)  
**Target Platform:** Windows 10 (64-bit) & Windows 11 (64-bit), `x86_64`  
**License:** MIT License ([LICENSE](../../LICENSE))  

---

## 1. Current Architecture Findings (Repository Audit)

Inspection of the current workspace, binaries, PE import table, frontend bundle, and CI workflow establishes the following baseline facts:

### 1.1 Workspace & Binary Layout
- **Workspace Crates ([Cargo.toml](../../Cargo.toml))**: 9 crates (`openscreenrec` binary at `crates/app`, `screenrec-core`, `screenrec-hotkey`, `screenrec-display`, `screenrec-region-selector`, `screenrec-desktop-shell`, `screenrec-capture`, `screenrec-encoder`, `screenrec-audio`), all currently versioned `0.1.0`.
- **Single Application Executable (`crates/app/src/main.rs`)**: Compiles a single primary executable (`openscreenrec.exe`). Currently `PE_SUBSYSTEM` is `3` (`IMAGE_SUBSYSTEM_WINDOWS_CUI` — console subsystem) because `#![windows_subsystem = "windows"]` is not yet configured. Double-clicking the binary from Explorer or a Start Menu shortcut would open an unwanted console window.
- **Icons, Manifest & Version Resources**: Currently absent. No `.ico`, `.rc`, `.manifest`, or `build.rs` exists; `DesktopShell` ([crates/desktop-shell/src/lib.rs](../../crates/desktop-shell/src/lib.rs#L180)) loads `IDI_APPLICATION`, and Explorer/Task Manager properties lack `FileVersion`, `ProductName`, `Publisher`, and `<dpiAwareness>PerMonitorV2</dpiAwareness>` manifest declarations.
- **Single-Instance & Graceful Shutdown**: `crates/app/src/main.rs` contains no named Win32 single-instance mutex yet; launching a second instance creates duplicate tray icons/edge pills and hotkey registration conflicts (`RegisterHotKey`). On tray `ShellAction::Exit`, `main.rs` stops active camera preview, closes `SettingsWindow`, stops any active recording, releases `RecordingAdmissionGuard`, calls `settings_window.shutdown()` (`5s` bounded cooperative export cancel), and sweeps stale `.partial.mp4` artifacts.

### 1.2 Native Runtime & PE Import Audit
Inspecting the `x86_64` PE import table of `openscreenrec.exe` confirms zero third-party native DLLs are linked; every import resolves to standard Windows OS libraries:
- `KERNEL32.dll`, `ntdll.dll`, `user32.dll`, `gdi32.dll`, `shell32.dll`, `ole32.dll`, `oleaut32.dll`, `propsys.dll`, `psapi.dll`, `userenv.dll`, `ws2_32.dll`
- `bcrypt.dll`, `bcryptprimitives.dll` (OS CSPRNG for stream tickets & job IDs)
- `d3d11.dll`, `d3dcompiler_47.dll` (`D3DCompile` for webcam PiP HLSL shaders)
- `mf.dll`, `mfplat.dll`, `mfreadwrite.dll` (Media Foundation H.264/AAC encoding and MP4 trimming)
- `api-ms-win-core-synch-l1-2-0.dll`, `api-ms-win-core-winrt-l1-1-0.dll`, `api-ms-win-core-winrt-error-l1-1-0.dll` (Windows Graphics Capture / WinRT)

**CRT Toolchain Nuance Observed:**
- Local developer toolchain observed via `rustc -vV` is `1.100.0` (`x86_64-pc-windows-gnu`, linking `msvcrt.dll`).
- GitHub Actions ([.github/workflows/ci.yml](../../.github/workflows/ci.yml)) uses `dtolnay/rust-toolchain@stable` on `windows-latest`, which defaults to `x86_64-pc-windows-msvc` and links `VCRUNTIME140.dll` dynamically unless static CRT (`RUSTFLAGS="-C target-feature=+crt-static"`) is enabled during release compilation.
- **FFmpeg / FFprobe Status**: Strictly development/test-only (`find_ffprobe_binary()` in `crates/app/src/main.rs` and `mf_trimmer_test.rs`). Zero FFmpeg binaries or DLLs are required or bundled at runtime.

### 1.3 Frontend Assets, Configuration, Storage & Presentation Mode
- **Frontend Asset Discovery (`find_ui_dist_dir()` in [settings_window.rs](../../crates/desktop-shell/src/settings_window.rs#L573-L602))**: Already resolves `exe.parent().join("ui/dist")` cleanly (`dist/index.html`, `dist/assets/index-*.js`, `dist/assets/index-*.css`). Placing compiled `ui/dist` directly beside `openscreenrec.exe` works with existing asset resolution even when launched with an arbitrary working directory.
- **Configuration Path ([config.rs](../../crates/core/src/config.rs#L403-L461))**: Persists atomically to `%APPDATA%\OpenScreenRec\config.json` (with legacy fallback deserialization via `#[serde(default)]`).
- **Default Media Storage**: Recordings default to `%USERPROFILE%\Videos\OpenScreenRec\`; screenshots default to `%USERPROFILE%\Videos\OpenScreenRec\Screenshots\` (overridable via `config.output_directory` / `config.screenshot.save_directory`).
- **Log Output ([diag.rs](../../crates/core/src/diag.rs))**: Currently writes formatted timestamps only to `stdout`/`stderr`. Once console window suppression (`windows_subsystem = "windows"`) is enabled, diagnostic output must also rotate to a file under `%LOCALAPPDATA%\OpenScreenRec\logs\`.
- **Microsoft Edge App Mode Launch (`open_or_focus_internal` & `find_edge_binary()` in [settings_window.rs](../../crates/desktop-shell/src/settings_window.rs#L316-L348))**:
  - Searches `C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe`, `C:\Program Files\Microsoft\Edge\Application\msedge.exe`, and `PATH`.
  - Spawns `msedge.exe --app=http://127.0.0.1:<port>/?modal=<mode> --window-size=920,800 --user-data-dir=%TEMP%\openscreenrec_edge_profile`.
  - If `msedge.exe` is missing, falls back to `rundll32 url.dll,FileProtocolHandler <url>` (opening the user's default system browser without `--app` chrome). Edge is preinstalled on supported Windows 10 (updated) and Windows 11 desktop systems, so no separate browser installer needs bundling; however, `--user-data-dir` should move from volatile `%TEMP%` to `%LOCALAPPDATA%\OpenScreenRec\edge-profile`, and missing-Edge fallback UX should surface a clear notice if no browser launches.

---

## 2. Installer Technology Comparison

| Criterion | Inno Setup (6.x) | WiX Toolset (v4 / v5) | MSIX |
| :--- | :--- | :--- | :--- |
| **Cost & Licensing** | Free, open-source modified BSD/zlib-like license; zero licensing fees. | Open-source (MS-RL / Outercurve Foundation); free CLI (`wix` / NuGet). | Free Windows SDK (`makeappx.exe`, `signtool.exe`); Store developer fee if Store-distributed. |
| **Windows Compatibility** | Windows 10 & Windows 11 (native `.exe` bootstrapper). | Windows 10 & Windows 11 (`.msi` Windows Installer database). | Requires Windows 10 1709+ / 11; AppInstaller engine behavior varies on stripped/LTSC systems. |
| **Installation Complexity** | Low: declarative `.iss` script handles wildcard `ui\dist\*`, icons, Start Menu, Desktop shortcut cleanly. | Moderate–High: requires XML component rules, harvesting/directory sync for Vite hashed `ui/dist/assets/*`, MajorUpgrade tables. | High: requires AppxManifest capability tuning, package identity, asset tile matrix, sparse vs packaged rules. |
| **Upgrade Support** | Clean in-place upgrade keyed by deterministic `AppId` GUID; built-in `CloseApplications` / `AppMutex` closes tray daemon gracefully. | Standard Windows Installer `MajorUpgrade` table; terminating tray apps reliably requires RestartManager or custom actions. | Atomic AppX block-map updates via AppInstaller, but tightly bound to signing identity consistency. |
| **Uninstall Behavior** | Deterministic Uninstall registry entry, shortcut removal, and optional `[Code]` prompt to keep/remove user config & Edge cache while protecting recordings. | Deterministic ARP entry & file removal (`RemoveExistingProducts`), limited interactive user prompts in silent MSI flows unless wrapped in Burn. | Clean AppData package virtualization teardown (`LocalCache`), but risks deleting packaged/virtualized state unexpectedly if misconfigured. |
| **Per-User vs Per-Machine** | **Supports Per-User default (`%LOCALAPPDATA%\Programs`, `PrivilegesRequired=lowest`, zero UAC)** AND optional per-machine (`{autopf}`, `/ALLUSERS`) cleanly in one installer. | Supporting dual-mode (`ALLUSERS` switcher) cleanly in a single MSI introduces Windows Installer ICE warnings and UAC prompt edge cases. | Per-user AppModel install by default; machine-wide provisioning requires PowerShell (`Add-AppxProvisionedPackage`) & admin. |
| **App Data Preservation** | Never touches `%USERPROFILE%\Videos\OpenScreenRec` or `%APPDATA%\OpenScreenRec` unless explicitly scripted; upgrades preserve all configs & recordings. | Never touches `%USERPROFILE%` folders outside component directories; safe for recordings/config. | AppContainer redirects `%APPDATA%` / `%LOCALAPPDATA%` into package-private virtual folders (`Packages\<PFN>\LocalCache`), complicating existing `%APPDATA%\OpenScreenRec` paths and external file handoff. |
| **Code Signing** | Works unsigned (SmartScreen warning until reputation/OV/EV cert applied) and natively supports Authenticode `signtool.exe` both inside `.iss` (`SignedUninstaller`) and on setup `.exe`. | Supports Authenticode signing on `.msi` and Burn bootstrapper; unsigned `.msi` installs cleanly with standard SmartScreen warning. | **Strictly requires trusted code signing** — Windows blocks unsigned MSIX installation unless Developer Mode is enabled or the cert is manually installed in `LocalMachine\TrustedPeople`. |
| **Architecture Compatibility (`msedge.exe` + Tray + External Paths)** | Full native Win32 integrity level: `RegisterHotKey`, WGC, MF, `explorer /select`, `%USERPROFILE%\Videos`, arbitrary `output_directory`, and `msedge.exe --app=...` work identically to native dev builds. | Same native Win32 integrity level; fully compatible with current architecture. | Poor fit without `runFullTrust` + broad filesystem permissions: AppContainer filesystem virtualization interferes with arbitrary user `output_directory`, `msedge.exe` profile launching, and Explorer shell integration. |
| **CI/CD & Maintenance** | Available via Chocolatey/winget on GitHub Actions `windows-latest`; 1 compact `.iss` file (< 120 lines), low maintenance. | Requires .NET SDK / WiX CLI restore on `windows-latest`; higher XML boilerplate whenever assets change. | Complex manifest + mandatory signing secret management in CI before any testable artifact can even be installed on clean testers' machines. |

---

## 3. Recommended Packaging Technology & Rationale

**Primary Recommendation:** **Inno Setup 6 (`iscc.exe`)** generating `OpenScreenRec-<version>-windows-x64-setup.exe`, paired with a **Portable Archive** (`OpenScreenRec-<version>-windows-x64-portable.zip`) built from the exact same verified staging directory.

### Why Inno Setup Fits OpenScreenRec Best
1. **Matches Win32 Tray + Loopback + Edge App Mode Without Virtualization Friction**: OpenScreenRec already uses standard `%APPDATA%\OpenScreenRec\config.json`, arbitrary user-selectable `output_directory` via `IFileOpenDialog`, Windows tray/global hotkeys, `explorer.exe /select`, and external `msedge.exe --app=...` windows. Inno Setup installs a clean Win32 desktop app without MSIX containerization barriers.
2. **Default Per-User (Zero-Admin) Installation with Optional All-Users Override**: `PrivilegesRequired=lowest` with `PrivilegesRequiredOverridesAllowed=dialog commandline` lets standard Windows users install immediately to `%LOCALAPPDATA%\Programs\OpenScreenRec` while still giving IT/power users `/ALLUSERS` to install into `C:\Program Files\OpenScreenRec`.
3. **Zero Friction Before Purchasing a Code-Signing Certificate**: Early open-source GitHub releases can be tested and installed immediately on clean Windows machines (with honest SmartScreen documentation), whereas MSIX outright refuses unsigned installs without Developer Mode or manual root-trust import. Furthermore, Inno Setup automatically signs both the generated uninstaller (`SignTool`) and outer setup executable when a certificate is supplied later.
4. **Effortless Bundling of Vite Hashed Frontend Assets**: A single `Source: "ui\dist\*"; DestDir: "{app}\ui\dist"; Flags: ignoreversion recursesubdirs createallsubdirs` rule tracks Vite's content-hashed asset names (`index-<hash>.js`, `index-<hash>.css`) automatically with zero manual file-list maintenance.
5. **Deterministic Mutex Close + Clean Upgrades**: Using `AppMutex=Local\OpenScreenRecSingleInstance` + `CloseApplications=force` instructs Inno Setup to signal running instances gracefully before file replacement, protecting active MP4 finalization.

*(Enterprise `.msi` support via WiX Toolset v4/v5 remains a clean future Phase 10 addition if enterprise GPO deployment is requested, reusing the exact same staging layout.)*

---

## 4. Production Bundle Architecture

Every file placed into the staged distribution folder (`dist/staging/OpenScreenRec/`) and packaged into the Inno Setup installer and portable ZIP:

```text
OpenScreenRec/                      ({app} install root)
├── openscreenrec.exe               (Release GUI-subsystem x86_64 MSVC static-CRT binary)
├── LICENSE                         (MIT License)
├── README.txt                      (Concise end-user quick-start & hotkeys notice — no dev toolchain instructions)
├── ui/
│   └── dist/
│       ├── index.html              (Vite entry HTML injected dynamically with __INITIAL_DATA__)
│       └── assets/
│           ├── index-*.js          (Compiled React + TypeScript UI bundle)
│           └── index-*.css         (Bundled stylesheet)
└── assets/                         (Optional runtime resources if needed; app icon primarily embedded in openscreenrec.exe)
```

### Explicit Exclusions from Production Distribution
- **No Rust toolchain**, Cargo files, PDB debug symbol files (`*.pdb` optionally uploaded as a separate GitHub Release debug-symbol zip, never installed on end-user machines).
- **No Node.js, `npm`, `ui/node_modules`, or `ui/src`**.
- **No FFmpeg or FFprobe binaries or DLLs** (strictly development/test tools).
- **No WebView2 Loader DLL (`WebView2Loader.dll`) or bundled Chromium/Edge binaries**, preserving the existing `msedge.exe --app=...` + loopback HTTP/SSE presentation architecture.
- **No VC++ Redistributable (`vc_redist.x64.exe`)** when built with MSVC `+crt-static`.

### Microsoft Edge & Fallback Policy (Keeping Current Architecture)
- **Primary Path**: `find_edge_binary()` locates Windows' preinstalled `msedge.exe` and opens `--app=http://127.0.0.1:<port>/?modal=library|settings` using a dedicated profile directory (`%LOCALAPPDATA%\OpenScreenRec\edge-profile`, avoiding `%TEMP%` eviction and never touching the user's personal Edge profile).
- **Degraded Fallback (Edge Missing / Uninstalled)**: Keep the existing `rundll32 url.dll,FileProtocolHandler <url>` fallback (opens in the user's default system browser when Settings/Library is opened); capture, hotkeys, tray controls, screenshots, and MP4 recording remain 100% functional without Edge. Add an explicit Win32 MessageBox error only if spawning both Edge and the shell fallback fails (for example, if no browser handler exists on an LTSC/Server build), explaining how to install Microsoft Edge or set a default browser. Do **not** switch to WebView2 without a separate architectural decision.

---

## 5. Windows Installation, Directory & Data Architecture

| Component | Target Location (Per-User Default) | Target Location (Optional `/ALLUSERS`) | Ownership & Persistence |
| :--- | :--- | :--- | :--- |
| **Application Binaries & `ui/dist`** | `%LOCALAPPDATA%\Programs\OpenScreenRec\` | `C:\Program Files\OpenScreenRec\` | Managed & replaced by installer/uninstaller |
| **Start Menu Shortcut** | `%APPDATA%\Microsoft\Windows\Start Menu\Programs\OpenScreenRec\OpenScreenRec.lnk` | `%ProgramData%\Microsoft\Windows\Start Menu\Programs\OpenScreenRec\OpenScreenRec.lnk` | Created with `WorkingDirectory = {app}`; removed on uninstall |
| **Desktop Shortcut** | `%USERPROFILE%\Desktop\OpenScreenRec.lnk` | `%PUBLIC%\Desktop\OpenScreenRec.lnk` | Optional task checkbox (unchecked or checked per UX standard, never forced on upgrades unless requested); removed on uninstall |
| **Application Config** | `%APPDATA%\OpenScreenRec\config.json` | `%APPDATA%\OpenScreenRec\config.json` (per-user always!) | **Preserved across all upgrades; preserved on uninstall by default** |
| **App Diagnostics Logs & Edge Cache** | `%LOCALAPPDATA%\OpenScreenRec\logs\openscreenrec.log`<br>`%LOCALAPPDATA%\OpenScreenRec\edge-profile\` | `%LOCALAPPDATA%\OpenScreenRec\...` (per-user) | App-managed diagnostic/browser cache; safe to clean on user-confirmed full removal |
| **User Recordings & Trimmed Exports** | `%USERPROFILE%\Videos\OpenScreenRec\` (or user's configured `output_directory`) | Same (per-user) | **User personal content — NEVER deleted by installer or uninstaller** |
| **User Screenshots** | `<output_directory>\Screenshots\` (or configured `screenshot.save_directory`) | Same (per-user) | **User personal content — NEVER deleted by installer or uninstaller** |
| **Registry ARP Metadata** | `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\{<APP-GUID>}_is1` | `HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall\{<APP-GUID>}_is1` | Publisher, `DisplayVersion`, `InstallLocation`, `DisplayIcon`, `UninstallString`, `URLInfoAbout` |

### Startup, First-Launch & Uninstall Workflow
1. **Installer Completion**: Offers an optional `[Run]` checkbox `"Launch OpenScreenRec"` (`nowait postinstall skipifsilent`).
2. **First Launch on Clean Machine**:
   - Acquires single-instance Win32 mutex (`Local\OpenScreenRecSingleInstance`).
   - Loads `%APPDATA%\OpenScreenRec\config.json` cleanly via `AppConfig::load()`, falling back to defaults if absent (never requiring config creation by the installer).
   - Creates `%USERPROFILE%\Videos\OpenScreenRec` lazily and runs `cleanup_stale_partial_exports()` to sweep any leftover `.osr_trim_*.partial.mp4` staging artifacts.
   - Initializes tray icon, floating pill toolbar, hotkeys, and loopback HTTP server; runs without console window.
   - Note: First-run tray discovery should either display a non-intrusive tray balloon notification (`"OpenScreenRec is running — press Alt+S or click the toolbar"`, shown once per install/first config creation) or remain ready immediately so users know where the tray/edge pill lives.
3. **Uninstallation Policy**:
   - Signals running `openscreenrec.exe` cleanly via mutex/window close (`CloseApplications`) so any active recording finalizes and Edge preview closes before binary deletion.
   - Removes `{app}` binaries, `ui\dist`, Start Menu & Desktop shortcuts, and ARP registry entry.
   - **Never touches `%USERPROFILE%\Videos\OpenScreenRec\` or any user `output_directory` / `Screenshots` folder.**
   - Optionally prompts interactive uninstallers (`"Also remove OpenScreenRec settings and Edge preview cache in AppData?"` — defaulting to **No** in silent/default uninstall) while **never** removing user MP4s/PNGs under any uninstall flag.

---

## 6. Upgrade, Versioning & Migration Policy

- **Semantic Versioning (`MAJOR.MINOR.PATCH`)**: Workspace & UI start aligned at `0.1.0` -> first public distributable target `0.2.0` (or `1.0.0` at GA), driven from one canonical version source in `Cargo.toml` (`workspace.package.version` / `crates/app/Cargo.toml`) synchronized with `ui/package.json` and Windows PE `FileVersion` (`MAJOR.MINOR.PATCH.0` numeric + SemVer string).
- **Installer Version & `AppId`**: Inno Setup uses a fixed permanent `AppId` GUID (`{{...}}`) so v0.3.0 upgrades v0.2.0 in place without creating duplicate entries in Windows *Installed Apps*. `VersionInfoVersion` and `AppVersion` match the release tag.
- **Configuration Forward & Backward Compatibility**:
  - `AppConfig` already deserializes older JSON cleanly via `#[serde(default = ...)]` on fields added across Phases 5–8 (`quality_preset`, `resolution_preset`, `encoder_mode`, `screenshot`, `webcam`).
  - **Planned Improvement**: Add an optional `schema_version: u32` field (defaulting cleanly via serde for legacy files) before breaking any future key names, preserving unknown user paths (`output_directory`, `microphone_device_id`, `playback_device_id`) and writing atomically via temporary file rename.
- **Upgrade & Rollback**:
  - Automatic self-updating is **out of scope for v1** (no strong need over standard GitHub Releases downloads, and avoids shipping an unrequested background updater daemon/network surface).
  - Manual downgrade/rollback works safely because `config.json` keeps backward-compatible serde defaults and recordings in `Videos\OpenScreenRec` use standard MP4/PNG formats untouched by installers.
  - Same-context upgrades (per-user -> per-user) overwrite seamlessly; cross-context switches (per-user installed and later user picks `/ALLUSERS`) should warn or detect an existing install in `HKCU`/`HKLM` before proceeding to prevent dual conflicting shortcuts/autostart entries.

---

## 7. Clean-Machine Prerequisites Matrix

| Requirement | Minimum Baseline | How Provided | Notes / Failure Behavior |
| :--- | :--- | :--- | :--- |
| **Operating System** | Windows 10 (64-bit, Version 1903 / Build 18362+) or Windows 11 (64-bit) | End-user OS | Required for `Windows.Graphics.Capture` (`CreateForMonitor`) and modern Media Foundation / DXGI APIs; installer sets `MinVersion=10.0.18362`, `ArchitecturesAllowed=x64compatible`, `ArchitecturesInstallIn64BitMode=x64compatible`. |
| **Media Foundation (MF)** | Desktop Windows Media Pack (`mf.dll`, `mfplat.dll`, `mfreadwrite.dll`) | Inbox on Home / Pro / Enterprise | **Windows 10/11 N / KN Editions** omit the Media Feature Pack; clean-machine documentation & startup/installer preflight should advise installing Windows Media Feature Pack (`DISM / Optional Features`) if `MFStartup` fails. |
| **Direct3D 11 / DXGI** | WDDM driver with Direct3D 11 + `d3dcompiler_47.dll` | Inbox on Windows 10/11 + GPU driver | Hardware H.264 acceleration uses vendor MFTs (Intel QSV proven); software H.264 MFT fallback handles VMs/headless/non-QSV adapters where supported. |
| **Microsoft Edge** | Edge (Chromium) `msedge.exe` | Inbox on updated Windows 10 & Windows 11 | Used for App Mode Settings, Library, and `VideoEditorModal` `<video>` MP4 playback (`H.264 + AAC`). Falls back to system default browser if absent. |
| **MSVC C Runtime** | None (0 external VC++ redistributable) | Linked statically (`+crt-static`) in release CI build | Avoids needing `vc_redist.x64.exe` bootstrapper or admin UAC during per-user install. |
| **Audio / Camera Endpoints** | Optional WASAPI endpoints & UVC webcam | End-user hardware | App records video-only gracefully if mic/loopback or webcam is absent/disabled. |
| **Dev Tools (Rust, Node, FFmpeg)** | **NOT required** | Excluded from distribution | Clean user machines require zero developer runtimes. |

---

## 8. Code Signing & Distribution Security Strategy

### 8.1 Technical Signing Architecture
- **Authenticode Signing (`signtool.exe`)**: Both internal binaries (`openscreenrec.exe`), the Inno Setup uninstaller binary (`SignTool=` directive / `SignedUninstaller=yes`), and the final setup executable (`OpenScreenRec-<version>-windows-x64-setup.exe`) should be signed using SHA-256 file digest (`/fd sha256`), RFC 3161 timestamping (`/tr http://timestamp.digicert.com` or Sectigo `/td sha256`) so signatures remain valid after certificate expiration, verified via `signtool verify /pa /v`.
- **Certificate Options**:
  1. **Standard OV Code Signing Certificate** (issued via hardware token / Azure Trusted Signing / DigiCert / Sectigo — typically paid annual identity-verified certificate; SmartScreen reputation still accrues over downloads unless EV or Microsoft Trusted Signing).
  2. **Microsoft Trusted Signing (Azure)**: Lower-cost/cloud HSM Authenticode option when eligible, offering immediate or rapid SmartScreen reputation integration.
  3. **Unsigned Community Early Releases (No Certificate Purchased Yet)**: Viable for initial GitHub Releases with Inno Setup + Portable ZIP, provided every release publishes exact **SHA-256 checksums (`SHA256SUMS.txt`)** and transparently documents Windows SmartScreen ("More info -> Run anyway") until signing credentials are configured.

### 8.2 Phased Policy for First Release
- **Signing is NOT technically mandatory for Inno Setup or Portable ZIP execution** (unlike MSIX), and **we do not assume or purchase a certificate automatically**.
- Design CI release automation with **conditional signing**: if CI secrets (`WINDOWS_SIGN_PFX_BASE64` / Azure Trusted Signing OIDC + `WINDOWS_SIGN_CERT_PASSWORD`) exist on a protected release environment, sign every PE + installer + verify `signtool verify /pa`; otherwise emit clearly labeled unsigned artifacts alongside signed/verified SHA-256 manifests (`SHA256SUMS.txt`).

---

## 9. Reproducible Build & Release Automation Pipeline

Design for `.github/workflows/release.yml` (triggered only by signed/annotated semver tags `v*.*.*` or manual `workflow_dispatch` on protected `main`, with GitHub Environment protection before publication):

1. **Preflight & Version Consistency Check**: Extract tag version, verify `Cargo.toml` and `ui/package.json` match the release tag, enforce clean working tree.
2. **Frontend Production Build**:
   - `npm ci` + `npm run build` + `npm test` inside `ui/` (`tsc && vite build`, outputting clean `ui/dist/`).
3. **Rust Release Build & Verification**:
   - Build `--release --locked` on `windows-latest` (`x86_64-pc-windows-msvc`) with `RUSTFLAGS="-C target-feature=+crt-static"` and embedded `.rc`/`.ico`/manifest resources.
   - Run `cargo test --workspace --locked` (`110` workspace tests passing).
4. **Staging & Portable Archive Packaging**:
   - Copy `target/release/openscreenrec.exe`, `ui/dist/`, `LICENSE`, and user `README.txt` cleanly into staging directory.
   - Assert PE imports contain no unexpected CRT/MinGW/FFmpeg/Node dependencies and PE subsystem = Windows GUI (`2`).
   - Package `OpenScreenRec-<version>-windows-x64-portable.zip`.
5. **Installer Compilation (Inno Setup 6)**:
   - Install/locate `ISCC.exe` cleanly on `windows-latest` and compile `installer/openscreenrec.iss` -> `OpenScreenRec-<version>-windows-x64-setup.exe`.
6. **Optional Authenticode Signing & Verification**:
   - Sign `openscreenrec.exe` (pre-staging/uninstaller) and `*-setup.exe` when signing secrets are configured; run `signtool verify /pa`.
   - Generate `SHA256SUMS.txt` and release build metadata (Rust version, Node version, target triple, commit SHA, artifact sizes).
7. **Automated Clean-Runner Install/Uninstall Smoke Test**:
   - Install `OpenScreenRec-<version>-windows-x64-setup.exe /VERYSILENT /CURRENTUSER /SUPPRESSMSGBOXES` into clean directory on runner -> verify `openscreenrec.exe` & `ui\dist\index.html` exist, ARP registry keys exist, start `--version`/`--help` (or timed launch + clean close), run uninstaller `/VERYSILENT` -> verify binaries removed cleanly and simulated `Videos\OpenScreenRec` + `%APPDATA%\OpenScreenRec\config.json` preserved!
8. **GitHub Release Draft Publication**:
   - Publish draft/tagged GitHub Release attaching `*-setup.exe`, `*-portable.zip`, `SHA256SUMS.txt`, optional debug symbols zip, and SmartScreen/prerequisite release notes. Do **not** auto-publish unreviewed releases from PRs or feature branches.

---

## 10. Clean-Machine Acceptance Plan

Execute manually/semi-automatically on a **fresh Windows 10/11 VM or clean non-developer user account** (no Rust, Node, npm, VS Build Tools, or FFmpeg installed):

1. **Install & Shortcut Verification**:
   - Run `OpenScreenRec-<version>-windows-x64-setup.exe` without admin rights; verify installs cleanly to `%LOCALAPPDATA%\Programs\OpenScreenRec`, creates Start Menu shortcut (and optional Desktop shortcut), displays correct Publisher/Version/Icon in Windows *Installed Apps*.
2. **First Launch & Tray/Toolbar Checks**:
   - Launch from Start Menu; verify **no console window appears**, high-DPI tray/edge pill renders crisply, and duplicate launch focuses/reuses existing instance cleanly without double tray icons.
3. **End-to-End Recording, Trimming & Missing-Edge Matrix**:
   - Open Settings and Library (`msedge.exe --app=...`), capture screen + audio + webcam/screenshot, trim via `VideoEditorModal`, confirm outputs saved in `%USERPROFILE%\Videos\OpenScreenRec` and logs written to `%LOCALAPPDATA%\OpenScreenRec\logs`.
   - Simulate `msedge.exe` unavailable (e.g., clean sandbox/renamed path override test) and verify fallback opens cleanly in default browser without crashing capture.
4. **Upgrade Preservation Test**:
   - Modify config + keep existing MP4 recordings -> run newer installer `N+1` while app is running -> verify clean close, upgrade completes, config and all recordings remain untouched.
5. **Uninstall Preservation Test**:
   - Run Windows *Installed Apps -> Uninstall* -> verify program files, Start Menu, Desktop shortcut, and ARP entry are removed while **all MP4 recordings, PNG screenshots, and user config in `%APPDATA%\OpenScreenRec\config.json` remain intact**.
   - Repeat with Portable ZIP extracted to a non-standard folder to verify portable execution.

---

## 11. Known Risks & Limitations

| Risk / Limitation | Impact | Mitigation in Phase 9 Implementation |
| :--- | :--- | :--- |
| **SmartScreen Unknown Publisher Warning (Unsigned)** | First-time users see *"Windows protected your PC"* until OV/EV/Trusted Signing reputation is established. | Sign builds as soon as a certificate is provisioned; publish verifiable `SHA256SUMS.txt` and clear release instructions in the meantime. |
| **Windows N / KN Editions Lack Media Feature Pack** | `MFStartup` / H.264 / AAC MFTs fail when Media Feature Pack is missing. | Document prerequisite clearly; preflight `MediaFoundationContext::init()` with actionable error dialog pointing to Windows Optional Features -> Media Feature Pack. |
| **Console Window & Invisible Logs** | Current binary uses console subsystem (`PE_SUBSYSTEM = 3`); suppressing console loses `println!` telemetry. | Enable `windows_subsystem = "windows"` in release + bounded rotating file logger in `%LOCALAPPDATA%\OpenScreenRec\logs\`. |
| **No Running-App Single-Instance Mutex Yet** | Installer upgrades or second launches can leave conflicting tray instances or lock `openscreenrec.exe`. | Implement `Local\OpenScreenRecSingleInstance` mutex + graceful `WM_CLOSE` handler + Inno `AppMutex`. |
| **High-DPI Scaling Without Manifest** | Edge pill / tray / native modals may look blurry on 150%/200% monitors. | Embed application manifest with `<dpiAwareness>PerMonitorV2</dpiAwareness>`. |
| **Microsoft Edge App Profile in `%TEMP%`** | OS temp cleanup may purge Edge cache or leave orphaned temp dirs. | Relocate `--user-data-dir` to `%LOCALAPPDATA%\OpenScreenRec\edge-profile`. |

---

## 12. Phase 9 Implementation Sequence (When Approved)

Each implementation sub-step below stays strictly scoped and testable:

1. **Step 9.1 — Windows Application Metadata, Icon, Manifest & GUI Subsystem**:
   - Add application `.ico`, `.manifest` (`PerMonitorV2`), `build.rs` version/resource embedding, `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]` (preserving `--test-*` console attachment when invoked from a terminal), and replace `IDI_APPLICATION` in `DesktopShell`.
2. **Step 9.2 — Single-Instance Mutex, Graceful Upgrade Close, File Logging & Edge Profile Hardening**:
   - Add `Local\OpenScreenRecSingleInstance` + clean exit handling, rotating file logger in `%LOCALAPPDATA%\OpenScreenRec\logs`, `%LOCALAPPDATA%\OpenScreenRec\edge-profile`, `schema_version` compatibility guard in `AppConfig`, and clear error UX if Media Foundation initialization or browser fallback fails.
3. **Step 9.3 — Staging Script & Inno Setup Installer (`installer/openscreenrec.iss`)**:
   - Add reproducible build/staging script, Inno Setup script (per-user default + optional `/ALLUSERS`, `AppMutex`, `CloseApplications`, uninstall data-preservation rules), and Portable ZIP target.
4. **Step 9.4 — CI/CD Release Workflow & Clean-Machine Verification**:
   - Add `.github/workflows/release.yml` (tag/dispatch gated, `+crt-static` MSVC build, conditional Authenticode signing + `signtool verify`, silent install/upgrade/uninstall smoke test, `SHA256SUMS.txt`) and execute clean Windows VM acceptance checklist before tagging the first release.
