# OpenScreenRec — Phase 9 Architecture & Planning
## Windows Packaging, Installation & Distribution

**Status:** Steps 9.1–9.4 Implemented (Pending CI & Clean-VM Acceptance — See [phase-9-final-acceptance.md](./phase-9-final-acceptance.md))  
**Target Platform:** Windows 11 x64 (Primary) & Windows 10 22H2 x64 (Compatibility Target)  
**Application Version:** `0.2.0`  
**Publisher Display Name:** `OpenScreenRec Project`  
**Permanent AppId GUID:** `{9F2CA7D8-7A19-4964-9673-775455A9D847}` (Inno Setup `AppId={{9F2CA7D8-7A19-4964-9673-775455A9D847}}`; committed once, never regenerated during builds)  
**Release Signing:** Unsigned for initial release (documented SmartScreen notice + `SHA256SUMS.txt`)  
**Installer Technology:** Inno Setup 7.1.1 x64 (installer implementation deferred to Step 9.3)  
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

**Primary Recommendation:** **Inno Setup 7.1.1 x64 (`iscc.exe`)** generating `OpenScreenRec-<version>-windows-x64-setup.exe`, paired with a **No-Installer ZIP Distribution** (`OpenScreenRec-<version>-windows-x64-portable.zip`) built from the exact same verified staging directory. Note: the ZIP is a **no-installer distribution**, not a fully self-contained USB-style portable mode (it still stores config in `%APPDATA%\OpenScreenRec`, logs/Edge profile in `%LOCALAPPDATA%\OpenScreenRec`, and recordings in `%USERPROFILE%\Videos\OpenScreenRec`).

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
| **Desktop Shortcut** | `%USERPROFILE%\Desktop\OpenScreenRec.lnk` | `%PUBLIC%\Desktop\OpenScreenRec.lnk` | Optional task checkbox (**unchecked by default**, never forced on upgrades unless requested); removed on uninstall |
| **Application Config** | `%APPDATA%\OpenScreenRec\config.json` | `%APPDATA%\OpenScreenRec\config.json` (per-user always!) | **Preserved across all upgrades; preserved on uninstall by default** |
| **App Diagnostics Logs & Edge Cache** | `%LOCALAPPDATA%\OpenScreenRec\logs\openscreenrec.log`<br>`%LOCALAPPDATA%\OpenScreenRec\edge-profile\` | `%LOCALAPPDATA%\OpenScreenRec\...` (per-user) | App-managed diagnostic/browser cache; safe to clean on user-confirmed full removal |
| **User Recordings & Trimmed Exports** | `%USERPROFILE%\Videos\OpenScreenRec\` (or user's configured `output_directory`) | Same (per-user) | **User personal content — NEVER deleted by installer or uninstaller** |
| **User Screenshots** | `<output_directory>\Screenshots\` (or configured `screenshot.save_directory`) | Same (per-user) | **User personal content — NEVER deleted by installer or uninstaller** |
| **Registry ARP Metadata** | `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\{9F2CA7D8-7A19-4964-9673-775455A9D847}_is1` | `HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall\{9F2CA7D8-7A19-4964-9673-775455A9D847}_is1` | Publisher (`OpenScreenRec Project`), `DisplayVersion` (`0.2.0`), `InstallLocation`, `DisplayIcon`, `UninstallString`, `URLInfoAbout` |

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

- **Semantic Versioning (`MAJOR.MINOR.PATCH`)**: Workspace & UI aligned at `0.2.0` for the first public distributable target, driven from canonical `0.2.0` metadata in `Cargo.toml` (`crates/*/Cargo.toml`) synchronized with `ui/package.json` and Windows PE `FileVersion` (`0.2.0.0` numeric + `0.2.0` SemVer string).
- **Installer Version & `AppId`**: Inno Setup uses the fixed permanent `AppId` GUID (`{{9F2CA7D8-7A19-4964-9673-775455A9D847}}`) so future upgrades replace `0.2.0` in place without creating duplicate entries in Windows *Installed Apps*. `VersionInfoVersion` and `AppVersion` match the release tag.
- **Configuration Forward & Backward Compatibility**:
  - `AppConfig` already deserializes older JSON cleanly via `#[serde(default = ...)]` on fields added across Phases 5–8 (`quality_preset`, `resolution_preset`, `encoder_mode`, `screenshot`, `webcam`).
  - **Schema Migration & Future Preservation (`schema_version = 1`)**: Unversioned configs (`0`) migrate to `1` atomically while preserving all user settings and paths; **unsupported future configuration schemas (`schema_version > 1`) must never be overwritten by an older application**.
- **Upgrade & Rollback**:
  - Automatic self-updating is **out of scope for v1** (no strong need over standard GitHub Releases downloads, and avoids shipping an unrequested background updater daemon/network surface).
  - Manual downgrade/rollback works safely because `config.json` keeps backward-compatible serde defaults and recordings in `Videos\OpenScreenRec` use standard MP4/PNG formats untouched by installers.
  - Same-context upgrades (per-user -> per-user) overwrite seamlessly; cross-context switches (per-user installed and later user picks `/ALLUSERS`) should warn or detect an existing install in `HKCU`/`HKLM` before proceeding to prevent dual conflicting shortcuts/autostart entries.

---

## 7. Clean-Machine Prerequisites Matrix

| Requirement | Minimum Baseline | How Provided | Notes / Failure Behavior |
| :--- | :--- | :--- | :--- |
| **Operating System** | Windows 11 x64 (Primary) & Windows 10 22H2 x64, Build 19045+ (Compatibility Target) | End-user OS | Required for `Windows.Graphics.Capture` and modern Media Foundation / DXGI APIs; installer sets `MinVersion=10.0.19045`, `ArchitecturesAllowed=x64compatible`, `ArchitecturesInstallIn64BitMode=x64compatible`. **Note:** Windows 10 22H2 standard editions reached Microsoft end of support on October 14, 2025; application compatibility does not mean Microsoft security support. |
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
5. **Installer Compilation (Inno Setup 7.1.1 x64)**:
   - Download official `innosetup-7.1.1-x64.exe` from `https://github.com/jrsoftware/issrc/releases/download/is-7_1_1/innosetup-7.1.1-x64.exe`, verify pinned SHA-256 (`8a5a6711c3766a6e5fb74f280ba0e3551e719ce94538d901fdbd1f8f9920b3f0`) and `Get-AuthenticodeSignature` (`Status = Valid`, signer `Pyrsys B.V.`), install in portable compiler mode (`/PORTABLE=1` into `$env:RUNNER_TEMP\InnoSetup-7.1.1-x64`), verify the compiler via the Inno Setup preprocessor (`ISCC.exe --preprocess` enforcing `#if VER != EncodeVer(7, 1, 1, 0)` in `installer/openscreenrec.iss`, rather than `ISCC.exe` PE `ProductVersion` which reports `0.0.0.0`), and compile `installer/openscreenrec.iss` -> `OpenScreenRec-<version>-windows-x64-setup.exe`.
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

1. **Step 9.1 — Windows Application Metadata, Icon, Manifest & GUI Subsystem** *(Complete)*:
   - Added application `.ico`, `.manifest` (`PerMonitorV2`), `.rc`, pure-Rust COFF `.rsrc` `build.rs` resource embedding, `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]` with `--test-*`/`--bench*`/`--inspect-encoder` console attachment, GUI startup/UI error dialogs, and embedded tray icon loading in `DesktopShell`.
2. **Step 9.2 — Single-Instance Mutex, Graceful Upgrade Close, File Logging & Edge Profile Hardening** *(Complete)*:
   - Implemented `Local\OpenScreenRecSingleInstance` mutex + `WM_OSR_ACTIVATE_EXISTING` tray balloon notification, bounded `ExportJobCoordinator::shutdown_and_wait() -> bool` + `SettingsWindow::shutdown() -> bool` preserving staging files on stalled workers, rotating file logger (`openscreenrec.log`, 2 MiB max, 5 archives) in `%LOCALAPPDATA%\OpenScreenRec\logs\` with token/ticket redaction, `%LOCALAPPDATA%\OpenScreenRec\edge-profile`, `schema_version = 1` migration & corrupt/future-version protection in `AppConfig`, and Media Foundation / missing-browser error UX.
3. **Step 9.3 — Staging Script & Inno Setup Installer (`installer/openscreenrec.iss`)** *(Complete)*:
   - Created [scripts/package-windows.ps1](../../scripts/package-windows.ps1) (external staging, version consistency checks across all 9 crates + `ui/package.json` + `openscreenrec.iss`, PE & CRT verification, user `README.txt`, no-installer ZIP `OpenScreenRec-0.2.0-windows-x64-portable.zip`, Inno Setup 7.1.1 x64 compilation, and `SHA256SUMS.txt` generation) and [installer/openscreenrec.iss](../../installer/openscreenrec.iss).
4. **Step 9.4 — CI/CD Release Workflow & Clean-Machine Verification** *(Workflow & Local Verification Complete; CI/VM Run Pending)*:
   - Added [`.github/workflows/release.yml`](../../.github/workflows/release.yml) (tag/dispatch gated, `x86_64-pc-windows-msvc` `+crt-static` build, pinned Inno Setup 7.1.1 x64 compilation, Portable ZIP parity check, silent install/upgrade/uninstall smoke test, `SHA256SUMS.txt`, and protected `release` environment draft release).
   - Recorded local Windows 10 22H2 (`19045.6466`) regression results (`12` UI tests, `123` Rust workspace tests, hardware CLI suites, isolated space-path ZIP + future-schema checks) and pending CI/VM gates in [phase-9-final-acceptance.md](./phase-9-final-acceptance.md).

---

## 13. Step 9.1 Implementation & Verification Record

1. **Files Changed**:
   - `crates/app/assets/openscreenrec.ico` (new): multi-size 32-bit RGBA Windows icon (`16x16`, `24x24`, `32x32`, `48x48`, `64x64` BMP/DIB + `256x256` PNG).
   - `crates/app/assets/openscreenrec.manifest` (new): Win32 application manifest (`PerMonitorV2`, `asInvoker`, Windows 10/11 compatibility, `longPathAware`).
   - `crates/app/assets/openscreenrec.rc` (new): standard Win32 resource script reference matching embedded resource IDs and `0.2.0` metadata.
   - `crates/app/build.rs` (new): pure-Rust COFF `.rsrc` object emitter embedding `RT_ICON` (3), `RT_GROUP_ICON` (14, ID `1`), `RT_VERSION` (16, ID `1`), and `RT_MANIFEST` (24, ID `1`) into `openscreenrec.exe` without requiring external `rc.exe` or `windres`.
   - `crates/app/src/main.rs`: added `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]`, `is_cli_invocation()`, `attach_or_alloc_console_for_cli()`, `show_startup_error_dialog()`, `--version`/`--help` support, and `env!("CARGO_PKG_VERSION")` banner.
   - `crates/app/Cargo.toml`, `crates/{audio,capture,core,desktop-shell,display,encoder,hotkey,region-selector}/Cargo.toml`, `ui/package.json`: updated version to `0.2.0`; added `Win32_System_Console`, `Win32_Storage_FileSystem`, `Win32_UI_WindowsAndMessaging` features in `crates/app/Cargo.toml` and `Win32_System_Console` in `crates/desktop-shell/Cargo.toml`.
   - `crates/desktop-shell/src/lib.rs`: replaced `IDI_APPLICATION` with `load_embedded_icon()` via `LoadImageW(..., 1usize as *const u16, IMAGE_ICON, cx, cy, LR_DEFAULTCOLOR)` using `SM_CXICON`/`SM_CYICON` and `SM_CXSMICON`/`SM_CYSMICON` with `DestroyIcon` cleanup on exit.
   - `crates/desktop-shell/src/settings_window.rs`: added `show_ui_error_dialog()` (`MessageBoxW` when `GetConsoleWindow() == 0`) for missing `ui/dist/index.html` and failed browser/Edge spawn.
   - `docs/implementation/phase-9-windows-packaging.md`: recorded approved Phase 9 decisions, permanent `AppId` GUID `{9F2CA7D8-7A19-4964-9673-775455A9D847}`, and Step 9.1 verification results.

2. **Icon & Resource Implementation**:
   - Original OpenScreenRec icon (`#18181B` rounded square, `#3B82F6` border, `#E4E4E7` viewfinder corners, `#EF4444` record dot) embedded across 6 resolutions (`16`, `24`, `32`, `48`, `64`, `256`).
   - `VS_VERSION_INFO` verified via Windows `FileVersionInfo`: `ProductName = OpenScreenRec`, `CompanyName = OpenScreenRec Project`, `FileVersion = 0.2.0`, `ProductVersion = 0.2.0`, `FileDescription = OpenScreenRec Screen Recorder`, `OriginalFilename = openscreenrec.exe`, `InternalName = openscreenrec`, `LegalCopyright = Copyright (c) 2026 OpenScreenRec Project (MIT License)`.

3. **Manifest & DPI Behavior**:
   - `RT_MANIFEST` (ID `1`, `1,261` bytes) embedded and verified to declare `<dpiAwareness>PerMonitorV2</dpiAwareness>`, `<dpiAware>true/pm</dpiAware>`, `asInvoker`, Windows 10/11 `<supportedOS>`, and `longPathAware`.

4. **GUI Subsystem Behavior**:
   - Release binary `target/release/openscreenrec.exe` (`5,677,178` bytes) has `PE_SUBSYSTEM = 2` (`IMAGE_SUBSYSTEM_WINDOWS_GUI`).
   - Smoke-tested GUI launch (`Start-Process target\release\openscreenrec.exe`): process stayed alive (`Running: True`, `MainWindowTitle: ''`) with no unwanted console window.

5. **CLI Console Attachment Behavior**:
   - Explicit CLI invocations (`--test-*`, `--bench*`, `--inspect-encoder`, `--measure-audio-clock`, `--help`, `-h`, `--version`, `-V`) preserve existing stdout pipes when redirected, otherwise call `AttachConsole(ATTACH_PARENT_PROCESS)` (falling back to `AllocConsole()` if no parent console exists) and bind `STD_OUTPUT_HANDLE` / `STD_ERROR_HANDLE` to `CONOUT$` before any `println!`/`eprintln!`.
   - Verified `target\release\openscreenrec.exe --version`, `--inspect-encoder`, `--test-audio-devices`, and `--test-record 2` all emit full console output and exit with code `0`.

6. **Tray Icon Changes**:
   - `DesktopShell` loads the embedded application icon (`MAKEINTRESOURCEW(1)`) at `SM_CXSMICON x SM_CYSMICON` for `NOTIFYICONDATAW.hIcon` and `WNDCLASSEXW.hIconSm`, and `SM_CXICON x SM_CYICON` for `WNDCLASSEXW.hIcon`, falling back to `IDI_APPLICATION` only if resource `1` is absent, and calls `DestroyIcon` on shutdown. All tray menu items, status indicators, and hotkeys are unchanged.

7. **Actual Release PE Inspection Results (`target/release/openscreenrec.exe` on `x86_64-pc-windows-gnu`)**:
   - `PE_MACHINE`: `0x8664` (`x64`)
   - `PE_SUBSYSTEM`: `2` (`WINDOWS_GUI`)
   - `RT_ICON` (3): 6 entries (`16..256` px); `RT_GROUP_ICON` (14): 1 entry (`90` bytes); `RT_VERSION` (16): 1 entry (`832` bytes); `RT_MANIFEST` (24): 1 entry (`1,261` bytes, `PerMonitorV2 = True`)
   - `Imported DLLs (24)`: `api-ms-win-core-synch-l1-2-0.dll`, `api-ms-win-core-winrt-error-l1-1-0.dll`, `api-ms-win-core-winrt-l1-1-0.dll`, `d3d11.dll`, `d3dcompiler_47.dll`, `gdi32.dll`, `kernel32.dll`, `mf.dll`, `mfplat.dll`, `mfreadwrite.dll`, `ntdll.dll`, `ole32.dll`, `oleaut32.dll`, `propsys.dll`, `psapi.dll`, `shell32.dll`, `user32.dll`, `userenv.dll`, `ws2_32.dll`, `bcryptprimitives.dll`, `bcrypt.dll`, `KERNEL32.dll`, `msvcrt.dll`, `ntdll.dll`
   - `FFmpeg/FFprobe imports`: `[]` (zero)
   - `CRT linkage`: `msvcrt.dll` (local GNU toolchain).

8. **Tests & Verification Counts**:
   - `cargo test --workspace --locked`: **110 passed, 0 failed** (`screenrec-audio` integration `14`, `screenrec-capture` unit `4` + `pip_compositor_test` `7` + `webcam_test` `3`, `screenrec-core` unit `22`, `screenrec-desktop-shell` unit `17` + `stream_api_test` `2` + `trim_api_test` `4` + `webcam_api_test` `1`, `screenrec-display` unit `2`, `screenrec-encoder` unit `10` + `mf_lifetime_test` `5` + `mf_trimmer_test` `17`, `screenrec-hotkey` unit `2`).
   - Release CLI verification: `--version` (`OpenScreenRec 0.2.0`), `--inspect-encoder` (Intel Quick Sync + Microsoft H264 MFT + D3D11), `--test-audio-devices`, and `--test-record 2` (100 frames, `930,949` bytes, `ftyp`/`moov` verified) all exited `0`.

9. **Unverified Target / Toolchain Limitations**:
   - `x86_64-pc-windows-msvc` could not be compiled locally because Visual Studio Build Tools / `link.exe` are not installed (`error: linker link.exe not found`). MSVC release PE verification (including `+crt-static` absence of `VCRUNTIME140.dll`) must be verified on the `windows-latest` CI runner.

10. **Phase 1–8 Regression Confirmation**:
    - All 110 workspace tests and live WGC + Media Foundation H.264 release recording (`--test-record 2`) passed without regressions; capture, audio, hotkey, tray, webcam, and editor pipelines remain intact.

---

## 14. Step 9.2 Implementation & Verification Record

1. **Files Changed**:
   - `crates/core/src/diag.rs` & `crates/core/src/lib.rs`: added `FileLogger`, `init_file_logging()`, `init_file_logging_in()`, `log_info`/`log_warn`/`log_error`, `redact_sensitive()`, `LOG_MAX_FILE_BYTES` (`2 MiB`), `LOG_MAX_ARCHIVES` (`5`), and 4 unit tests.
   - `crates/core/src/config.rs` & `crates/core/src/lib.rs`: added `CURRENT_CONFIG_SCHEMA_VERSION` (`1`), `AppConfig.schema_version`, `ConfigLoadReport`, `load_with_report()`, `load_from_path_with_report()`, `migrate_config()`, `backup_corrupt_config()`, and 3 unit tests.
   - `crates/desktop-shell/src/single_instance.rs` (new) & `crates/desktop-shell/src/lib.rs`: added `SingleInstanceGuard`, `SingleInstanceOutcome`, `SINGLE_INSTANCE_MUTEX_NAME` (`Local\OpenScreenRecSingleInstance`), `notify_existing_instance()`, `WM_OSR_ACTIVATE_EXISTING` tray balloon handler, `DesktopShell::stop()` `WM_CLOSE` wakeup, and 4 unit tests.
   - `crates/desktop-shell/src/export_coordinator.rs`: updated `shutdown_and_wait(&self, timeout: Duration) -> bool` so stalled workers return `false` at `timeout` without blocking indefinitely on `handle.join()`.
   - `crates/desktop-shell/src/settings_window.rs`: relocated Edge profile to `%LOCALAPPDATA%\OpenScreenRec\edge-profile` (`edge_profile_dir()`, `build_edge_launch_args()`), updated `SettingsWindow::shutdown() -> bool` to sweep stale staging files only when `shutdown_and_wait` returns `true`, improved missing-UI/missing-browser `MessageBoxW` copy, and added 2 unit tests.
   - `crates/desktop-shell/Cargo.toml`: added `Win32_Security` feature for `CreateMutexW`.
   - `crates/app/src/main.rs`: wired `init_file_logging`, panic hook, `SingleInstanceGuard::acquire()`, `MediaFoundationContext::init()` preflight (actionable Windows N/KN Media Feature Pack message), `AppConfig::load_with_report()` logging, and ordered shutdown releasing `_single_instance_guard` last.
   - `docs/implementation/phase-9-windows-packaging.md`: recorded Step 9.2 implementation and verification results.

2. **Mutex Naming & Isolation Model**:
   - Uses `Local\OpenScreenRecSingleInstance` via `CreateMutexW`. The `Local\` mutex is **session-scoped, with security governed by its Windows security descriptor** (created with default user DACL in the caller's session, preventing cross-session interference while blocking duplicate tray/server instances within the same session). Duplicate launches notify the existing `OpenScreenRec_FloatingToolbar` window via local Win32 `PostMessageW(WM_OSR_ACTIVATE_EXISTING)` (no network IPC) and exit cleanly.

3. **Shutdown Lifecycle**:
   - `ShellAction::Exit` breaks the main loop -> `camera_coordinator.stop_preview("app_shutdown")` -> finalize `active_recording` (logging any error) -> release `active_recording_guard` -> `desktop_shell.stop()` (`WM_CLOSE`) -> `settings_window.shutdown()` (5s bounded `export_coordinator.shutdown_and_wait`; sweeps `.partial.mp4` only if workers finished cleanly, otherwise logs warning and preserves staging for next startup) -> drop `hotkey_manager`, `desktop_shell`, and `_single_instance_guard` last.

4. **Logging Destination & Rotation/Retention Policy**:
   - Directory: `%LOCALAPPDATA%\OpenScreenRec\logs\` (`openscreenrec.log`).
   - Policy: rotates at `2 MiB` (`LOG_MAX_FILE_BYTES = 2_097_152`), retaining up to `5` archives (`openscreenrec.1.log` .. `openscreenrec.5.log`, <= ~12 MiB total). CLI modes echo to both file and console; GUI mode writes to file without spawning a console.

5. **Sensitive-Data Redaction Behavior**:
   - `redact_sensitive()` masks `ticket=`, `token=`, `auth_token=`, `password=`, `secret=`, `X-OpenScreenRec-Token:`, `Authorization:`, and JSON `"authToken"`/`"ticket"`/`"token"`/`"password"`/`"secret"` values with `[REDACTED]` prior to disk or console output.

6. **Edge Profile Migration Behavior**:
   - Relocated from `%TEMP%\openscreenrec_edge_profile` to `%LOCALAPPDATA%\OpenScreenRec\edge-profile`. Created on demand, preserved across startups/shutdowns, and stale `%TEMP%` cache is intentionally not copied. Default-browser `rundll32` fallback remains intact.

7. **Configuration Schema & Migration Rules**:
   - `CURRENT_CONFIG_SCHEMA_VERSION = 1`. Unversioned configs (`schema_version = 0`) migrate to `1` and persist atomically while preserving all hotkeys, video/audio/webcam/screenshot settings, and custom `output_directory`. Unknown future versions (`> 1`) are never overwritten; corrupt JSON is backed up to `config.json.corrupt.<timestamp>` before loading defaults.

8. **Missing-Browser & Startup Errors**:
   - Missing `ui/dist/index.html`, missing Edge + failed default browser, `SingleInstanceGuard` failure, and `MFStartup` failure (Windows N/KN Media Feature Pack guidance) present clear user-facing `MessageBoxW` dialogs without raw COM HRESULTs while logging technical details to `openscreenrec.log`.

9. **Test Names & Exact Counts**:
   - `cargo test --workspace --locked`: **123 passed, 0 failed** (`screenrec-core`: `29` including 4 new `diag` + 3 new `config` migration tests; `screenrec-desktop-shell`: `30` (`23` unit including 4 `single_instance` + 2 `edge_profile` tests, `2` `stream_api_test`, `4` `trim_api_test`, `1` `webcam_api_test`); `screenrec-audio`: `14`; `screenrec-capture`: `14` (`4` + `7` + `3`); `screenrec-display`: `2`; `screenrec-encoder`: `32` (`10` + `5` + `17`); `screenrec-hotkey`: `2`).
   - Release CLI & GUI verification: `--test-record 2` (`120` frames @ `60 FPS`, `736,929` bytes, exited `0`), live 2-instance GUI launch (`p1_alive=True`, `p2_exited=True`, `active_count=1`, persisted to `%LOCALAPPDATA%\OpenScreenRec\logs\openscreenrec.log`), and PE inspection (`5,869,745` bytes, `x64`, `WINDOWS_GUI`, 24 OS DLLs, zero FFmpeg imports, all resources intact).

10. **Remaining Limitations**:
    - `x86_64-pc-windows-msvc` (`+crt-static`) remains **mandatory for Step 9.4 CI verification** because local MSVC `link.exe` / VS Build Tools are not installed.
    - Installer scripts (Inno Setup 7.1.1 x64), Portable ZIP, and CI release workflow remain deferred to Steps 9.3–9.4.

11. **Confirmation**:
    - All Phase 1–8 capture, audio, hotkey, tray, webcam, screenshot, and trimming pipelines remain intact (`123/123` tests passing, zero regressions).

---

## 15. Step 9.3 Implementation & Verification Record

1. **Files Created / Changed**:
   - [scripts/package-windows.ps1](../../scripts/package-windows.ps1) (new): reproducible Windows x64 staging, version consistency gate, PE & CRT verification, user `README.txt` generator, Portable ZIP builder, pinned Inno Setup 7.1.1 x64 compiler invocation, and `SHA256SUMS.txt` manifest generator.
   - [installer/openscreenrec.iss](../../installer/openscreenrec.iss) (new): Inno Setup 7.1.1 x64 script (`AppId={{9F2CA7D8-7A19-4964-9673-775455A9D847}}`, `AppVersion=0.2.0`, `AppPublisher=OpenScreenRec Project`, per-user `{localappdata}\Programs\OpenScreenRec`, `PrivilegesRequired=lowest`, `MinVersion=10.0.19045`, `AppMutex=Local\OpenScreenRecSingleInstance`, `CloseApplications=yes`, Start Menu shortcut, optional Desktop shortcut `unchecked`, unsigned, and interactive-only optional settings/logs/Edge-profile cleanup that never deletes recordings).
   - `docs/implementation/phase-9-windows-packaging.md` & `docs/README.md`: updated with Step 9.3 design corrections and verification results.

2. **Staging Tree Structure** (built outside source tree in `%TEMP%\openscreenrec-dist-0.2.0\staging\OpenScreenRec\`):
   - `openscreenrec.exe` (`5,869,745` bytes)
   - `LICENSE` (`1,091` bytes)
   - `README.txt` (`3,722` bytes)
   - `ui\dist\index.html` (`518` bytes)
   - `ui\dist\assets\index-DexiYzGz.css` (`61` bytes)
   - `ui\dist\assets\index-DmynUp1y.js` (`366,811` bytes)

3. **Version Consistency & PE Verification**:
   - Verified `0.2.0` across all 9 `crates/*/Cargo.toml`, `ui/package.json`, `installer/openscreenrec.iss`, and `openscreenrec.exe` `FileVersionInfo`.
   - Default `package-windows.ps1` enforces `x86_64-pc-windows-msvc` + `-C target-feature=+crt-static` and rejects dynamic CRT imports (`VCRUNTIME140.dll`, `msvcrt.dll`) and FFmpeg/FFprobe imports. For local packaging-script/ZIP testing where `link.exe` is unavailable, `-ExecutablePath target\release\openscreenrec.exe -AllowNonMsvcTestArtifact -SkipInstaller` was used and explicitly labeled as a **non-MSVC packaging test artifact**.

4. **Portable ZIP & Test-Only Packaging Verification**:
   - Official release `SHA256SUMS.txt` is generated only for `x86_64-pc-windows-msvc` + `+crt-static` builds (never for GNU/non-MSVC test binaries).
   - Local `-AllowNonMsvcTestArtifact -SkipInstaller` emits `OpenScreenRec-0.2.0-windows-x64-TEST-ONLY-portable.zip` into `%TEMP%\openscreenrec-test-dist-0.2.0` (separate from official release output), with `SHA256SUMS.txt` omitted.

5. **Test Counts**:
   - `npm ci --prefix ui` + `npm run build --prefix ui` + `npm test --prefix ui`: **12 passed, 0 failed** (`3` suites).
   - `cargo test --workspace --locked`: **123 passed, 0 failed**.

6. **Unverified Local Toolchain Items (Mandatory in Step 9.4 CI)**:
   - `x86_64-pc-windows-msvc` + `+crt-static` release compilation and PE static-CRT check (no local VS Build Tools / `link.exe`).
   - Inno Setup 7.1.1 x64 compilation (`ISCC.exe` not installed locally), installer UI, upgrade, and uninstall smoke tests on a clean Windows VM/runner.
   - No real user recordings or `%APPDATA%\OpenScreenRec\config.json` were modified or deleted during testing.
