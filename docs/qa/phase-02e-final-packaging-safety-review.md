# OpenScreenRec Phase 2E — Final Packaging Safety Review

**Date:** 2026-12-09  
**Files Reviewed & Updated:**
- [.github/workflows/package-validation.yml](file:///d:/Projects/Personal%20Projects/openscreenRec/.github/workflows/package-validation.yml)
- [scripts/package-windows.ps1](file:///d:/Projects/Personal%20Projects/openscreenRec/scripts/package-windows.ps1)

**Unchanged:** `installer/openscreenrec.iss` (`0.2.0`, permanent `AppId`, Inno Setup `7.1.1.0` guard), UI, and Rust application source.

---

## 1. Exact Changes Made

### A. `scripts/package-windows.ps1`
1. **Strict Script-Level Version Validation:**
   - Added immediate validation at script entry before constructing any output paths: rejects empty, non-numeric, `v`-prefixed, or path-like `-Version` values (`^\d+\.\d+\.\d+$` required; `0.2.0` preserved).
2. **Windows Path & Reparse-Point Protection (`Assert-SafePackagingOutputDir` & `Test-PathIsOrInside`):**
   - Walks every existing path component from the drive/UNC root and rejects any component with `FileAttributes::ReparsePoint` (blocking both symbolic links and NTFS junctions).
   - Resolves the real path of the deepest existing ancestor via `os.path.realpath` (`GetFinalPathNameByHandleW`) and rejects any path resolving inside `$RepoRoot`, `$env:SystemRoot`, `ProgramFiles`, or `ProgramFiles(x86)` (including all descendants).
   - Rejects filesystem roots, exact `USERPROFILE`/`APPDATA`/`LOCALAPPDATA` roots (while preserving `%TEMP%` and GitHub `RUNNER_TEMP`), existing files, and existing non-empty directories without deleting any files.
3. **Stronger Static CRT & Build Flag Validation:**
   - Clears `CARGO_ENCODED_RUSTFLAGS` during the official MSVC build (restoring it in `finally`) so it cannot override `RUSTFLAGS="-C target-feature=+crt-static"`, and invokes `cargo build ... -v` to log actual compiler invocations.
   - Extended the Python PE verifier to inspect **both** the normal Import Directory (`DataDirectory[1]`) and the Delay-Import Descriptor (`DataDirectory[13]`) for FFmpeg/FFprobe and dynamic CRT DLLs (`msvcrt.dll`, `ucrtbase.dll`, `vcruntime*`, `msvcp*`, `api-ms-win-crt-*`), while preserving ordinary Windows system DLLs.

### B. `.github/workflows/package-validation.yml`
1. **Non-Interactive Inno Setup Portable Install:**
   - Added `"/SP-"` alongside `"/VERYSILENT"`, `"/SUPPRESSMSGBOXES"`, `"/NORESTART"`, `"/PORTABLE=1"`, and `"/DIR=..."` while retaining exact Inno Setup `7.1.1`, SHA-256 (`8a5a6711c3766a6e5fb74f280ba0e3551e719ce94538d901fdbd1f8f9920b3f0`), and Authenticode (`Pyrsys B.V.`) verification.

---

## 2. Verification Results

| Test / Check | Result | Observed Evidence |
| :--- | :--- | :--- |
| PowerShell AST Parse (`package-windows.ps1`) | **PASS** | `AST Parse Errors: 0` |
| YAML Validation (`package-validation.yml`) | **PASS** | `yaml.safe_load` succeeded (`YAML_OK`) |
| Strict Version Validation (`""`, `"0.2"`, `"v0.2.0"`, `"0.2.0/../bad"`) | **PASS** | All 4 rejected before path construction |
| Ordinary Repo Path (`.\docs`) & Repo Root (`.`) | **PASS** | Both rejected cleanly |
| System Directory Descendant (`C:\Windows\Temp\osr_test`) | **PASS** | Rejected cleanly |
| Non-Empty Directory (`keep.txt` sentinel) | **PASS** | Rejected cleanly; `keep.txt` preserved |
| Junction Pointing into Repo (`mklink /J`) | **PASS** | Rejected at reparse-point component (`osr_junc_to_repo`) |
| Symlink Pointing into Repo (`New-Item SymbolicLink`) | **NOT TESTED** | Unprivileged Windows account lacks `SeCreateSymbolicLinkPrivilege` (same `FileAttributes::ReparsePoint` + `os.path.realpath` guard handles both symlinks and junctions) |
| Unique Temp OutputDir Smoke Test (`-AllowNonMsvcTestArtifact -SkipInstaller`) | **PASS** | `PE_OK x64 GUI imports=24 delay_imports=0 crt=msvcrt.dll`, ZIP built, temp dir cleaned |
| `installer/openscreenrec.iss` Unchanged | **PASS** | `git diff installer/openscreenrec.iss` empty |

---

## 3. Remaining Limitations

- **Unprivileged Symlink Creation:** Direct `SymbolicLink` creation could not be exercised without Administrator/Developer Mode privileges; NTFS junction testing verified the identical `ReparsePoint` + `os.path.realpath` code path.
- **Remote CI & Official MSVC Execution:** `.github/workflows/package-validation.yml` has not been pushed or executed on `windows-latest` yet (awaiting review/push).
