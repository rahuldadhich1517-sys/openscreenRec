# OpenScreenRec Desktop — Phase 2E: Official MSVC Build & Windows Installer Validation Report

**Date:** 2026-12-09  
**Phase:** Desktop Phase 2E (Official MSVC Build & Windows Installer Validation)  
**Repository:** `rahuldadhich1517-sys/openscreenRec`  
**Version:** `0.2.0` (unchanged)  
**Git Branch / Base Commit:** `main` @ `612c2e4` + uncommitted Phase 2/2C/2E files

---

## 1. Executive Summary

Phase 2E audited the local Windows environment and the official Windows x64 release packaging pipeline (`scripts/package-windows.ps1`, `installer/openscreenrec.iss`, `.github/workflows/release.yml`) for OpenScreenRec `v0.2.0`.

- **Local Official MSVC Build & Inno Setup `7.1.1` Installer:** **BLOCKED** — Visual Studio C++ Build Tools (`link.exe`, `cl.exe`, Windows SDK) and Inno Setup `7.1.1` (`ISCC.exe`) are not installed on this machine. Per Phase 2E rules, GNU compilation was **not** substituted for official release artifacts, and no system-wide tools were installed.
- **Safe CI Validation Workflow Created:** Added a manual-only, non-publishing GitHub Actions workflow at [.github/workflows/package-validation.yml](file:///d:/Projects/Personal%20Projects/openscreenRec/.github/workflows/package-validation.yml) (`workflow_dispatch`, `contents: read`, no tag trigger, no `softprops/action-gh-release`) ready for review and push.
- **Version Consistency & Automated Regression:** **PASS** across all 9 crates, `ui/package.json`, and `installer/openscreenrec.iss` (`0.2.0`), with `131/131` Rust tests and `13/13` UI tests passing.

---

## 2. Git Branch and Commit

- **Branch:** `main`
- **HEAD Commit:** `612c2e4` (`Pin Inno Setup 7.1.1 verification`)
- **Working Tree:** Includes uncommitted Phase 2/2C fixes, `docs/qa/*`, and new `.github/workflows/package-validation.yml` (nothing committed or pushed).

---

## 3. Local Environment Audit

| Check | Observed Result | Status |
| :--- | :--- | :--- |
| **OS** | Windows 10 Pro (`10.0.19045`, Build `19045`, x64) | Available |
| **Rustup Default / Toolchains** | `stable-x86_64-pc-windows-gnu` (active); `stable-x86_64-pc-windows-msvc` (installed) | **PARTIAL** |
| **Active Rust Target** | `x86_64-pc-windows-gnu` (`rustc 1.100.0`) | GNU active |
| **`where.exe link` / `where.exe cl`** | Not found (`INFO: Could not find files...`) | **MISSING** |
| **Visual Studio / Windows SDK** | `vswhere.exe` not found; `Windows Kits\10\Include` not found | **MISSING** |
| **`where.exe ISCC`** | Not found (neither `Program Files (x86)\Inno Setup 7` nor `PATH`) | **MISSING** |
| **`.cargo/config.toml`** | Does not exist (`False`) | Checked |
| **Node.js / npm** | `Node v26.13.1`, `npm 11.20.0` | Available |
| **Disk Space** | `C:` `17.53 GB` free; `D:` `73.08 GB` free | Sufficient |

---

## 4. Release Workflow Review (`.github/workflows/release.yml`, `scripts/package-windows.ps1`, `installer/openscreenrec.iss`)

1. **MSVC Configuration:** `release.yml` uses `dtolnay/rust-toolchain@stable` (`targets: x86_64-pc-windows-msvc`) on `windows-latest` (preinstalled VS C++ Build Tools + Windows SDK).
2. **`+crt-static`:** Enabled in `scripts/package-windows.ps1:95` (`$env:RUSTFLAGS = "-C target-feature=+crt-static"`), and verified by PE import inspection (`bad_crt` check rejects `vcruntime*`, `msvcp*`, `msvcrt.dll`).
3. **Inno Setup `7.1.1`:** `release.yml:100-156` downloads `innosetup-7.1.1-x64.exe`, verifies exact SHA-256 (`8a5a6711c3766a6e5fb74f280ba0e3551e719ce94538d901fdbd1f8f9920b3f0`) and Authenticode signature (`Valid`, `Pyrsys B.V.`), installs portably (`/PORTABLE=1`), and runs `ISCC.exe --preprocess installer/openscreenrec.iss` (which enforces `#if VER != EncodeVer(7, 1, 1, 0)`).
4. **Signing Status:** Unsigned (`NotSigned` — `installer/openscreenrec.iss:7`).
5. **Publishing Path:** `publish-draft-release` in `release.yml` triggers only on `refs/tags/v*` (`contents: write`, `softprops/action-gh-release@v2`).
6. **Non-Publishing Validation Workflow:** Created [.github/workflows/package-validation.yml](file:///d:/Projects/Personal%20Projects/openscreenRec/.github/workflows/package-validation.yml) (`workflow_dispatch` only, `contents: read`, no release creation/publishing, uploads temporary 7-day artifacts via `actions/upload-artifact@v4`).

---

## 5. MSVC Toolchain Verification

- **Status:** **BLOCKED** locally (`link.exe` and `cl.exe` missing).
- **Exact Reproducible Blocker (from Phase 2B `msvc-build-attempt.log`):**
  `rustup run stable-x86_64-pc-windows-msvc cargo build --release --locked --target x86_64-pc-windows-msvc -p openscreenrec` fails with `error: linker 'link.exe' not found`.

---

## 6. Static CRT Verification

- **Local Official MSVC `+crt-static`:** **BLOCKED** (requires MSVC `link.exe`).
- **Local Test-Only GNU Build (Phase 2B):** Used dynamic `msvcrt.dll` (`PE_OK x64 GUI imports=24 crt=msvcrt.dll`) and is **not** an official release artifact.

---

## 7. Official MSVC Build Results

- **Local Official MSVC Build:** **BLOCKED** (missing VS C++ Build Tools + Windows SDK).
- **GitHub Actions Official MSVC Build:** **NOT TESTED** (`.github/workflows/package-validation.yml` created locally, not pushed/triggered per safety rules).

---

## 8. Inno Setup `7.1.1` Verification

- **Status:** **BLOCKED** locally (`ISCC.exe` not installed).
- **Script Verification (`installer/openscreenrec.iss`):** Source-inspected; enforces `#if VER != EncodeVer(7, 1, 1, 0)`, `x64compatible`, `MinVersion=10.0.19045`, per-user `{localappdata}\Programs\OpenScreenRec`, `PrivilegesRequired=lowest`, and user-data preservation on uninstall.

---

## 9. Portable ZIP Verification

- **Official MSVC Portable ZIP (`OpenScreenRec-0.2.0-windows-x64-portable.zip`):** **BLOCKED** locally.
- **Test-Only GNU Portable ZIP (`OpenScreenRec-0.2.0-windows-x64-TEST-ONLY-portable.zip`):** **PASS** in Phase 2B (`1,918,735 bytes`, `PE_OK x64 GUI`, path-with-spaces launch, single-instance, `app_version=0.2.0`, uses `%APPDATA%` / `%LOCALAPPDATA%`).

---

## 10. Installer Verification

- **Official Setup EXE (`OpenScreenRec-0.2.0-windows-x64-setup.exe`):** **BLOCKED** locally (no MSVC binary, no `ISCC.exe`). Digital signing status in configuration: `NotSigned`.

---

## 11. Installation and Uninstallation Test Results

- **Local Isolated Install/Uninstall:** **BLOCKED / NOT TESTED** (no official `setup.exe` built locally; existing installed OpenScreenRec: none).

---

## 12. PE Architecture and Dependency Checks

- **Official MSVC Binary:** **BLOCKED** locally.
- **Script Enforcement (`scripts/package-windows.ps1:132-182`):** Verifies x64 (`0x8664`), `WINDOWS_GUI` (`2`), `.rsrc` presence, `VERSIONINFO` (`0.2.0`), zero FFmpeg/FFprobe imports, and static CRT (`+crt-static`).

---

## 13. Version Consistency

**PASS** — All 11 manifests/scripts report `0.2.0`:
- `crates/app`, `audio`, `capture`, `core`, `desktop-shell`, `display`, `encoder`, `hotkey`, `region-selector` `Cargo.toml`: `0.2.0`
- `ui/package.json`: `0.2.0`
- `installer/openscreenrec.iss` (`MyAppVersion`): `0.2.0`

---

## 14. SHA256 Manifest

- **Official `SHA256SUMS.txt`:** **BLOCKED** locally (`package-windows.ps1` refuses to emit official `SHA256SUMS.txt` without both the MSVC `+crt-static` binary and compiled Inno Setup installer).

---

## 15. Automated Regression Results

| Suite | Result | Details |
| :--- | :--- | :--- |
| `cargo check --workspace --locked` | **PASS** | 0 errors, 0 warnings |
| `cargo test --workspace --locked` | **PASS** | **131 passed, 0 failed, 0 ignored** |
| `ui`: `npm run build` | **PASS** | `tsc && vite build` (`4.16s`) |
| `ui`: `npm test` | **PASS** | **13 passed, 0 failed** |

---

## 16. CI Results, FFmpeg Test Dependency Fix & Artifact References

- **Local Validation Workflow Created:** [.github/workflows/package-validation.yml](file:///d:/Projects/Personal%20Projects/openscreenRec/.github/workflows/package-validation.yml) (not yet committed/pushed; requires user review & push to run on `windows-latest`).
- **Root Cause of Initial CI Test Failure:**
  - `cargo test --workspace --locked --target x86_64-pc-windows-msvc` failed `11` tests in `crates/encoder/tests/mf_trimmer_test.rs` (`6` passed, `11` failed) at `run_ffmpeg_test_tool` (`mf_trimmer_test.rs:755`: `dev/test-only ffmpeg must be available on PATH: program not found`).
  - Inspected `mf_trimmer_test.rs`: tests invoke `ffmpeg` (`-f lavfi`, `color=`, `testsrc2=`, `sine=`, `-filter_complex`, `-c:v libx264`, `-c:a aac`, `-f s16le`, `-f rawvideo`, `-f null -`, `-use_editlist 0`, `-itsoffset`, `-output_ts_offset`) and `ffprobe` (`-show_entries`, `-show_packets`, `-of compact`/`default`).
- **Temporary CI-Only FFmpeg Setup Added:**
  - **Version:** FFmpeg `9.0.2` (`essentials_build`)
  - **Source URL:** `https://www.gyan.dev/ffmpeg/builds/packages/ffmpeg-9.0.2-essentials_build.zip`
  - **Verified SHA-256 (checked against Gyan `.sha256`):** `60f467265b1e312373dbcd92200c2618a74850f98d3d078e94296bb3fa2047ba`
  - **Isolation & Cleanup:** Downloaded into `$env:RUNNER_TEMP`, SHA-256 verified before extraction, extracted into a unique temp directory, checked for exactly one `ffmpeg.exe` + `ffprobe.exe` (both verified as Windows x64 `0x8664` PE), prepended to `$env:PATH` **only inside the test step** (never `GITHUB_PATH` or machine-wide), and removed in `finally`.
- **Proof FFmpeg Remains Outside Shipped Packages:**
  - `scripts/package-windows.ps1` copies only `openscreenrec.exe`, `LICENSE`, `README.txt`, and `ui/dist`, throws on any `ffmpeg|ffprobe` match in `$StagingRoot`, and rejects any FFmpeg/FFprobe DLL in both normal and delay-loaded PE import tables.
  - `package-validation.yml` additionally asserts zero `ffmpeg|ffprobe` entries in the generated Portable ZIP and installed directory.
- **Local vs CI Status:** Local `cargo test --workspace --locked` (GNU) passes `131/131` (including `17/17` in `mf_trimmer_test.rs`); local `--target x86_64-pc-windows-msvc` remains **BLOCKED** (`link.exe` missing); CI re-run of `package-validation.yml` is pending push & `workflow_dispatch`.

---

## 17. Remaining Blocked / Untested Items

- Local official `x86_64-pc-windows-msvc` `+crt-static` build (**BLOCKED**: needs Visual Studio Build Tools with C++ & Windows SDK)
- Local Inno Setup `7.1.1` compilation & isolated install/uninstall (**BLOCKED**: needs Inno Setup `7.1.1`)
- Windows 11 x64, USB microphone, Bluetooth audio, Multi-monitor / Mixed-DPI, 30-min recording (**NOT TESTED**)

---

## 18. Release-Readiness Decision

**BLOCKED ON OFFICIAL MSVC + INNO SETUP `7.1.1` PACKAGING EXECUTION**  
Core engine stability and automated regressions (`131` Rust + `13` UI tests) pass, and packaging scripts are verified. To complete official `v0.2.0` packaging validation without publishing a release:
1. Review and push `.github/workflows/package-validation.yml` (or install VS Build Tools + Inno Setup `7.1.1` locally),
2. Run `Package Validation (Windows x64 MSVC)` via `workflow_dispatch`, and
3. Download and smoke-test the generated `OpenScreenRec-0.2.0-windows-x64-setup.exe` and `OpenScreenRec-0.2.0-windows-x64-portable.zip` + `SHA256SUMS.txt` on Windows 10/11.
