<#
.SYNOPSIS
    Build kilocore locally.

.DESCRIPTION
    Builds the server with cargo and prints where the binary is and how big it is.
    -Check runs cargo fmt --check, clippy (warnings are errors) and the tests first,
    the same gates CI uses. -Package copies the binary to dist/ with the release
    asset name (kilocore-<target>[.exe]) and writes a .sha256 next to it.
    If the usual target folder is locked (a kilocore.exe from it is still running),
    the build goes to target/build instead, so a running server is never touched.
    Requires Rust (rustup) on PATH.

.EXAMPLE
    .\build.ps1                       # release build for this machine
    .\build.ps1 -Check                # fmt, clippy and tests, then the release build
    .\build.ps1 -Dev                  # debug build
    .\build.ps1 -Package              # release build copied to dist/ with a checksum
    .\build.ps1 -Target x86_64-unknown-linux-musl -Package
    .\build.ps1 -Run -- --help        # build, then run with the arguments after --
#>
[CmdletBinding(PositionalBinding = $false)]
param(
    [switch]$Dev,
    [switch]$Check,
    [switch]$Package,
    [switch]$Run,
    [switch]$Clean,
    [string]$Target,
    [string]$TargetDir,
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$RunArgs
)

$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw "cargo not found. Install Rust from https://rustup.rs"
}

function Invoke-Step([string]$name, [string[]]$cmd) {
    Write-Host "==> $name" -ForegroundColor Cyan
    & $cmd[0] $cmd[1..($cmd.Count - 1)]
    if ($LASTEXITCODE -ne 0) { throw "$name failed (exit $LASTEXITCODE)" }
}

$hostTriple = ((rustc -vV | Select-String '^host:\s*(\S+)').Matches.Groups[1].Value)
$triple = if ($Target) { $Target } else { $hostTriple }
$winTarget = $triple -like "*windows*"
$exe = if ($winTarget) { "kilocore.exe" } else { "kilocore" }
$profileDir = if ($Dev) { "debug" } else { "release" }

if ($Target -and $Target -ne $hostTriple) {
    $installed = rustup target list --installed 2>$null
    if ($installed -notcontains $Target) {
        Invoke-Step "Add target $Target" @("rustup", "target", "add", $Target)
    }
}

# Pick the target folder. A running binary keeps its file locked on Windows, which
# makes cargo fail when it tries to replace it, so fall back to a separate folder.
if (-not $TargetDir) {
    $TargetDir = "target"
    $sub = if ($Target) { "target/$Target/$profileDir" } else { "target/$profileDir" }
    $existing = Join-Path $sub $exe
    if (Test-Path $existing) {
        try {
            [IO.File]::Open((Resolve-Path $existing), "Open", "ReadWrite", "None").Close()
        } catch {
            Write-Warning "$existing is in use (a server is running). Building to target/build instead."
            $TargetDir = "target/build"
        }
    }
}

if ($Clean) { Invoke-Step "Clean $TargetDir" @("cargo", "clean", "--target-dir", $TargetDir) }

if ($Check) {
    Invoke-Step "cargo fmt --check" @("cargo", "fmt", "--check")
    Invoke-Step "cargo clippy" @("cargo", "clippy", "--all-targets", "--locked", "--target-dir", $TargetDir, "--", "-D", "warnings")
    Invoke-Step "cargo test" @("cargo", "test", "--locked", "--target-dir", $TargetDir)
}

$buildArgs = @("cargo", "build", "--locked", "--target-dir", $TargetDir)
if (-not $Dev) { $buildArgs += "--release" }
if ($Target) { $buildArgs += @("--target", $Target) }

$sw = [Diagnostics.Stopwatch]::StartNew()
Invoke-Step "Build $triple ($profileDir)" $buildArgs
$sw.Stop()

$binDir = if ($Target) { Join-Path $TargetDir "$Target/$profileDir" } else { Join-Path $TargetDir $profileDir }
$bin = Join-Path $binDir $exe
if (-not (Test-Path $bin)) { throw "Build finished but $bin is missing" }

$size = (Get-Item $bin).Length / 1MB
Write-Host ("`nBuilt {0} ({1:N2} MB) in {2:N1} s" -f (Resolve-Path $bin -Relative), $size, $sw.Elapsed.TotalSeconds) -ForegroundColor Green

if ($Package) {
    $ext = if ($winTarget) { ".exe" } else { "" }
    $name = "kilocore-$triple$ext"
    New-Item -ItemType Directory -Force dist | Out-Null
    $out = Join-Path dist $name
    Copy-Item $bin $out -Force
    $hash = (Get-FileHash $out -Algorithm SHA256).Hash.ToLower()
    # Same format as sha256sum, which the release workflow and the updater use.
    [IO.File]::WriteAllText((Join-Path $PWD "$out.sha256"), "$hash  $name`n")
    Write-Host "Packaged $out (sha256 $hash)" -ForegroundColor Green
}

if ($Run) {
    if ($Target -and $Target -ne $hostTriple) { throw "-Run needs a build for this machine ($hostTriple)" }
    Write-Host "==> Run $bin $RunArgs" -ForegroundColor Cyan
    & $bin @RunArgs
    exit $LASTEXITCODE
}
