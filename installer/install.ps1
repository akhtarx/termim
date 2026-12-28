# Termim Windows Installer (PowerShell)
# Usage: iex (iwr -useb https://raw.githubusercontent.com/akhtarx/termim/main/installer/install.ps1)
#
# Principles:
# 1. Prefer prebuilt binaries.
# 2. Build from source only if -Build flag is passed.
# 3. Idempotent profile configuration.

param(
    [switch]$Build,
    [string]$Version = "latest",
    [switch]$Quiet,
    [switch]$Force,
    [switch]$NoFzf
)

if ($Quiet) { $ProgressPreference = 'SilentlyContinue' }

$ErrorActionPreference = "Stop"

# --- Configuration ---
$termimDir = Join-Path $HOME ".termim"
$binDir = Join-Path $termimDir "bin"
$shellDir = Join-Path $termimDir "shell"
$repo = "akhtarx/termim"

Write-Host "`n=== Termim: Directory & Context-Aware History Installer ===" -ForegroundColor Cyan

# 1. Prerequisites
Write-Host "[info] Verifying environment..."
if (-not (Test-Path $binDir)) { New-Item -ItemType Directory -Path $binDir -Force | Out-Null }
if (-not (Test-Path $shellDir)) { New-Item -ItemType Directory -Path $shellDir -Force | Out-Null }
if (-not (Test-Path (Join-Path $termimDir "projects"))) { New-Item -ItemType Directory -Path (Join-Path $termimDir "projects") -Force | Out-Null }
if (-not (Test-Path (Join-Path $termimDir "registry.txt"))) { New-Item -ItemType File -Path (Join-Path $termimDir "registry.txt") -Force | Out-Null }

# 2. Acquire Binary
$targetExe = Join-Path $binDir "termim.exe"

if ($Build) {
    Write-Host "[info] Building from source as requested..." -ForegroundColor Gray
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        Write-Host "[error] Cargo/Rust not found. Install Rust or run without -Build." -ForegroundColor Red
        return
    }
    
    $buildDir = ""
    $originalPath = (Get-Location).Path
    if (-not (Test-Path "Cargo.toml")) {
        Write-Host "[info] Source code not found locally. Downloading from main branch..." -ForegroundColor Gray
        $buildDir = Join-Path $env:TEMP ("termim_build_" + [Guid]::NewGuid().ToString().Substring(0,8))
        New-Item -ItemType Directory -Path $buildDir -Force | Out-Null
        $zipPath = Join-Path $buildDir "main.zip"
        Invoke-WebRequest -Uri "https://github.com/$repo/archive/refs/heads/main.zip" -OutFile $zipPath -UseBasicParsing
        Expand-Archive -Path $zipPath -DestinationPath $buildDir -Force
        Set-Location (Join-Path $buildDir "termim-main")
    }

    cargo build --release
    $buildResult = $LASTEXITCODE

    if ($buildResult -eq 0) {
        Copy-Item "target\release\termim.exe" $targetExe -Force
        Write-Host "[success] Built and installed to $targetExe" -ForegroundColor Green
    } else {
        Write-Host "[error] Build failed." -ForegroundColor Red
    }

    if ($buildDir -ne "") {
        Set-Location $originalPath
        Remove-Item -Path $buildDir -Recurse -Force -ErrorAction SilentlyContinue
    }
    
    if ($buildResult -ne 0) {
        return
    }
} else {
    # Automatic download
    $arch = $env:PROCESSOR_ARCHITECTURE.ToLower()
    if ($arch -eq "amd64" -or $arch -eq "x86_64") {
        $t_arch = "x86_64"
    } elseif ($arch -eq "arm64" -or $arch -eq "aarch64") {
        $t_arch = "aarch64"
    } else {
        Write-Host "[error] Unsupported architecture: $arch. Please use -Build." -ForegroundColor Red
        return
    }

    $fileName = "termim-windows-$t_arch.exe"
    $downloadUrl = if ($Version -eq "latest") { 
        "https://github.com/$repo/releases/latest/download/$fileName" 
    } else { 
        "https://github.com/$repo/releases/download/v$Version/$fileName" 
    }

    $tmpExe = "$targetExe.tmp"
    Write-Host "[info] Downloading $Version prebuilt binary..."
    try {
        if (Get-Command curl.exe -ErrorAction SilentlyContinue) {
            & curl.exe -f -# -L $downloadUrl -o $tmpExe
            if ($LASTEXITCODE -ne 0) { throw "curl download failed (release assets may still be building)" }
        } else {
            # Keep default progress bar for older systems
            Invoke-WebRequest -Uri $downloadUrl -OutFile $tmpExe -UseBasicParsing
        }
        
        # Checksum Verification
        Write-Host "[info] Verifying checksum..." -ForegroundColor Gray
        try {
            $shaUrl = "$downloadUrl.sha256"
            $shaFile = Join-Path $env:TEMP "termim.sha256"
            if (Get-Command curl.exe -ErrorAction SilentlyContinue) {
                & curl.exe -f -sSL $shaUrl -o $shaFile
                if ($LASTEXITCODE -ne 0) { throw "curl checksum download failed" }
            } else {
                Invoke-WebRequest -Uri $shaUrl -OutFile $shaFile -UseBasicParsing
            }
            $expected = (Get-Content $shaFile).Split(' ')[0].Trim().ToLower()
            $actual = (Get-FileHash -Path $tmpExe -Algorithm SHA256).Hash.ToLower()
            
            if ($expected -eq $actual) {
                Write-Host "[success] Checksum verified." -ForegroundColor Green
            } else {
                Write-Host "[error] Checksum mismatch! Expected: $expected, Actual: $actual" -ForegroundColor Red
                Remove-Item $tmpExe -Force -ErrorAction SilentlyContinue
                return
            }
            Remove-Item $shaFile -Force
        } catch {
            Write-Host "[error] Failed to fetch checksum from server. Mandatory verification failed. Aborting." -ForegroundColor Red
            Remove-Item $tmpExe -Force -ErrorAction SilentlyContinue
            return
        }

        Move-Item -Path $tmpExe -Destination $targetExe -Force
        Write-Host "[success] Termim binary installed to $targetExe" -ForegroundColor Green
        
        # Programmatic Security Bypass: Unblock the file to prevent "App Control" policy issues
        if (Get-Command Unblock-File -ErrorAction SilentlyContinue) {
            Write-Host "[warn] Unblocking binary for system execution (bypassing Windows Mark of the Web)..." -ForegroundColor Yellow
            Unblock-File -Path $targetExe
        }
    } catch {
        Remove-Item $tmpExe -Force -ErrorAction SilentlyContinue
        Write-Host "[error] Download failed ($($_.Exception.Message)). If a new release was just tagged, wait 2-3 minutes for GitHub Actions to finish building, or run with -Build." -ForegroundColor Red
        return
    }
}

# 3. fzf Check
if ($NoFzf) {
    Write-Host "[info] Skipping fzf check as requested."
} elseif (Get-Command fzf -ErrorAction SilentlyContinue) {
    Write-Host "[success] fzf found in PATH." -ForegroundColor Green
} elseif (Test-Path (Join-Path $binDir "fzf.exe")) {
    Write-Host "[success] fzf found in Termim bin directory." -ForegroundColor Green
} else {
    Write-Host "[warn] fzf not found. Required for the interactive palette (Ctrl+P)." -ForegroundColor Yellow
    $installFzf = $false
    if ($Force) {
        $installFzf = $true
    } else {
        $choice = Read-Host "  Would you like to install a local copy of fzf into $binDir? (y/n)"
        if ($choice -eq 'y') { $installFzf = $true }
    }

    if ($installFzf) {
        Write-Host "[info] Installing local fzf..."
        $fzfVer = "0.56.0"
        try {
            # Try to get latest version via API
            $fzfLatest = Invoke-RestMethod -Uri "https://api.github.com/repos/junegunn/fzf/releases/latest" -UseBasicParsing
            $fzfVer = $fzfLatest.tag_name.TrimStart('v')
        } catch { }
        
        $fzfUrl = "https://github.com/junegunn/fzf/releases/download/v$fzfVer/fzf-$fzfVer-windows_amd64.zip"
        $fzfZip = Join-Path $env:TEMP "fzf.zip"
        
        if (Get-Command curl.exe -ErrorAction SilentlyContinue) {
            & curl.exe -f -# -L $fzfUrl -o $fzfZip
            if ($LASTEXITCODE -ne 0) { throw "curl fzf download failed" }
        } else {
            Invoke-WebRequest -Uri $fzfUrl -OutFile $fzfZip -UseBasicParsing
        }
        Expand-Archive -Path $fzfZip -DestinationPath $env:TEMP -Force
        Move-Item -Path (Join-Path $env:TEMP "fzf.exe") -Destination (Join-Path $binDir "fzf.exe") -Force
        if (Get-Command Unblock-File -ErrorAction SilentlyContinue) {
            Unblock-File -Path (Join-Path $binDir "fzf.exe")
        }
        Write-Host "[success] Local fzf v$fzfVer installed." -ForegroundColor Green
    }
}

# 4. Install Shell Suites
Write-Host "[info] Installing shell integration scripts..."
if (Test-Path "shell\powershell.ps1") {
    Copy-Item "shell\powershell.ps1" (Join-Path $shellDir "powershell.ps1") -Force
    Copy-Item "shell\bash.sh" (Join-Path $shellDir "bash.sh") -Force
} else {
    Write-Host "[info] Downloading integration scripts..." -ForegroundColor Gray
    if (Get-Command curl.exe -ErrorAction SilentlyContinue) {
        & curl.exe -f -# -L "https://raw.githubusercontent.com/$repo/main/shell/powershell.ps1" -o (Join-Path $shellDir "powershell.ps1")
        & curl.exe -f -# -L "https://raw.githubusercontent.com/$repo/main/shell/bash.sh" -o (Join-Path $shellDir "bash.sh")
    } else {
        Invoke-WebRequest -Uri "https://raw.githubusercontent.com/$repo/main/shell/powershell.ps1" -OutFile (Join-Path $shellDir "powershell.ps1") -UseBasicParsing
        Invoke-WebRequest -Uri "https://raw.githubusercontent.com/$repo/main/shell/bash.sh" -OutFile (Join-Path $shellDir "bash.sh") -UseBasicParsing
    }
}

# 5. Idempotent Profile Config
$psScript = Join-Path $shellDir "powershell.ps1"
$initBlock = @"

# >>> termim initialize >>>
if (Test-Path '$psScript') {
    `$env:PATH = '$binDir;' + `$env:PATH
    . '$psScript'
}
# <<< termim initialize <<<
"@

Write-Host "[info] Configuring PowerShell profile..."
$profilePath = $PROFILE
if (-not (Test-Path $profilePath)) { New-Item -Path $profilePath -ItemType File -Force | Out-Null }

# Use .NET to ensure we get exactly one string regardless of PS version
$profileContent = [System.IO.File]::ReadAllText($profilePath)
if ([string]::IsNullOrEmpty($profileContent)) { $profileContent = "" }

# Remove existing block using a regex that handles arrays just in case
$cleanContent = $profileContent -replace '(?s)# >>> termim initialize >>>.*?# <<< termim initialize <<<', ''

# Final assembly with explicit string handling
$finalContent = ([string]$cleanContent).Trim()
$finalContent = $finalContent + "`n" + $initBlock

[System.IO.File]::WriteAllText($profilePath, $finalContent.Trim())
# 6. Verification & Health Check
Write-Host "`n[info] Running final diagnostics..." -ForegroundColor Gray
try {
    # Add to current session PATH for testing
    $env:PATH = "$binDir;" + $env:PATH
    
    $ver = & (Join-Path $binDir "termim.exe") --version
    Write-Host "[success] Binary access verified: $ver" -ForegroundColor Green
    
    & (Join-Path $binDir "termim.exe") doctor
} catch {
    Write-Host "[error] Verification failed. The binary might be blocked by system policy." -ForegroundColor Red
}

$installedLabel = if ($ver) { $ver } else { "Termim" }
Write-Host "`n====================================================" -ForegroundColor Cyan
Write-Host "  $installedLabel Installed Successfully" -ForegroundColor Green
Write-Host "====================================================" -ForegroundColor Cyan
Write-Host "  RESTART your terminal to activate Termim."
Write-Host "  Once restarted, press UP-ARROW to see context-aware history."
Write-Host "  Run 'termim --help' for command reference."
Write-Host "====================================================`n" -ForegroundColor Cyan
Write-Host "Termim is ready! Try 'Up Arrow' or 'Ctrl+P' immediately."
Write-Host ""
