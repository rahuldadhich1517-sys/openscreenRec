# OpenScreenRec v0.3.0 Release Notes (Draft)

> **Target Version**: `0.3.0`  
> **Status**: Preparation / Pre-tag Checklist (v0.2.0 remains untouched)

## Highlights

### Redesigned Native Floating Toolbar
- Replaced the legacy toolbar layout with a sleek, vertical, draggable Win32 layered pill (`OpenScreenRec_FloatingToolbar`) featuring a top drag handle and clean hover tooltips.
- Added independent **Webcam ON/OFF** (toggles webcam capture during active recording) and **Show Webcam Overlay ON/OFF** (toggles local desktop PiP preview without disabling capture).
- Fixed live elapsed recording timer formatting (`MM:SS` under 1 hour, `HH:MM` at 1 hour and above).
- Added a draggable, capture-excluded (`WDA_EXCLUDEFROMCAPTURE`) desktop webcam preview overlay (`OpenScreenRec_WebcamOverlay`).

### Full-Page Settings Redesign & Theme Support
- Replaced the legacy Settings modal with a full-page sidebar-driven Settings view (`SettingsPage.tsx`) organized into **CAPTURE** and **SYSTEM** sections.
- Added `Ctrl+K` settings search, live MB/min bitrate estimator, dirty-state confirmation on navigation/Escape, and **Restore defaults**.
- Added a black-and-white **Light / Dark** theme toggle (Light default) shared across Settings and Library, with fixed top navigation across both views.

### Library Enhancements & Visual Polish
- Added **Select** mode in the Library navigation bar with multi-select checkboxes and bulk delete for both recordings and screenshots.
- Fixed scrollable content containers below the top navigation/search bar and improved hover/icon contrast in both light and dark themes.
- Integrated target-lock corner-bracket hover highlights (`Crosshair.tsx`) on interactive controls.

### Packaging & Cleanup
- Ensured `#![windows_subsystem = "windows"]` across builds so no console window opens on launch.
- Fixed `pip_compositor_test.rs` `WebcamConfig` struct literals for `show_overlay`.
- Replaced hardcoded developer paths in UI defaults, tests, and helper scripts with portable paths.

## Installation & Checksum Verification

1. Download from the GitHub Releases page:
   - `OpenScreenRec-0.3.0-windows-x64-setup.exe` (Windows x64 Installer)
   - `OpenScreenRec-0.3.0-windows-x64-portable.zip` (Portable ZIP)
   - `SHA256SUMS.txt`
2. Verify SHA-256 before running:
   ```powershell
   Get-FileHash .\OpenScreenRec-0.3.0-windows-x64-setup.exe -Algorithm SHA256
   ```
3. Run the installer (per-user under `%LOCALAPPDATA%\Programs\OpenScreenRec`) or extract the portable archive.

## Pre-Tag Release Checklist (When Approved)
1. Bump version from `0.2.0` to `0.3.0` across all 9 `crates/*/Cargo.toml`, `ui/package.json`, `ui/package-lock.json`, and `installer/openscreenrec.iss`.
2. Run `scripts/package-windows.ps1 -Version 0.3.0` on an MSVC + Inno Setup 7.1.1 environment (or trigger `.github/workflows/release.yml` via `v0.3.0` tag).
3. Verify `SHA256SUMS.txt` and draft release assets before publishing.
