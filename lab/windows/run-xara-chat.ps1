param([string]$Output = 'target/xara-chat-lab')

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path "$PSScriptRoot/../..").Path
$out = [IO.Path]::GetFullPath($Output)
if (Test-Path -LiteralPath $out) { throw "Use a new output directory: $out" }
$null = New-Item -ItemType Directory -Path $out
$source = Join-Path $out 'source'
$revision = 'd4c1ef74196a3e563f07faf44bceb762f8032ea2'
git clone --quiet --no-checkout https://github.com/NR5P/xara.git $source
if ($LASTEXITCODE) { throw 'Could not obtain XARA sources' }
git -C $source checkout --quiet --detach $revision
if ($LASTEXITCODE) { throw 'Could not check out pinned XARA sources' }
$build = Join-Path $out 'build'
$previousRustFlags = $env:CARGO_ENCODED_RUSTFLAGS
try {
    $env:CARGO_ENCODED_RUSTFLAGS = @("--remap-path-prefix=$source=/xara", '-C', 'link-arg=/Brepro',
                                     '-C', 'link-arg=/PDBALTPATH:xara.pdb') -join [char]31
    cargo +1.100.0 build --manifest-path "$source/Cargo.toml" --target-dir $build --locked --release -p xara --bin xara --no-default-features
    if ($LASTEXITCODE) { throw 'XARA build failed' }
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $previousRustFlags
}

$exe = Join-Path $build 'release/xara.exe'
Get-FileHash -LiteralPath $exe | Select-Object -ExpandProperty Hash |
    Set-Content -LiteralPath (Join-Path $out 'xara-sha256.txt')
$appPorts = @(18500, 18501, 18600, 18601)
if (Get-NetTCPConnection -State Listen -LocalPort $appPorts -ErrorAction SilentlyContinue) {
    throw 'An XARA lab port is already in use'
}
$hosts = @()
$previous = $env:ION_XARA_LAB
try {
    foreach ($i in 0,1) {
        $dir = Join-Path $out "station-$i"
        $null = New-Item -ItemType Directory -Path $dir
        $config = Join-Path $dir 'xara.conf'
        Set-Content -LiteralPath $config -Value '# Dedicated virtual audio lab'
        $rx = @('CABLE-B Output','CABLE-A Output')[$i]
        $tx = @('CABLE-A Input','CABLE-B Input')[$i]
        $call = @('N0AAA','N0BBB')[$i]
        $port = @(18500,18600)[$i]
        $arguments = @('--config', $config, '--call', $call, '--hf', '2300', '--audio', 'wasapi',
                       '--capture', $rx, '--playback', $tx, '--addr', '127.0.0.1',
                       '--port', $port, '--kiss-port', 'off', '--debug-log', (Join-Path $dir 'modem.log'))
        $arguments = $arguments | ForEach-Object { if ($_ -match '\s') { '"' + $_ + '"' } else { $_ } }
        $hosts += Start-Process -FilePath $exe -WorkingDirectory $dir -WindowStyle Hidden -PassThru `
            -ArgumentList $arguments -RedirectStandardOutput (Join-Path $dir 'stdout.log') `
            -RedirectStandardError (Join-Path $dir 'stderr.log')
    }
    for ($attempt=0; $attempt -lt 15; $attempt++) {
        if ($hosts | Where-Object HasExited) { throw "XARA exited during startup. See $out/station-*/stderr.log" }
        $listeners = @(Get-NetTCPConnection -State Listen -LocalPort $appPorts -ErrorAction SilentlyContinue)
        if (@($listeners | Where-Object OwningProcess -In $hosts.Id).Count -eq 4) { break }
        Start-Sleep -Seconds 1
    }
    if ($attempt -eq 15) { throw 'XARA did not open both host socket pairs' }
    $env:ION_XARA_LAB = 'isolated-audio'
    cargo test --manifest-path "$root/Cargo.toml" -p mc-core --features sim --test chat xara_audio_loopback `
        -- --ignored --nocapture 2>&1 | Tee-Object -FilePath (Join-Path $out 'chat.log')
    if ($LASTEXITCODE) { throw "XARA chat test failed. See $out/chat.log" }
} finally {
    $env:ION_XARA_LAB = $previous
    foreach ($modem in $hosts) {
        if (!$modem.HasExited) { Stop-Process -InputObject $modem }
    }
}
