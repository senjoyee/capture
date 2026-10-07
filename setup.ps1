# Capture - guided setup for a fresh Windows machine.
#
#   Right-click this file and pick "Run with PowerShell as administrator", or from an
#   administrator PowerShell window:
#
#       powershell -ExecutionPolicy Bypass -File setup.ps1
#
#   Add -CheckOnly to inspect the machine and install nothing.
#
# ---------------------------------------------------------------------------------------
# Why this is a checker that installs, rather than an installer that assumes
# ---------------------------------------------------------------------------------------
#
# Every step here verifies its own result before the next one starts. That is the whole
# design. The failure this exists to prevent is specific and common: the Visual Studio
# installer reports success while leaving the C++ workload out, and nothing notices until
# `cargo build` dies at the link step several minutes later with an error naming neither
# Visual Studio nor the missing workload. People blame Rust. It is not Rust.
#
# So: install, then prove it. `winget` returning 0 is not proof, and this script does not
# treat it as proof anywhere.
#
# ---------------------------------------------------------------------------------------
# Three things this deliberately does NOT do
# ---------------------------------------------------------------------------------------
#
# 1. It does not take the API key as a parameter or read it from the environment. It hands
#    over to `capture.exe --set-key`, which turns off echo and reads it from the console.
#    A key passed to a script is a key written into PowerShell's command history, which is
#    exactly what that hidden prompt exists to prevent.
#
# 2. It does not change the microphone privacy setting. That is a Windows security setting,
#    and a setup script silently granting microphone access to an application that installs
#    a keyboard hook is precisely the behaviour that should require a human. It opens the
#    Settings page and waits.
#
# 3. It does not install Git or clone anything. It cannot: it lives inside the repository,
#    so by the time it runs, both have already happened. The README covers those two steps
#    and they stay manual.
#
# This file is ASCII on purpose. Windows PowerShell 5.1 reads a BOM-less UTF-8 script as
# ANSI, so a single typographic dash in a comment becomes a parser error.

[CmdletBinding()]
param(
    # Inspect and report, change nothing. Safe to run at any time on any machine.
    [switch] $CheckOnly,

    # Skip the "start Capture when you log in" step.
    [switch] $NoStartup
)

$ErrorActionPreference = 'Stop'

# ---------------------------------------------------------------------------------------
# Output helpers. Every message here is read by someone who does not know what a linker is.
# ---------------------------------------------------------------------------------------

$script:StepNumber = 0
$script:TotalSteps = 7

function Write-Step {
    param([string] $Title)
    $script:StepNumber++
    Write-Host ""
    Write-Host ("Step {0} of {1}: {2}" -f $script:StepNumber, $script:TotalSteps, $Title) -ForegroundColor Cyan
    Write-Host ("-" * 70) -ForegroundColor DarkGray
}

function Write-Ok {
    param([string] $Message)
    Write-Host ("  OK       " + $Message) -ForegroundColor Green
}

function Write-Info {
    param([string] $Message)
    Write-Host ("           " + $Message) -ForegroundColor Gray
}

function Write-Action {
    param([string] $Message)
    Write-Host ("  ACTION   " + $Message) -ForegroundColor Yellow
}

# Stop here, and say what to do about it. Never continue past a failed check: the whole
# point of this script is that the second failure is always harder to read than the first.
function Stop-With {
    param(
        [string] $Problem,
        [string[]] $WhatToDo
    )
    Write-Host ""
    Write-Host "  STOPPED" -ForegroundColor Red
    Write-Host ("  " + $Problem) -ForegroundColor Red
    Write-Host ""
    Write-Host "  What to do:" -ForegroundColor Yellow
    foreach ($line in $WhatToDo) {
        Write-Host ("    - " + $line) -ForegroundColor Yellow
    }
    Write-Host ""
    Write-Host "  Nothing is broken. Fix the above and run this script again; it skips" -ForegroundColor Gray
    Write-Host "  everything that is already done." -ForegroundColor Gray
    Write-Host ""
    exit 1
}

function Ask-YesNo {
    param(
        [string] $Question,
        [string] $Default = 'y'
    )
    $suffix = if ($Default -eq 'y') { '[Y/n]' } else { '[y/N]' }
    while ($true) {
        $answer = Read-Host ("  " + $Question + " " + $suffix)
        if ([string]::IsNullOrWhiteSpace($answer)) { $answer = $Default }
        switch ($answer.Trim().ToLower()) {
            'y' { return $true }
            'yes' { return $true }
            'n' { return $false }
            'no' { return $false }
            default { Write-Host "  Please answer y or n." -ForegroundColor DarkGray }
        }
    }
}

# ---------------------------------------------------------------------------------------
# Environment helpers
# ---------------------------------------------------------------------------------------

# Re-read PATH from the registry into this running process.
#
# This is not optional plumbing. Installers write PATH to the registry and broadcast a
# change that only *new* processes pick up. Without this, `cargo` is genuinely installed
# and genuinely not findable for the rest of this script, which looks exactly like a failed
# install and is the single most confusing way for a setup script to break.
function Update-PathInThisProcess {
    $machine = [Environment]::GetEnvironmentVariable('Path', 'Machine')
    $user = [Environment]::GetEnvironmentVariable('Path', 'User')
    $env:Path = (@($machine, $user) | Where-Object { $_ }) -join ';'

    # rustup puts cargo here and updates the user PATH, but the two do not always land in
    # the same instant. Adding it directly costs nothing and removes a race.
    $cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
    if ((Test-Path $cargoBin) -and ($env:Path -notlike "*$cargoBin*")) {
        $env:Path = $cargoBin + ';' + $env:Path
    }
}

# Run capture.exe and come back with its exit code and what it printed.
#
# This is not ceremony. Capture is a GUI-subsystem program - it has no console window unless
# it asks for one, which is what keeps a black window off the screen at every login. The
# consequence here is that `& capture.exe --status` does NOT work: PowerShell neither waits
# for a GUI program nor captures what it writes, so the call returns instantly with nothing,
# and every check in this script that reads the output would silently see an empty string.
# Start-Process with an explicit redirection waits and captures, so it is used for all of it.
#
# -Interactive is for --set-key. It deliberately does not redirect: the program needs a
# console of its own to read the key from, and a redirected stdin would take that away.
function Invoke-Capture {
    param(
        [string[]] $CaptureArgs,
        [switch] $Interactive
    )

    $outFile = Join-Path $env:TEMP ("capture-setup-" + [guid]::NewGuid().ToString('N') + ".txt")
    try {
        if ($Interactive) {
            $proc = Start-Process -FilePath $script:exePath -ArgumentList $CaptureArgs -Wait -PassThru
            $text = @()
        } else {
            $proc = Start-Process -FilePath $script:exePath -ArgumentList $CaptureArgs `
                -NoNewWindow -Wait -PassThru -RedirectStandardOutput $outFile
            if (Test-Path $outFile) {
                $text = @(Get-Content -Path $outFile -Encoding UTF8)
            } else {
                $text = @()
            }
        }
        return [pscustomobject]@{ ExitCode = $proc.ExitCode; Output = $text }
    } finally {
        if (Test-Path $outFile) { Remove-Item $outFile -Force -ErrorAction SilentlyContinue }
    }
}

function Test-Administrator {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Test-Command {
    param([string] $Name)
    $cmd = Get-Command $Name -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source } else { return $null }
}

# Install one winget package. Returns nothing; throws on a genuine failure.
#
# `--disable-interactivity` matters: without it winget can stop on a prompt that nobody is
# watching, and the script appears to hang rather than fail.
function Install-WingetPackage {
    param(
        [string] $Id,
        [string] $Friendly,
        [string] $Override
    )

    Write-Info ("Installing " + $Friendly + ". This downloads a lot and takes a while.")
    Write-Info "Leave the window alone until it finishes."

    $wingetArgs = @(
        'install',
        '--id', $Id,
        '--exact',
        '--source', 'winget',
        '--accept-package-agreements',
        '--accept-source-agreements',
        '--disable-interactivity'
    )
    if ($Override) { $wingetArgs += @('--override', $Override) }

    & winget @wingetArgs
    $code = $LASTEXITCODE

    # 0 is success. -1978335189 is winget's "already installed, nothing applicable", which
    # is a success for our purposes: we only get here when our own check said it was
    # missing, so the package is present but not usable, and the verification below is what
    # decides. Anything else is a real failure.
    if ($code -ne 0 -and $code -ne -1978335189) {
        Stop-With -Problem ($Friendly + " did not install. Windows reported error code " + $code + ".") -WhatToDo @(
            "Check you are connected to the internet.",
            "Check this window says 'Administrator' in its title bar.",
            "Try installing " + $Friendly + " by hand; the README lists the download page."
        )
    }

    Update-PathInThisProcess
}

# Locate the C++ build tools by asking Visual Studio's own locator whether the specific
# component Rust needs is present.
#
# Checking that "Visual Studio Build Tools" appears in Add/Remove Programs would be easier
# and would be the bug this script exists to catch: the product installs happily without
# the C++ workload inside it. VC.Tools.x86.x64 is the component that actually carries the
# linker.
function Get-VcToolsPath {
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    if (-not (Test-Path $vswhere)) { return $null }

    $found = & $vswhere -products * -latest -prerelease `
        -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 `
        -property installationPath 2>$null

    if ($LASTEXITCODE -ne 0) { return $null }
    if ([string]::IsNullOrWhiteSpace($found)) { return $null }
    return ($found | Select-Object -First 1).Trim()
}

# ---------------------------------------------------------------------------------------
# Start
# ---------------------------------------------------------------------------------------

$repoRoot = $PSScriptRoot
$exePath = Join-Path $repoRoot 'target\release\capture.exe'

Write-Host ""
Write-Host "Capture - setup" -ForegroundColor White
Write-Host ("=" * 70) -ForegroundColor DarkGray
Write-Host "This installs what Capture needs, builds it, and sets it up."
if ($CheckOnly) {
    Write-Host "Running in CHECK ONLY mode. Nothing will be installed or changed." -ForegroundColor Yellow
}
Write-Host ""
Write-Host "You will be asked for two things along the way: your Azure key, and a click" -ForegroundColor Gray
Write-Host "in Windows Settings. Everything else is automatic." -ForegroundColor Gray

# ---------------------------------------------------------------------------------------

Write-Step "Checking this machine"

if (-not (Test-Path (Join-Path $repoRoot 'Cargo.toml'))) {
    Stop-With -Problem "This script is not sitting in the Capture folder." -WhatToDo @(
        "Run it from inside the folder you cloned, not from a copy somewhere else.",
        "The folder should contain Cargo.toml, README.md and a crates folder."
    )
}
Write-Ok ("Capture folder found at " + $repoRoot)

if ($PSVersionTable.PSVersion.Major -lt 5) {
    Stop-With -Problem "This needs PowerShell 5 or newer, and this is version $($PSVersionTable.PSVersion)." -WhatToDo @(
        "Update Windows, or run this on Windows 10 or 11."
    )
}
Write-Ok ("PowerShell " + $PSVersionTable.PSVersion)

$isAdmin = Test-Administrator
if ($isAdmin) {
    Write-Ok "Running as administrator"
} elseif ($CheckOnly) {
    Write-Info "Not running as administrator. Fine for a check; needed for the real run."
} else {
    Stop-With -Problem "This window is not running as administrator, and installing the build tools needs it." -WhatToDo @(
        "Close this window.",
        "Press the Windows key, type powershell, right-click Windows PowerShell and pick 'Run as administrator'.",
        "Type: cd " + $repoRoot,
        "Then: powershell -ExecutionPolicy Bypass -File setup.ps1"
    )
}

if (-not (Test-Command 'winget')) {
    Stop-With -Problem "Windows' own installer, winget, is not available on this machine." -WhatToDo @(
        "Open the Microsoft Store, search for 'App Installer', and install or update it.",
        "Then run this script again.",
        "Or follow the manual steps in README.md instead; they do not need winget."
    )
}
Write-Ok "winget is available"

Update-PathInThisProcess

# ---------------------------------------------------------------------------------------

Write-Step "The C++ build tools"

$vcPath = Get-VcToolsPath
if ($vcPath) {
    Write-Ok "C++ build tools are installed"
    Write-Info $vcPath
} elseif ($CheckOnly) {
    Write-Action "C++ build tools are MISSING. The real run would install them."
} else {
    Write-Info "Not found. Installing them now."
    Write-Info "This is the big one: several gigabytes, and often ten minutes or more."

    # --add selects the C++ workload. Without this override the product installs with no
    # compiler in it, which is the exact failure this script exists to prevent.
    Install-WingetPackage -Id 'Microsoft.VisualStudio.2022.BuildTools' `
        -Friendly 'the C++ build tools' `
        -Override '--quiet --wait --norestart --nocache --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended'

    $vcPath = Get-VcToolsPath
    if (-not $vcPath) {
        Stop-With -Problem "The build tools installed, but the C++ part of them is still missing." -WhatToDo @(
            "Press the Windows key and open 'Visual Studio Installer'.",
            "Find 'Visual Studio Build Tools 2022' and click Modify.",
            "Tick the box called 'Desktop development with C++', then click Modify again.",
            "When it finishes, run this script again."
        )
    }
    Write-Ok "C++ build tools installed and verified"
    Write-Info $vcPath
}

# ---------------------------------------------------------------------------------------

Write-Step "Rust"

$cargo = Test-Command 'cargo'
if ($cargo) {
    $version = (& cargo --version) 2>&1
    Write-Ok ([string]$version)
} elseif ($CheckOnly) {
    Write-Action "Rust is MISSING. The real run would install it."
} else {
    Install-WingetPackage -Id 'Rustlang.Rustup' -Friendly 'Rust'

    $cargo = Test-Command 'cargo'
    if (-not $cargo) {
        Stop-With -Problem "Rust installed, but this window still cannot find it." -WhatToDo @(
            "Close this window completely.",
            "Open a new administrator PowerShell window.",
            "Type: cd " + $repoRoot,
            "Then: powershell -ExecutionPolicy Bypass -File setup.ps1",
            "It will skip everything already done and carry on from here."
        )
    }
    Write-Ok ([string]((& cargo --version) 2>&1))
}

# Git is not installed here - see the header. It is only reported, because a machine that
# got this far by downloading a zip instead of cloning will want to know.
$git = Test-Command 'git'
if ($git) {
    Write-Ok ([string]((& git --version) 2>&1))
} else {
    Write-Info "Git is not installed. Capture does not need it to run, only to update itself later."
}

# ---------------------------------------------------------------------------------------

Write-Step "Building Capture"

if ($CheckOnly) {
    if (Test-Path $exePath) {
        Write-Ok ("Already built: " + $exePath)
    } else {
        Write-Action "Not built yet. The real run would build it."
    }
} else {
    Write-Info "The first build takes a few minutes and prints a lot of text."
    Write-Info "That is normal. Nothing is wrong unless it stops with the word error."
    Write-Host ""

    Push-Location $repoRoot
    try {
        & cargo build --release
        $buildCode = $LASTEXITCODE
    } finally {
        Pop-Location
    }

    if ($buildCode -ne 0 -or -not (Test-Path $exePath)) {
        Stop-With -Problem "The build did not finish." -WhatToDo @(
            "Scroll up and find the first line starting with the word error.",
            "If it mentions link.exe or a linker, the C++ build tools are incomplete: open 'Visual Studio Installer', click Modify, and tick 'Desktop development with C++'.",
            "If it mentions a file being in use, Capture is already running. Quit it from the icon by the clock and try again."
        )
    }
    Write-Ok ("Built: " + $exePath)
}

if (-not (Test-Path $exePath)) {
    Write-Host ""
    Write-Info "Nothing further can be checked without the program. Stopping here."
    exit 0
}

# ---------------------------------------------------------------------------------------

Write-Step "Your Azure key"

# --status is read-only and prints no part of the key. It is the right probe.
$status = (Invoke-Capture -CaptureArgs @('--status')).Output
$keyLine = $status | Where-Object { $_ -match '^\s*key\s' }
# A null $keyLine must not read as "stored": -notmatch against nothing returns true, which
# would skip the key step on a machine that has no key at all.
$keyStored = ($null -ne $keyLine) -and ([string]$keyLine -notmatch 'NOT SET')

if ($keyStored) {
    Write-Ok ([string]$keyLine).Trim()
    Write-Info "Windows is already holding a key for Capture. Leaving it alone."
} elseif ($CheckOnly) {
    Write-Action "No key stored. The real run would ask you to paste it."
} else {
    Write-Info "Capture needs your Azure key. It is a long line of letters and numbers."
    Write-Info "Have it on your clipboard, ready to paste."
    Write-Info ""
    Write-Info "A small black window is about to open. Paste the key in THAT window and"
    Write-Info "press Enter. Nothing will appear on screen as you paste; that is deliberate,"
    Write-Info "and it is what keeps the key out of any window's history."
    Write-Info ""
    Write-Info "It opens a window of its own rather than using this one so that nothing else"
    Write-Info "is reading the keyboard while a password is being typed into it."
    Write-Host ""

    $setKey = Invoke-Capture -CaptureArgs @('--set-key') -Interactive
    if ($setKey.ExitCode -ne 0) {
        Stop-With -Problem "The key was not stored." -WhatToDo @(
            "Make sure you copied the whole key, with no spaces at either end.",
            "Run this script again to try once more.",
            "Or run it by hand: " + $exePath + " --set-key"
        )
    }
    Write-Ok "Key stored in Windows Credential Manager"
}

# ---------------------------------------------------------------------------------------

Write-Step "Microphone permission"

# Deliberately not written for the user. See the header.
Write-Info "Windows blocks the microphone for programs like Capture by default."
Write-Info "When it is blocked, Capture looks broken rather than blocked, so this matters."
Write-Host ""

if ($CheckOnly) {
    Write-Action "Cannot be checked reliably. The real run opens the Settings page for you."
} else {
    Write-Info "Opening the Settings page now. In it, turn ON both of these:"
    Write-Info "  1. Microphone access"
    Write-Info "  2. Let desktop apps access your microphone   (scroll down for this one)"
    Write-Host ""

    Start-Process 'ms-settings:privacy-microphone' | Out-Null
    Read-Host "  Press Enter here once you have turned both on" | Out-Null
    Write-Ok "Carrying on"
}

# ---------------------------------------------------------------------------------------

Write-Step "Starting when you log in"

if ($NoStartup) {
    Write-Info "Skipped, because -NoStartup was used."
} elseif ($CheckOnly) {
    $startupLine = $status | Where-Object { $_ -match '^\s*startup\s' }
    Write-Info ([string]$startupLine).Trim()
} else {
    Write-Info "Capture can start automatically every time you log in."
    Write-Info "You can switch this off later in Task Manager, under Startup apps."
    Write-Host ""

    if (Ask-YesNo -Question "Start Capture when you log in?") {
        $install = Invoke-Capture -CaptureArgs @('--install-startup')
        if ($install.ExitCode -ne 0) {
            Write-Action "That did not work. You can do it later with: capture.exe --install-startup"
            foreach ($line in $install.Output) { Write-Info ([string]$line) }
        } else {
            Write-Ok "Capture will start when you log in"
            foreach ($line in $install.Output) { Write-Info ([string]$line) }
            Write-Info "Note: this remembers where capture.exe is right now. If you move or"
            Write-Info "delete the target folder, Capture stops starting. Running --status"
            Write-Info "afterwards says BROKEN rather than off, so the cause is findable."
        }
    } else {
        Write-Info "Skipped. Run capture.exe --install-startup whenever you change your mind."
    }
}

# ---------------------------------------------------------------------------------------

Write-Host ""
Write-Host ("=" * 70) -ForegroundColor DarkGray
Write-Host "Where things stand" -ForegroundColor White
Write-Host ""
foreach ($line in (Invoke-Capture -CaptureArgs @('--status')).Output) { Write-Host ([string]$line) }
Write-Host ""

if ($CheckOnly) {
    Write-Host "That was a check only. Nothing was installed or changed." -ForegroundColor Yellow
    Write-Host "Run it without -CheckOnly to do the work." -ForegroundColor Yellow
    Write-Host ""
    exit 0
}

Write-Host "Done. To use Capture:" -ForegroundColor Green
Write-Host ""
Write-Host "  1. Start it:  " -NoNewline; Write-Host $exePath -ForegroundColor White
Write-Host "  2. Look for a blue microphone next to the clock. That icon is the program."
Write-Host "     Nothing else appears: no window, no terminal. That is correct."
Write-Host "  3. Click into anything you can type in."
Write-Host "  4. Hold Ctrl+Shift+W, speak, and let go. Your words appear."
Write-Host ""
Write-Host "  Right-click the microphone icon to pause it or quit."
Write-Host "  Pause it before typing a password. It turns grey while paused."
Write-Host ""
Write-Host "  Only one copy runs at a time. Starting it again when it is already running"
Write-Host "  does nothing, on purpose."
Write-Host ""
Write-Host "  README.md has the rest, including what to do when something is wrong."
Write-Host ""
