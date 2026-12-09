<#
.SYNOPSIS
    Reproducible Windows x64 staging, Portable ZIP, Inno Setup 7.1.1 x64 installer, and SHA256SUMS builder.
.DESCRIPTION
    Stages openscreenrec.exe, ui/dist, LICENSE, and user README.txt outside the source tree,
    verifies version consistency and PE imports/subsystem/resources, builds the no-installer ZIP
    and Inno Setup 7.1.1 x64 installer, and emits SHA256SUMS.txt.
#>
[CmdletBinding()]
param(
    [string]$Version = "0.2.0",
    [string]$OutputDir = "",
    [string]$ExecutablePath = "",
    [switch]$AllowNonMsvcTestArtifact,
    [string]$IsccPath = "",
    [switch]$SkipInstaller
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

if ([string]::IsNullOrWhiteSpace($Version) -or $Version -notmatch '^\d+\.\d+\.\d+$') {
    throw "Invalid -Version '$Version'. Expected strict numeric MAJOR.MINOR.PATCH (e.g. 0.2.0)."
}

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$RunStamp = "$((Get-Date).ToString('yyyyMMdd-HHmmss'))-$PID"
$DefaultOfficialDir = Join-Path ([System.IO.Path]::GetTempPath()) "openscreenrec-dist-$Version-$RunStamp"
if ([string]::IsNullOrWhiteSpace($OutputDir)) {
    $OutputDir = if ($AllowNonMsvcTestArtifact) {
        Join-Path ([System.IO.Path]::GetTempPath()) "openscreenrec-test-dist-$Version-$RunStamp"
    } else {
        $DefaultOfficialDir
    }
}

function Test-PathIsOrInside {
    param(
        [string]$Candidate,
        [string]$Parent
    )
    $cNorm = [System.IO.Path]::GetFullPath($Candidate).TrimEnd('\', '/')
    $pNorm = [System.IO.Path]::GetFullPath($Parent).TrimEnd('\', '/')
    $sep = [System.IO.Path]::DirectorySeparatorChar
    return $cNorm.Equals($pNorm, [System.StringComparison]::OrdinalIgnoreCase) -or
           $cNorm.StartsWith("$pNorm$sep", [System.StringComparison]::OrdinalIgnoreCase)
}

function Assert-SafePackagingOutputDir {
    param(
        [string]$CandidatePath,
        [string]$RepositoryRoot
    )
    if ([string]::IsNullOrWhiteSpace($CandidatePath)) {
        throw "OutputDir must not be empty."
    }
    $resolved = [System.IO.Path]::GetFullPath($CandidatePath).TrimEnd('\', '/')
    $rawRoot = [System.IO.Path]::GetPathRoot($resolved)
    $rootPart = if ($rawRoot) { $rawRoot.TrimEnd('\', '/') } else { "" }
    if ([string]::IsNullOrWhiteSpace($resolved) -or $resolved -eq $rootPart) {
        throw "Refusing filesystem root as OutputDir: $CandidatePath"
    }

    # Walk every existing path component from drive/UNC root to reject symlinks and junctions
    $rel = $resolved.Substring($rawRoot.Length)
    $cur = $rawRoot
    $deepestExisting = $rawRoot
    $parts = $rel -split '[\\/]' | Where-Object { -not [string]::IsNullOrEmpty($_) }
    foreach ($part in $parts) {
        $cur = Join-Path $cur $part
        if (Test-Path -LiteralPath $cur) {
            $item = Get-Item -LiteralPath $cur -Force -ErrorAction Stop
            if (($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
                throw "Refusing OutputDir containing symbolic link or junction at '$cur': $resolved"
            }
            $deepestExisting = $cur
        } else {
            break
        }
    }

    # Resolve real target of deepest existing ancestor to block indirect reparse traversal
    $realDeepest = & python -c "import os, sys; print(os.path.realpath(sys.argv[1]))" $deepestExisting
    if ($LASTEXITCODE -ne 0 -or [string]::IsNullOrWhiteSpace($realDeepest)) {
        throw "Failed to resolve real path for ancestor '$deepestExisting' of OutputDir: $resolved"
    }
    $realDeepest = $realDeepest.Trim()

    if ((Test-PathIsOrInside -Candidate $resolved -Parent $RepositoryRoot) -or
        (Test-PathIsOrInside -Candidate $realDeepest -Parent $RepositoryRoot)) {
        throw "Refusing OutputDir resolving inside repository root ($RepositoryRoot): $resolved (real ancestor: $realDeepest)"
    }

    # Reject SystemRoot, Program Files (including descendants)
    $protectedTrees = @(
        $env:SystemRoot,
        ${env:ProgramFiles},
        ${env:ProgramFiles(x86)}
    ) | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }
    foreach ($pt in $protectedTrees) {
        if ((Test-PathIsOrInside -Candidate $resolved -Parent $pt) -or
            (Test-PathIsOrInside -Candidate $realDeepest -Parent $pt)) {
            throw "Refusing protected system/program directory or descendant as OutputDir: $resolved"
        }
    }

    # Reject exact user-profile/AppData roots (descendants like AppData\Local\Temp remain allowed)
    $protectedExact = @(
        $env:USERPROFILE,
        $env:APPDATA,
        $env:LOCALAPPDATA
    ) | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }
    foreach ($pe in $protectedExact) {
        $peNorm = [System.IO.Path]::GetFullPath($pe).TrimEnd('\', '/')
        if ($resolved.Equals($peNorm, [System.StringComparison]::OrdinalIgnoreCase)) {
            throw "Refusing protected user-profile root directory as OutputDir: $resolved"
        }
    }

    if (Test-Path -LiteralPath $resolved) {
        $item = Get-Item -LiteralPath $resolved -Force
        if (-not $item.PSIsContainer) {
            throw "OutputDir exists and is a file, not a directory: $resolved"
        }
        $existingEntries = @(Get-ChildItem -LiteralPath $resolved -Force -ErrorAction Stop)
        if ($existingEntries.Count -gt 0) {
            throw "Refusing to overwrite non-empty OutputDir ($($existingEntries.Count) existing item(s)): $resolved. Provide a clean or unique directory."
        }
    }
    return $resolved
}

$OutputDir = Assert-SafePackagingOutputDir -CandidatePath $OutputDir -RepositoryRoot $RepoRoot
if ($AllowNonMsvcTestArtifact -and $OutputDir.Equals([System.IO.Path]::GetFullPath($DefaultOfficialDir).TrimEnd('\', '/'), [System.StringComparison]::OrdinalIgnoreCase)) {
    throw "Refusing to write TEST-ONLY non-MSVC artifacts into official release output directory: $OutputDir"
}

$ExpectedAppId = "{9F2CA7D8-7A19-4964-9673-775455A9D847}"
$ExpectedPublisher = "OpenScreenRec Project"
$RepoUrl = "https://github.com/rahuldadhich1517-sys/openscreenRec"

Write-Host "=== OpenScreenRec Windows Packaging ($Version) ===" -ForegroundColor Cyan
Write-Host "RepoRoot : $RepoRoot"
Write-Host "OutputDir: $OutputDir"

# 1. Version consistency checks across all 9 crates, ui/package.json, and installer/openscreenrec.iss
$CrateTomls = Get-ChildItem -Path (Join-Path $RepoRoot "crates") -Filter "Cargo.toml" -Recurse
if ($CrateTomls.Count -ne 9) {
    throw "Expected 9 crate Cargo.toml files, found $($CrateTomls.Count)."
}
foreach ($toml in $CrateTomls) {
    $content = Get-Content $toml.FullName -Raw
    if ($content -notmatch "(?m)^version\s*=\s*`"$([regex]::Escape($Version))`"") {
        throw "Version mismatch in $($toml.FullName): expected version = `"$Version`"."
    }
}

$UiPkgPath = Join-Path $RepoRoot "ui\package.json"
$UiPkg = Get-Content $UiPkgPath -Raw | ConvertFrom-Json
if ($UiPkg.version -ne $Version) {
    throw "Version mismatch in ui/package.json: expected $Version, found $($UiPkg.version)."
}

$IssPath = Join-Path $RepoRoot "installer\openscreenrec.iss"
if (-not (Test-Path $IssPath)) {
    throw "Missing Inno Setup script: $IssPath"
}
$IssText = Get-Content $IssPath -Raw
if ($IssText -notmatch [regex]::Escape("#define MyAppVersion `"$Version`"")) {
    throw "Version mismatch in ${IssPath}: missing #define MyAppVersion `"$Version`"."
}
if ($IssText -notmatch [regex]::Escape($ExpectedAppId)) {
    throw "Permanent AppId mismatch in ${IssPath}: expected $ExpectedAppId."
}
Write-Host "[OK] Version consistency verified ($Version across 9 crates, ui/package.json, openscreenrec.iss)"

# 2. Verify UI production bundle exists
$UiDistDir = Join-Path $RepoRoot "ui\dist"
$UiIndex = Join-Path $UiDistDir "index.html"
if (-not (Test-Path $UiIndex)) {
    throw "Missing compiled UI bundle at $UiIndex. Run 'npm run build --prefix ui' first."
}
$UiJs = @(Get-ChildItem (Join-Path $UiDistDir "assets") -Filter "index-*.js" -ErrorAction SilentlyContinue)
$UiCss = @(Get-ChildItem (Join-Path $UiDistDir "assets") -Filter "index-*.css" -ErrorAction SilentlyContinue)
if ($UiJs.Count -eq 0 -or $UiCss.Count -eq 0) {
    throw "Missing Vite hashed JS/CSS assets under $UiDistDir\assets."
}

$LicensePath = Join-Path $RepoRoot "LICENSE"
if (-not (Test-Path $LicensePath)) {
    throw "Missing LICENSE at $LicensePath"
}

# 3. Obtain or build production executable
$IsTestArtifact = $false
if ([string]::IsNullOrWhiteSpace($ExecutablePath)) {
    Write-Host "[Build] Building official MSVC static-CRT release binary (x86_64-pc-windows-msvc)..."
    $prevRustFlags = $env:RUSTFLAGS
    $prevEncodedRustFlags = $env:CARGO_ENCODED_RUSTFLAGS
    $env:RUSTFLAGS = "-C target-feature=+crt-static"
    Remove-Item Env:CARGO_ENCODED_RUSTFLAGS -ErrorAction SilentlyContinue
    Write-Host "[Build] Active RUSTFLAGS=$($env:RUSTFLAGS) (CARGO_ENCODED_RUSTFLAGS cleared)"
    try {
        Push-Location $RepoRoot
        & cargo build --release --locked --target x86_64-pc-windows-msvc -p openscreenrec -v
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build --release --locked --target x86_64-pc-windows-msvc failed (exit $LASTEXITCODE)."
        }
    } finally {
        Pop-Location
        $env:RUSTFLAGS = $prevRustFlags
        if ($null -ne $prevEncodedRustFlags) {
            $env:CARGO_ENCODED_RUSTFLAGS = $prevEncodedRustFlags
        } else {
            Remove-Item Env:CARGO_ENCODED_RUSTFLAGS -ErrorAction SilentlyContinue
        }
    }
    $ExecutablePath = Join-Path $RepoRoot "target\x86_64-pc-windows-msvc\release\openscreenrec.exe"
} else {
    $ExecutablePath = (Resolve-Path $ExecutablePath).Path
    if (-not $AllowNonMsvcTestArtifact) {
        throw "Refusing custom -ExecutablePath without -AllowNonMsvcTestArtifact. Official releases must build x86_64-pc-windows-msvc."
    }
    if (-not $SkipInstaller) {
        throw "Refusing official installer packaging with a non-MSVC test artifact. Pass -SkipInstaller with -AllowNonMsvcTestArtifact for local staging/ZIP testing only."
    }
    $IsTestArtifact = $true
    Write-Warning "TEST-ONLY NON-MSVC PACKAGING ARTIFACT: Using supplied executable ($ExecutablePath). NOT an accepted official MSVC +crt-static release."
}

if (-not (Test-Path $ExecutablePath)) {
    throw "Executable not found: $ExecutablePath"
}

# 4. Inspect PE headers, VERSIONINFO, resources, and DLL imports
$verInfo = (Get-Item $ExecutablePath).VersionInfo
if ($verInfo.FileVersion -ne $Version -or $verInfo.ProductVersion -ne $Version) {
    throw "PE VersionInfo mismatch: FileVersion=$($verInfo.FileVersion), ProductVersion=$($verInfo.ProductVersion), expected $Version."
}
if ($verInfo.CompanyName -ne $ExpectedPublisher -or $verInfo.ProductName -ne "OpenScreenRec") {
    throw "PE publisher/product mismatch: CompanyName=$($verInfo.CompanyName), ProductName=$($verInfo.ProductName)."
}

$peCheckPy = @"
import struct, sys, pathlib
p = pathlib.Path(sys.argv[1])
data = p.read_bytes()
pe_off = struct.unpack_from('<I', data, 0x3C)[0]
assert data[pe_off:pe_off+4] == b'PE\x00\x00', 'Invalid PE signature'
machine, num_sec = struct.unpack_from('<HH', data, pe_off + 4)
assert machine == 0x8664, f'Expected x64 (0x8664), got {hex(machine)}'
opt_size = struct.unpack_from('<H', data, pe_off + 20)[0]
opt_off = pe_off + 24
subsystem = struct.unpack_from('<H', data, opt_off + 68)[0]
assert subsystem == 2, f'Expected WINDOWS_GUI (2), got {subsystem}'
dd_off = opt_off + 112
import_rva, _ = struct.unpack_from('<II', data, dd_off + 8)
rsrc_rva, _ = struct.unpack_from('<II', data, dd_off + 16)
delay_rva, delay_size = struct.unpack_from('<II', data, dd_off + 104)
assert rsrc_rva != 0, 'Missing .rsrc directory'
sec_off = opt_off + opt_size
sections = []
for i in range(num_sec):
    s = data[sec_off + i*40 : sec_off + (i+1)*40]
    vsize, vaddr, rsize, rptr = struct.unpack_from('<IIII', s, 8)
    sections.append((vaddr, vsize, rptr, rsize))
def rva_to_off(rva):
    for va, vs, rp, rs in sections:
        if va <= rva < va + max(vs, rs):
            return rp + (rva - va)
    raise ValueError(f'Unmapped RVA {hex(rva)}')
imports = []
if import_rva != 0:
    off = rva_to_off(import_rva)
    while True:
        _, _, _, name_rva, _ = struct.unpack_from('<IIIII', data, off)
        if name_rva == 0:
            break
        noff = rva_to_off(name_rva)
        end = data.index(b'\x00', noff)
        imports.append(data[noff:end].decode('ascii', 'replace'))
        off += 20
delay_imports = []
if delay_rva != 0 and delay_size >= 32:
    doff = rva_to_off(delay_rva)
    while True:
        gr_attrs, name_rva, _, _, _, _, _, _ = struct.unpack_from('<IIIIIIII', data, doff)
        if name_rva == 0:
            break
        if (gr_attrs & 1) != 0:
            noff = rva_to_off(name_rva)
            end = data.index(b'\x00', noff)
            delay_imports.append(data[noff:end].decode('ascii', 'replace'))
        doff += 32
all_lower = [d.lower() for d in (imports + delay_imports)]
bad_ff = [d for d in all_lower if any(k in d for k in ('avcodec','avformat','avutil','swscale','ffmpeg','ffprobe'))]
assert not bad_ff, f'Forbidden FFmpeg/FFprobe imports: {bad_ff}'
is_test_artifact = sys.argv[2] == '1'
crt_imports = [
    d for d in all_lower
    if d == 'msvcrt.dll'
    or d == 'ucrtbase.dll'
    or d.startswith('vcruntime')
    or d.startswith('msvcp')
    or d.startswith('api-ms-win-crt-')
]
if not is_test_artifact:
    assert not crt_imports, f'Expected static CRT (+crt-static), found dynamic CRT imports: {crt_imports}'
print('PE_OK x64 GUI imports=' + str(len(imports)) + ' delay_imports=' + str(len(delay_imports)) + ' crt=' + (','.join(crt_imports) if crt_imports else 'static'))
"@
$testFlag = if ($IsTestArtifact) { "1" } else { "0" }
$peResult = & python -c $peCheckPy $ExecutablePath $testFlag
if ($LASTEXITCODE -ne 0) {
    throw "PE verification failed for $ExecutablePath"
}
Write-Host "[OK] PE verified: $peResult"

# 5. Prepare clean external staging directory inside validated empty/new OutputDir
$StagingRoot = Join-Path $OutputDir "staging\OpenScreenRec"
New-Item -ItemType Directory -Path (Join-Path $StagingRoot "ui\dist\assets") -Force | Out-Null

Copy-Item -Path $ExecutablePath -Destination (Join-Path $StagingRoot "openscreenrec.exe") -Force
Copy-Item -Path $LicensePath -Destination (Join-Path $StagingRoot "LICENSE") -Force
Copy-Item -Path $UiIndex -Destination (Join-Path $StagingRoot "ui\dist\index.html") -Force
Copy-Item -Path (Join-Path $UiDistDir "assets\*") -Destination (Join-Path $StagingRoot "ui\dist\assets") -Recurse -Force

# Generate user-facing README.txt inside staging
$ReadmeContent = @"
OpenScreenRec v$Version (Windows x64)
=====================================

OpenScreenRec is an open-source, local-first screen recorder for Windows
built with Rust, Windows Graphics Capture, Direct3D 11, and Media Foundation.

Project & Support:
  Repository : $RepoUrl
  Issues     : $RepoUrl/issues
  Releases   : $RepoUrl/releases

Supported Systems
-----------------
- Primary Target      : Windows 11 x64
- Compatibility Target: Windows 10 22H2 x64 (Build 19045+)
  Note: Windows 10 22H2 standard editions reached Microsoft end of support
  on October 14, 2025. Application compatibility does not mean Microsoft
  security support.

Installation & Distribution Modes
---------------------------------
1. Installer (OpenScreenRec-$Version-windows-x64-setup.exe):
   Installs per-user by default into %LOCALAPPDATA%\Programs\OpenScreenRec
   with a Start Menu shortcut and an optional Desktop shortcut.
2. No-Installer ZIP (OpenScreenRec-$Version-windows-x64-portable.zip):
   Extract the OpenScreenRec folder anywhere and run openscreenrec.exe.
   Note: This ZIP is a no-installer distribution, not a self-contained
   USB-style portable mode; settings, logs, and recordings still use your
   standard Windows user profile folders listed below.

First Launch & Controls
-----------------------
- Run openscreenrec.exe (no console window will appear).
- Look for the OpenScreenRec icon in the Windows system tray and the
  compact floating edge toolbar on the right edge of your screen.
- Default Hotkeys:
    Alt+S : Start / Stop Recording
    Alt+Q : Pause / Resume Recording
    Alt+D : Action Trigger

Windows Requirements & Browser Behavior
---------------------------------------
- Windows Media Foundation: Required for H.264/AAC recording and trimming.
  If you use Windows 10/11 N or KN editions, install the Windows Media
  Feature Pack via Settings > System > Optional features > Add a feature.
- Microsoft Edge: Settings, Recording Library, and the Video Editor open
  in Microsoft Edge App Mode using a dedicated profile. If Edge is absent,
  OpenScreenRec falls back to your default Windows web browser.

User Data Locations & Uninstall Preservation
--------------------------------------------
- Recordings   : %USERPROFILE%\Videos\OpenScreenRec\ (or your custom folder)
- Screenshots  : <Output Folder>\Screenshots\
- Configuration: %APPDATA%\OpenScreenRec\config.json
- Logs         : %LOCALAPPDATA%\OpenScreenRec\logs\openscreenrec.log
- Edge Profile : %LOCALAPPDATA%\OpenScreenRec\edge-profile\

Uninstalling OpenScreenRec removes only the application files and shortcuts.
Your recordings, screenshots, and custom output folders are NEVER deleted.
Configuration, logs, and Edge profile are preserved by default unless you
explicitly opt in during an interactive uninstall.

Hardware & Compatibility Notes
------------------------------
Hardware-accelerated H.264 encoding depends on your GPU driver's Media
Foundation Transform (MFT) support; software fallback is used when hardware
encoding is unavailable or disabled. Not every Intel, NVIDIA, AMD, webcam,
or browser configuration has been individually tested.

Unsigned Release & SHA-256 Verification
---------------------------------------
Initial v$Version releases are unsigned, so Windows SmartScreen may show
"Windows protected your PC" on first launch ("More info" -> "Run anyway").
Before running downloaded files, verify integrity against SHA256SUMS.txt:

  Get-FileHash -Algorithm SHA256 OpenScreenRec-$Version-windows-x64-setup.exe
  Get-FileHash -Algorithm SHA256 OpenScreenRec-$Version-windows-x64-portable.zip

Note: SHA-256 verifies file integrity against corruption or tampering, but
does not authenticate the publisher identity without Authenticode signing.
"@
Set-Content -Path (Join-Path $StagingRoot "README.txt") -Value $ReadmeContent -Encoding UTF8

# Guard against forbidden artifacts in staging
$Forbidden = Get-ChildItem -Path $StagingRoot -Recurse -File | Where-Object {
    $_.Extension -in @(".pdb", ".mp4", ".png", ".iss", ".ps1") -or
    $_.Name -match "ffmpeg|ffprobe|node_modules|Cargo\.toml|Cargo\.lock"
}
if ($Forbidden) {
    throw "Forbidden artifact(s) found in staging: $($Forbidden.FullName -join ', ')"
}
Write-Host "[OK] Clean staging tree created at $StagingRoot"

# 6. Build No-Installer Portable ZIP from exact staging tree
$ZipName = if ($IsTestArtifact) {
    "OpenScreenRec-$Version-windows-x64-TEST-ONLY-portable.zip"
} else {
    "OpenScreenRec-$Version-windows-x64-portable.zip"
}
$ZipPath = Join-Path $OutputDir $ZipName
Compress-Archive -Path $StagingRoot -DestinationPath $ZipPath -CompressionLevel Optimal -Force
Write-Host "[OK] Created ZIP: $ZipPath"

# 7. Compile Inno Setup 7.1.1 x64 Installer
$SetupName = "OpenScreenRec-$Version-windows-x64-setup.exe"
$SetupPath = Join-Path $OutputDir $SetupName
$BuiltInstaller = $false

if (-not $SkipInstaller) {
    if ([string]::IsNullOrWhiteSpace($IsccPath)) {
        $candidates = @(
            "C:\Program Files (x86)\Inno Setup 7\ISCC.exe",
            "C:\Program Files\Inno Setup 7\ISCC.exe"
        )
        foreach ($c in $candidates) {
            if (Test-Path $c) { $IsccPath = $c; break }
        }
        if ([string]::IsNullOrWhiteSpace($IsccPath)) {
            $cmd = Get-Command iscc -ErrorAction SilentlyContinue
            if ($cmd) { $IsccPath = $cmd.Source }
        }
    }

    if ([string]::IsNullOrWhiteSpace($IsccPath) -or -not (Test-Path $IsccPath)) {
        throw "Pinned Inno Setup 7.1.1 x64 compiler (ISCC.exe) not found. Install Inno Setup 7.1.1 or pass -SkipInstaller for ZIP-only staging verification."
    }

    $null = & $IsccPath --preprocess $IssPath 2>&1
    if ($LASTEXITCODE -ne 0) {
        throw "Inno Setup compiler version preflight failed at $IsccPath (expected exact ISPP VER 7.1.1.0)."
    }

    Write-Host "[InnoSetup] Compiling $IssPath with verified ISCC 7.1.1.0..."
    & $IsccPath "/DMySourceDir=$StagingRoot" "/DMyAppVersion=$Version" "/O$OutputDir" $IssPath
    if ($LASTEXITCODE -ne 0) {
        throw "ISCC.exe failed with exit code $LASTEXITCODE."
    }
    if (-not (Test-Path $SetupPath) -or (Get-Item $SetupPath).Length -le 0) {
        throw "Expected installer output missing or empty: $SetupPath"
    }
    $BuiltInstaller = $true
    Write-Host "[OK] Created installer: $SetupPath"
} else {
    Write-Warning "Skipping Inno Setup compilation (-SkipInstaller specified); SHA256SUMS.txt will include only the ZIP."
}

# 8. Generate SHA256SUMS.txt only for official MSVC release artifacts (never for GNU/non-MSVC test binaries)
if ($IsTestArtifact) {
    Write-Warning "TEST-ONLY mode: Skipping official SHA256SUMS.txt generation for non-MSVC test binary."
} else {
    if (-not $BuiltInstaller) {
        throw "Refusing to generate official SHA256SUMS.txt without the compiled Inno Setup installer."
    }
    $hSetup = (Get-FileHash -Algorithm SHA256 -Path $SetupPath).Hash.ToLowerInvariant()
    $hZip = (Get-FileHash -Algorithm SHA256 -Path $ZipPath).Hash.ToLowerInvariant()
    $SumLines = @(
        "$hSetup  $SetupName",
        "$hZip  $ZipName"
    )
    $SumsPath = Join-Path $OutputDir "SHA256SUMS.txt"
    Set-Content -Path $SumsPath -Value ($SumLines -join "`r`n") -Encoding ASCII
    Write-Host "[OK] Generated $SumsPath"
    Get-Content $SumsPath
}
