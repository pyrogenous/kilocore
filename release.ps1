<#
.SYNOPSIS
    Start a kilocore release on GitHub Actions.

.DESCRIPTION
    Asks which part of the version to increase (or takes -Bump), shows the version it
    leads to, asks for confirmation and starts the Release workflow, which bumps
    Cargo.toml, tags, builds all targets and publishes the GitHub release.
    The workflow releases what is on GitHub, so push your commits first.
    Requires the GitHub CLI (gh), logged in: gh auth login

.EXAMPLE
    .\release.ps1              # pick from a menu
    .\release.ps1 -Bump minor  # 0.1.4 -> 0.2.0
#>
param(
    [ValidateSet("patch", "minor", "major")]
    [string]$Bump,
    [switch]$Yes
)

$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot

if (-not (Get-Command gh -ErrorAction SilentlyContinue)) {
    throw "GitHub CLI not found. Install it (winget install GitHub.cli) and run: gh auth login"
}
gh auth status *> $null
if ($LASTEXITCODE -ne 0) { throw "GitHub CLI is not logged in. Run: gh auth login" }

$python = (Get-Command python, python3 -ErrorAction SilentlyContinue | Select-Object -First 1).Source
if (-not $python) { throw "Python not found (needed to compute the next version)" }

$branch = (gh repo view --json defaultBranchRef -q .defaultBranchRef.name).Trim()
git fetch --quiet origin $branch
$current = (git show "origin/${branch}:Cargo.toml" | Select-String '^version\s*=\s*"([^"]+)"' |
    Select-Object -First 1).Matches.Groups[1].Value
$local = (& $python scripts/bump_version.py current).Trim()
$ahead = [int](git rev-list --count "origin/$branch..HEAD" 2>$null)
if ($local -ne $current -or $ahead -gt 0) {
    Write-Warning "Local checkout differs from origin/$branch (local $local, remote $current, $ahead unpushed commit(s)). The release is built from origin/$branch."
}

function Get-NextVersion([string]$part) { (& $python scripts/bump_version.py $part "--from=$current").Trim() }

if (-not $Bump) {
    $parts = "patch", "minor", "major"
    Write-Host "Current version on origin/${branch}: $current`n"
    for ($i = 0; $i -lt $parts.Count; $i++) {
        Write-Host ("  {0}) {1,-6} -> {2}" -f ($i + 1), $parts[$i], (Get-NextVersion $parts[$i]))
    }
    $choice = Read-Host "`nRelease type [1-3]"
    if ($choice -notmatch '^[1-3]$') { Write-Host "Cancelled."; exit 1 }
    $Bump = $parts[[int]$choice - 1]
}
$next = Get-NextVersion $Bump

if (-not $Yes) {
    $answer = Read-Host "Release v$next from origin/$branch ($Bump)? [y/N]"
    if ($answer -notmatch '^(y|yes)$') { Write-Host "Cancelled."; exit 1 }
}

gh workflow run release.yml --ref $branch -f bump=$Bump
if ($LASTEXITCODE -ne 0) { throw "could not start the Release workflow" }
Write-Host "`nRelease workflow started. Follow it with:  gh run watch   (or the Actions tab)"
