# Build & run Franchise from Windows.
# The UI builds with Windows Node; the Rust server builds and runs inside WSL
# (same split as private-perps — Windows has no MSVC linker here).
#   .\run.ps1            build UI + release server, then run
#   .\run.ps1 -SkipUi    reuse ui/dist
#   .\run.ps1 -Debug     faster compile, slower engine
param([switch]$SkipUi, [switch]$Debug)
$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $RepoRoot

if (-not $SkipUi) {
    node --version | Out-Null
    npm --prefix ui install
    if ($LASTEXITCODE -ne 0) { Write-Error "npm install failed"; exit 1 }
    npm --prefix ui run build
    if ($LASTEXITCODE -ne 0) { Write-Error "ui build failed"; exit 1 }
}

$BuildProfile = if ($Debug) { "debug" } else { "release" }
$RepoRootWsl = (wsl wslpath -a $RepoRoot).Trim()
$EnvPass = if ($env:GRIDIRON_ADMIN_PASSWORD) { "GRIDIRON_ADMIN_PASSWORD='$($env:GRIDIRON_ADMIN_PASSWORD)' " } else { "" }
Write-Host "Starting Franchise on http://127.0.0.1:7878 ..."
wsl -e bash -lc "cd '$RepoRootWsl' && sed -i 's/\r$//' run.sh && chmod +x run.sh && SKIP_UI=1 PROFILE=$BuildProfile $EnvPass./run.sh"
