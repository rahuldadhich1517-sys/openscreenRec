# OpenScreenRec — Phase 2E Workflow Review Corrections Report

**Date:** 2026-12-09  
**Files Reviewed:**
- [.github/workflows/package-validation.yml](file:///d:/Projects/Personal%20Projects/openscreenRec/.github/workflows/package-validation.yml)
- [scripts/package-windows.ps1](file:///d:/Projects/Personal%20Projects/openscreenRec/scripts/package-windows.ps1)
- [installer/openscreenrec.iss](file:///d:/Projects/Personal%20Projects/openscreenRec/installer/openscreenrec.iss) *(preserved unchanged)*

---

## 1. Exact Changes Made

### A. `scripts/package-windows.ps1`
1. **Protected Output Directories (`Assert-SafePackagingOutputDir`):**
   - Removed the destructive `Remove-Item -Path $OutputDir -Recurse -Force` block.
   - Default `$OutputDir` (when omitted) now uses a unique timestamp+PID temp path (`openscreenrec-dist-$Version-$RunStamp` or `openscreenrec-test-dist-$Version-$RunStamp`).
   - Rejects empty paths, filesystem roots (`C:\`, etc.), the repository root or any subdirectory inside the repository, and protected Windows system/user-profile roots (`SystemRoot`, `USERPROFILE`, `APPDATA`, `LOCALAPPDATA`, `ProgramFiles`, `ProgramFiles(x86)`).
   - Rejects existing files or existing **non-empty** directories rather than deleting existing files.
   - Compatible with both Windows PowerShell 5.1 and PowerShell 7 (`pwsh`).
2. **Strengthened Static CRT & Build Flag Verification:**
   - Logs active `RUSTFLAGS` (`-C target-feature=+crt-static`) during the official MSVC build.
   - Extended the PE import table check to detect `msvcrt.dll`, `ucrtbase.dll`, `vcruntime*`, `msvcp*`, and `api-ms-win-crt-*` without misclassifying standard Windows system DLLs (`kernel32.dll`, `d3d11.dll`, `mfplat.dll`, etc.).
   - Official MSVC builds fail if any dynamic CRT import is present; GNU test-only artifacts remain clearly separated and cannot produce official `SHA256SUMS.txt` or installers.

### B. `.github/workflows/package-validation.yml`
1. **Safe Input Handling:**
   - Removed direct `${{ inputs.version }}` interpolation from PowerShell `run:` blocks; passed via `env: INPUT_VERSION: ${{ inputs.version }}` and validated against `^\d+\.\d+\.\d+$`.
   - Passed validated `PKG_VERSION: ${{ steps.ver.outputs.version }}` and `ISCC_EXE: ${{ steps.inno.outputs.iscc_path }}` via `env:`.
2. **Explicit Step Output for Artifact Upload:**
   - Replaced `GITHUB_ENV` `DIST_DIR` with named step output `steps.pkg.outputs.dist_dir` in `actions/upload-artifact` (`retention-days: 7`).
3. **Strengthened Installer & Uninstaller Validation:**
   - Captures and checks exit codes for both silent installer (`$installProc.ExitCode`) and uninstaller (`$uninstProc.ExitCode`).
   - Executes installed `openscreenrec.exe --version` and verifies exact match `OpenScreenRec $v`.
   - Creates temporary user-data sentinel files in `%APPDATA%\OpenScreenRec` and `%USERPROFILE%\Videos\OpenScreenRec` (only if not pre-existing), verifies they survive silent uninstall, and cleans up only the workflow-created sentinels in a `finally` block.
   - Verifies removal of `openscreenrec.exe`, Start Menu shortcut, and ARP uninstall registry entry.
4. **Workflow Security & Action SHA Pinning:**
   - `workflow_dispatch` only, `permissions: contents: read`, no tag trigger, no `softprops/action-gh-release`, `persist-credentials: false` on checkout.
   - Pinned all actions to verified commit SHAs queried via `git ls-remote`:
     - `actions/checkout@11d5960a326750d5838078e36cf38b85af677262` (`v4`)
     - `dtolnay/rust-toolchain@39008827e6b4319a349e9a42dfc90579dd25f1ca` (`stable`)
     - `actions/setup-node@49933ea5288caeca8642d1e84afbd3f7d6820020` (`v4`)
     - `actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02` (`v4`)

### C. `installer/openscreenrec.iss`
- Verified unchanged (`git diff installer/openscreenrec.iss` is empty): preserves `0.2.0`, permanent `AppId`, `#if VER != EncodeVer(7, 1, 1, 0)`, per-user `{localappdata}\Programs\OpenScreenRec`, and user-data preservation on uninstall.

---

## 2. Verification Results

| Check | Result | Details |
| :--- | :--- | :--- |
| PowerShell AST Parse (`scripts/package-windows.ps1`) | **PASS** | `0` parse errors (Windows PowerShell 5.1 compatible) |
| Inside-repo `OutputDir` guard (`-OutputDir .\docs`) | **PASS** | Rejected cleanly before touching files |
| Non-empty `OutputDir` guard (`keep.txt` sentinel) | **PASS** | Rejected cleanly; `keep.txt` preserved |
| Unique temp `OutputDir` + `-AllowNonMsvcTestArtifact -SkipInstaller` | **PASS** | `PE_OK x64 GUI imports=24 crt=msvcrt.dll`, ZIP created, temp dir cleaned |
| YAML Validation (`.github/workflows/package-validation.yml`) | **PASS** | `yaml.safe_load` succeeded (`YAML_OK`) |
| `installer/openscreenrec.iss` preservation | **PASS** | `git diff` empty; Inno Setup `7.1.1.0` guard intact |
| Remote CI execution of `package-validation.yml` | **NOT TESTED** | Not committed or pushed per safety rules |

---

## 3. Remaining Risks

- **Remote CI Execution Pending:** `.github/workflows/package-validation.yml` has not been pushed or executed on `windows-latest` yet.
- **Unmodified Production `release.yml`:** `.github/workflows/release.yml` was left untouched per scope; any future alignment (e.g., SHA pinning or `package-windows.ps1` updates) will automatically apply when `release.yml` invokes `scripts/package-windows.ps1`.
