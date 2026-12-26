# Source-policy contracts, no child process, no original installation, no game.
Set-StrictMode -Version Latest
$ErrorActionPreference='Stop'
$count=0
function Check($ok,[string]$msg) { if (-not $ok) {throw "FAIL: $msg"};$script:count++ }
function Refused([scriptblock]$call) {try {& $call | Out-Null} catch {return $true};return $false}
$module=Join-Path $PSScriptRoot 'core-smoke.ps1'
Check (Test-Path -LiteralPath $module) 'offline core recipe exists'
. $module
$rows=@(Get-CoreSmokeRuntime)
Check ($rows.Count -eq 2) 'only required Agility DLL and license'
Check (($rows | % File) -join '|' -ceq 'D3D12Core.dll|LICENSE.txt') 'runtime paths are allowlisted'
$manifest=Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '../../launcher/src-tauri/src/runtimes.rs')
foreach ($r in $rows) { Check ($r.Hash -match '^[A-Fa-f0-9]{64}$' -and ($manifest.Contains($r.Hash.ToLowerInvariant()) -or $manifest.Contains($r.Hash.ToUpperInvariant()))) ("source pin for "+$r.File) }
$fixture='C:\Offline Sandbox\install\vodka.exe'
$fake='C:\Offline Sandbox\absent.exe'
$local='C:\Offline Sandbox\Local\app.otormund.vodkarebirth'
$spec=@(Get-CoreSmokeCases $fixture $fake)
Check ($spec.Count -eq 5) 'exactly five non-game CLI checks'
Check ($spec[0].Arg -ceq '--version' -and $spec[1].Arg -ceq 'config') 'identity and config'
Check ($spec[2].Arg -ceq ('inspect "'+$fixture+'"')) 'only inspect our own PE'
Check ($spec[3].Arg -ceq ('run "'+$fake+'" --execute')) 'negative run never names a real game'
Check ($spec[4].Arg -ceq ('prepare-shaders "'+$fake+'"')) 'negative prepare never names real inputs'
Check (Refused {Assert-CoreSmokeResult 'version' 0 'vodka 0.9.2' $local $fixture}) 'reject upstream identity'
Check (Refused {Assert-CoreSmokeResult 'run-blocked' 0 'ok' $local $fixture}) 'guard must deny'
Check (Refused {Assert-CoreSmokeResult 'prepare-blocked' 1 'no such file' $local $fixture}) 'error must be the actual policy denial'
Check (Refused {Assert-CoreSmokeResult 'config' 0 'game_dir : C:\legacy' $local $fixture}) 'reject inherited paths'
Check (Refused {Assert-CoreSmokeResult 'inspect' 0 'file gibberish' $local $fixture}) 'require own x64 PE parse'
$cfg=("game_dir    : (not set)`ncache_dir   : "+$local+"\cache`ndata_dir    : "+$local+"\data")
Assert-CoreSmokeResult 'config' 0 $cfg $local $fixture
Assert-CoreSmokeResult 'version' 0 'vodka 0.0.1' $local $fixture
foreach($denial in 'No authenticated Rebirth release is configured; use its paired launcher','Public launch requires the canonical Rebirth state root'){
    Assert-CoreSmokeResult 'run-blocked' 1 $denial $local $fixture
    Assert-CoreSmokeResult 'prepare-blocked' 1 $denial $local $fixture
    Check (Refused {Assert-CoreSmokeResult 'run-blocked' 0 $denial $local $fixture}) 'denial must exit unsuccessfully'
}
$root=New-DisposableDirectory ([IO.Path]::GetTempPath()) ('rebirth-core-contract-'+[guid]::NewGuid().ToString('N'))
$inputFile=Join-Path $root 'synthetic.txt'
$outputFile=Join-Path $root 'first-copy.txt'
[IO.File]::WriteAllText($inputFile,'synthetic evidence')
$digest=(Get-FileHash -LiteralPath $inputFile -Algorithm SHA256).Hash
Check (Refused {Copy-CoreSmokeInput $inputFile $outputFile ('0'*64)}) 'bad source hash fails before staging'
Check (-not (Test-Path -LiteralPath $outputFile)) 'no output on mismatch'
Copy-CoreSmokeInput $inputFile $outputFile $digest
Check (((Get-FileHash -LiteralPath $outputFile).Hash) -ceq $digest) 'verified output is identical'
Check (Refused {Copy-CoreSmokeInput $inputFile $outputFile $digest}) 'no overwrite of anything already staged'
$info=Get-ChildStartInfo $fixture $root $root $root $root
Check ($info.EnvironmentVariables['LOCALAPPDATA'] -ceq $root -and $info.EnvironmentVariables['USERPROFILE'] -ceq $root) 'child isolated'
Check (-not $info.EnvironmentVariables.ContainsKey('LARP_GAME_DIR') -and -not $info.EnvironmentVariables.ContainsKey('LARP_CACHE_DIR') -and -not $info.EnvironmentVariables.ContainsKey('LARP_LOG_FILE') -and -not $info.EnvironmentVariables.ContainsKey('LARP_MODS_DIR')) 'no game, cache, logging or plugin overrides inherited'
Write-Output "$count core smoke contracts passed."
