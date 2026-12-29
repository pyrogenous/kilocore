# Runs the benchmark suite. Creates bench/.venv on first use.
#   .\bench.ps1                       # build + startup + 30 s load -> bench/reports/<timestamp>-full.pdf
#   .\bench.ps1 startup --runs 20     # only the startup benchmark
#   .\bench.ps1 load --duration 60    # only the load benchmark
#   .\bench.ps1 ping                  # one ping against 127.0.0.1:25565, prints the status JSON
$ErrorActionPreference = "Stop"
$root = $PSScriptRoot
$py = Join-Path $root "bench\.venv\Scripts\python.exe"
if (-not (Test-Path $py)) {
    python -m venv (Join-Path $root "bench\.venv")
    & $py -m pip install -q -r (Join-Path $root "bench\requirements.txt")
}
$scripts = @{ startup = "bench_startup.py"; load = "bench_load.py"; ping = "mcproto.py"; all = "run_all.py" }
$cmd = "all"
if ($args.Count -gt 0 -and $scripts.ContainsKey($args[0])) { $cmd = $args[0]; $args = $args[1..($args.Count)] }
& $py (Join-Path $root "bench\$($scripts[$cmd])") @args
exit $LASTEXITCODE
