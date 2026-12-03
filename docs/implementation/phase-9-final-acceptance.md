# OpenScreenRec — Phase 9 Final Acceptance & Release Verification Report

**Release Version:** `0.2.0`  
**Publisher:** `OpenScreenRec Project`  
**Permanent AppId:** `{9F2CA7D8-7A19-4964-9673-775455A9D847}`  
**Signing Status:** Unsigned initial release (`SHA256SUMS.txt` provides integrity verification, not publisher authentication)  
**Release Acceptance Decision:** **`PENDING CI & CLEAN-VM ACCEPTANCE`**  
*(Local implementation and Windows 10 22H2 `19045.6466` GNU/test-artifact verification are complete; final release acceptance requires running [`.github/workflows/release.yml`](../../.github/workflows/release.yml) on `windows-latest` for MSVC `+crt-static` + Inno Setup 7.1.1 x64 and completing the clean Windows 11 x64 & Windows 10 22H2 VM checklist.)*

---

## 1. Local Verification Environment & Results

- **Tested Local OS**: `Windows 10 Pro` (`DisplayVersion = 22H2`, `Build = 19045.6466`, `x64`)
  - *Lifecycle Note:* Windows 10 22H2 standard editions reached Microsoft end of support on **October 14, 2025**. Application compatibility (`MinVersion=10.0.19045`) does not constitute Microsoft security support.
- **Local Toolchain**: `rustc 1.100.0` (`x86_64-pc-windows-gnu`), Node.js `v20+`. Visual Studio Build Tools (`link.exe`) and Inno Setup 7.1.1 x64 (`ISCC.exe`) are not installed locally.

### 1.1 Automated Regression Counts (Observed)
| Suite | Command | Result |
|---|---|---|
| Frontend Build & Tests | `npm ci --prefix ui && npm run build --prefix ui && npm test --prefix ui` | **12 passed, 0 failed** (`3` suites) |
| Rust Workspace Tests | `cargo test --workspace --locked` | **123 passed, 0 failed** (`screenrec-core` `29`, `screenrec-desktop-shell` `30`, `screenrec-audio` `14`, `screenrec-capture` `14`, `screenrec-display` `2`, `screenrec-encoder` `32`, `screenrec-hotkey` `2`) |
| Hardware CLI Suites (Release GUI Exe) | `--test-screenshot`, `--test-webcam`, `--test-av-record 2`, `--test-record 2`, `--inspect-encoder`, `--test-audio-devices` | **All exited 0** (real WGC + Intel Quick Sync H.264 + 48 kHz AAC-LC MP4 finalized & verified) |

### 1.2 Isolated Clean-Profile, Future-Schema & Space-Path ZIP Checks (Observed)
Using `OpenScreenRec-0.2.0-windows-x64-TEST-ONLY-portable.zip` extracted to `%TEMP%\osr-zip space test\` with `USERPROFILE`, `APPDATA`, and `LOCALAPPDATA` isolated to `%TEMP%\osr-clean-env\`:
- Launched GUI executable from a path containing spaces (`ISO_GUI_ALIVE=True`), with no console window and no dependency on the source repository.
- Confirmed `config.json` was **not** written beside `openscreenrec.exe` (`CONFIG_BESIDE_EXE=False`).
- Confirmed persistent log creation at `%LOCALAPPDATA%\OpenScreenRec\logs\openscreenrec.log` (`ISO_LOG_EXISTS=True`).
- Seeded an unknown future configuration (`{"schema_version": 99, "keep": "future-data"}`) and confirmed the file remained byte-for-byte untouched on disk (`FUTURE_CFG_PRESERVED=True`), while the log recorded `[WARN] Config (Detected newer config schema v99; preserving file on disk untouched and using defaults in memory)`.
- Verified live 2-instance GUI launch enforcement (`p1_alive=True`, `p2_exited=True`, `active_count=1`).

### 1.3 Local PE Inspection (`x86_64-pc-windows-gnu` Release Binary)
- File: `target/release/openscreenrec.exe` (`5,869,745` bytes)
- `PE_MACHINE`: `0x8664` (`x64`); `PE_SUBSYSTEM`: `2` (`WINDOWS_GUI`)
- Resources: `RT_ICON` (`6` sizes: `16..256`), `RT_GROUP_ICON` (ID `1`), `RT_VERSION` (`0.2.0` / `OpenScreenRec Project`), `RT_MANIFEST` (`PerMonitorV2 = True`)
- Imports (`24` DLLs): standard Windows OS libraries + `msvcrt.dll`; zero FFmpeg/FFprobe imports.

---

## 2. CI Release Workflow & Pending Clean-VM Gates

[`.github/workflows/release.yml`](../../.github/workflows/release.yml) automates the remaining mandatory production checks on `windows-latest`:

| Gate | Status | Notes |
|---|---|---|
| `x86_64-pc-windows-msvc` + `+crt-static` build & PE check | **Pending CI Run** | Enforced by [`scripts/package-windows.ps1`](../../scripts/package-windows.ps1) (rejects `VCRUNTIME140.dll`, `msvcrt.dll`, and FFmpeg imports). |
| Inno Setup `7.1.1` x64 compilation (`ISCC.exe`) | **Pending CI Run** | Pinned `7.1.1*` check; compiles [`installer/openscreenrec.iss`](../../installer/openscreenrec.iss) into `OpenScreenRec-0.2.0-windows-x64-setup.exe`. |
| Official `OpenScreenRec-0.2.0-windows-x64-portable.zip` & `SHA256SUMS.txt` | **Pending CI Run** | Built from the exact same MSVC staging tree; parity & space-path checks included in workflow. |
| Clean-runner silent install, upgrade & uninstall smoke test | **Pending CI Run** | Verifies per-user install, Start Menu shortcut, Desktop shortcut unchecked, ARP entry, upgrade preservation, and uninstall preservation. |
| Windows 11 x64 clean-VM interactive acceptance | **Pending Manual VM** | Verify fresh install, Edge App Mode, recording/library/editor, upgrade, interactive uninstall cleanup, and missing-Edge / no-browser fallback. |
| Windows 10 22H2 (19045+) clean-VM interactive acceptance | **Pending Manual VM** | Verify compatibility target install, recording, and uninstall preservation. |
| Draft GitHub Release publication (`environment: release`) | **Pending Tag + Approval** | Tag-gated (`v*.*.*`), requires protected `release` environment approval, emits draft release only. |

---

## 3. Known Limitations & Signing Status
- **Unsigned Initial Release**: `OpenScreenRec-0.2.0-windows-x64-setup.exe` and `openscreenrec.exe` are unsigned; Windows SmartScreen will warn on first execution until an Authenticode certificate is provisioned. `SHA256SUMS.txt` verifies file integrity only.
- **Windows N / KN Editions**: Require the Windows Media Feature Pack (`MFStartup` preflight displays actionable user guidance if absent).
- **Hardware Coverage**: Verified on Intel HD Graphics Family + Intel Quick Sync H.264 MFT; not every Intel, NVIDIA, AMD, webcam, or browser configuration has been tested.
