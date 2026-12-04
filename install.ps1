# apiproof installer for Windows.
#
#   irm https://raw.githubusercontent.com/AL-Hareth/apiproof/main/install.ps1 | iex
#
# Downloads the apiproof binary for this machine from GitHub Releases,
# verifies it against the release's SHA256SUMS, and installs it. Also installs
# the matching agent skill for Claude Code when %USERPROFILE%\.claude exists.
#
# Environment variables (all optional):
#   APIPROOF_VERSION       Release to install, e.g. v0.1.0 (default: latest)
#   APIPROOF_INSTALL_DIR   Where apiproof.exe goes (default: %USERPROFILE%\.apiproof\bin)
#   APIPROOF_SKILL_DIR     Where the skill goes (default: %USERPROFILE%\.claude\skills\apiproof,
#                          only if %USERPROFILE%\.claude exists)
#   APIPROOF_NO_SKILL=1    Don't install the skill
#   APIPROOF_DOWNLOAD_URL  Base URL or local directory holding the release
#                          assets (for mirrors and testing)
#
# Nothing outside those two directories is touched; PATH is not changed.

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$Repo = 'AL-Hareth/apiproof'

function Say([string]$Message) {
    Write-Host "apiproof installer: $Message"
}

function Fail([string]$Message) {
    throw "apiproof installer: error: $Message"
}

# Returns the Rust target triple for this machine.
function Get-Target {
    $arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
    switch ($arch) {
        'X64'   { return 'x86_64-pc-windows-msvc' }
        'Arm64' { return 'aarch64-pc-windows-msvc' }
        default { Fail "unsupported CPU architecture '$arch'. Build from source instead: cargo install --git https://github.com/$Repo apiproof-cli --locked" }
    }
}

# Returns the base URL (or local directory) the assets are fetched from.
function Get-BaseUrl {
    if ($env:APIPROOF_DOWNLOAD_URL) {
        return $env:APIPROOF_DOWNLOAD_URL.TrimEnd('/', '\')
    }
    $version = $env:APIPROOF_VERSION
    if (-not $version -or $version -eq 'latest') {
        return "https://github.com/$Repo/releases/latest/download"
    }
    if (-not $version.StartsWith('v')) {
        $version = "v$version"
    }
    return "https://github.com/$Repo/releases/download/$version"
}

# Copies one release asset to Destination.
function Get-Asset([string]$Base, [string]$Name, [string]$Destination) {
    if ($Base -match '^https?://') {
        try {
            Invoke-WebRequest -Uri "$Base/$Name" -OutFile $Destination -UseBasicParsing
        } catch {
            Fail "download failed: $Base/$Name ($($_.Exception.Message))"
        }
        return
    }
    $dir = $Base -replace '^file://', ''
    $source = Join-Path $dir $Name
    if (-not (Test-Path -LiteralPath $source)) {
        Fail "can't find $Name in $dir"
    }
    Copy-Item -LiteralPath $source -Destination $Destination
}

# Checks a downloaded file against SHA256SUMS.
function Test-Checksum([string]$Sums, [string]$File) {
    $name = Split-Path -Leaf $File
    $expected = $null
    foreach ($line in Get-Content -LiteralPath $Sums) {
        $parts = $line -split '\s+', 2
        if ($parts.Count -eq 2 -and $parts[1].TrimStart('*') -eq $name) {
            $expected = $parts[0].ToLowerInvariant()
        }
    }
    if (-not $expected) {
        Fail "$name isn't listed in SHA256SUMS"
    }
    $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $File).Hash.ToLowerInvariant()
    if ($expected -ne $actual) {
        Fail "checksum mismatch for $name (expected $expected, got $actual). Nothing was installed."
    }
}

# Returns the skill directory, or $null when the skill should be skipped.
function Get-SkillDir {
    if ($env:APIPROOF_NO_SKILL -eq '1') {
        return $null
    }
    if ($env:APIPROOF_SKILL_DIR) {
        return $env:APIPROOF_SKILL_DIR.TrimEnd('/', '\')
    }
    $claude = Join-Path $HOME '.claude'
    if (Test-Path -LiteralPath $claude -PathType Container) {
        return Join-Path $claude 'skills\apiproof'
    }
    return $null
}

function Install-Binary([string]$Base, [string]$Target, [string]$Tmp, [string]$InstallDir) {
    $archive = "apiproof-$Target.zip"
    $zip = Join-Path $Tmp $archive
    Get-Asset $Base $archive $zip
    Test-Checksum (Join-Path $Tmp 'SHA256SUMS') $zip
    Expand-Archive -LiteralPath $zip -DestinationPath $Tmp -Force
    $exe = Join-Path $Tmp "apiproof-$Target\apiproof.exe"
    if (-not (Test-Path -LiteralPath $exe)) {
        Fail "$archive doesn't contain apiproof-$Target\apiproof.exe"
    }
    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    $dest = Join-Path $InstallDir 'apiproof.exe'
    Copy-Item -LiteralPath $exe -Destination $dest -Force
    Say "installed $dest"
    return $dest
}

# Refuses to go on if Dest holds something other than an apiproof skill.
function Test-SkillDir([string]$Dest) {
    if ((Test-Path -LiteralPath $Dest) -and -not (Test-Path -LiteralPath (Join-Path $Dest 'SKILL.md')) -and (Get-ChildItem -LiteralPath $Dest -Force | Select-Object -First 1)) {
        Fail "$Dest exists and isn't an apiproof skill; not replacing it. Set APIPROOF_SKILL_DIR to another directory, or APIPROOF_NO_SKILL=1"
    }
}

function Install-Skill([string]$Base, [string]$Tmp, [string]$Dest) {
    $zip = Join-Path $Tmp 'apiproof-skill.zip'
    Get-Asset $Base 'apiproof-skill.zip' $zip
    Test-Checksum (Join-Path $Tmp 'SHA256SUMS') $zip
    $unpacked = Join-Path $Tmp 'skill'
    Expand-Archive -LiteralPath $zip -DestinationPath $unpacked -Force
    $source = Join-Path $unpacked 'apiproof'
    if (-not (Test-Path -LiteralPath (Join-Path $source 'SKILL.md'))) {
        Fail "apiproof-skill.zip doesn't contain apiproof\SKILL.md"
    }
    if (Test-Path -LiteralPath $Dest) {
        Remove-Item -LiteralPath $Dest -Recurse -Force
    }
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $Dest) | Out-Null
    Copy-Item -LiteralPath $source -Destination $Dest -Recurse
    Say "installed the agent skill in $Dest"
}

function Install-Apiproof {
    $target = Get-Target
    $base = Get-BaseUrl
    $installDir = $env:APIPROOF_INSTALL_DIR
    if (-not $installDir) {
        $installDir = Join-Path $HOME '.apiproof\bin'
    }
    $installDir = $installDir.TrimEnd('/', '\')
    $tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("apiproof-" + [System.Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        $skillDir = Get-SkillDir
        if ($skillDir) {
            Test-SkillDir $skillDir
        }

        Say "installing apiproof for $target from $base"
        Get-Asset $base 'SHA256SUMS' (Join-Path $tmp 'SHA256SUMS')
        $exe = Install-Binary $base $target $tmp $installDir

        if ($skillDir) {
            Install-Skill $base $tmp $skillDir
        } else {
            Say "skipped the agent skill (no $HOME\.claude). Set APIPROOF_SKILL_DIR to install it, or read https://github.com/$Repo/tree/main/skill/apiproof"
        }

        Say "done: $(& $exe --version)"
        $onPath = ($env:PATH -split ';') | Where-Object { $_.TrimEnd('\') -ieq $installDir }
        if (-not $onPath) {
            Say "$installDir isn't on your PATH. For this session:"
            Write-Host "    `$env:PATH = `"$installDir;`$env:PATH`""
            Say "Permanently (new terminals):"
            Write-Host "    [Environment]::SetEnvironmentVariable('PATH', `"$installDir;`" + [Environment]::GetEnvironmentVariable('PATH', 'User'), 'User')"
        }
    } finally {
        Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Install-Apiproof
