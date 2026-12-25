# Synthetic preflight contracts only: never starts a process, a WSB or WebView.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'smoke-launcher.ps1')
$count = 0
function Check($Value,[string]$Message) {
    if (-not $Value) { throw "FAIL: $Message" }
    $script:count++
}
function Refused([scriptblock]$Code) {
    try { & $Code | Out-Null } catch { return $true }
    return $false
}
$root = New-DisposableDirectory ([IO.Path]::GetTempPath()) ('rebirth-smoke-contract-' + [guid]::NewGuid().ToString('N'))
$inDir = New-DisposableDirectory $root 'input'
$outDir = New-DisposableDirectory $root 'results'
Check (Refused { New-DisposableDirectory $root 'input' }) 'must not reuse existing staging'
Check (Refused { New-DisposableDirectory $root '..' }) 'reject parent reference'
$fake = Join-Path $inDir 'fixture.exe'
$binary = [byte[]]::new(96)
$binary[0]=77; $binary[1]=90; $binary[60]=64; $binary[64]=80; $binary[65]=69; $binary[68]=100; $binary[69]=134
[IO.File]::WriteAllBytes($fake,$binary)
$sha = (Get-FileHash -LiteralPath $fake -Algorithm SHA256).Hash
Check ((Assert-Artifact $fake $sha) -eq $sha) 'read a matching synthetic PE header'
Check (Refused { Assert-Artifact $fake ('0'*64) }) 'reject changed binaries'
Check (Refused { Assert-Artifact $fake 'notashasum' }) 'reject missing/invalid fingerprint'
$binary[69]=1
[IO.File]::WriteAllBytes($fake,$binary)
$bad = (Get-FileHash -LiteralPath $fake -Algorithm SHA256).Hash
Check (Refused { Assert-Artifact $fake $bad }) 'reject non-x64 PE'
[xml]$wsb = Get-SandboxConfig $inDir $outDir $sha
Check ($wsb.Configuration.Networking -eq 'Disable') 'network disabled'
Check ($wsb.Configuration.ClipboardRedirection -eq 'Disable') 'no clipboard sharing'
$mounts = @($wsb.Configuration.MappedFolders.MappedFolder)
Check ($mounts.Count -eq 2 -and $mounts[0].HostFolder -eq $inDir -and $mounts[0].ReadOnly -eq 'true' -and $mounts[1].HostFolder -eq $outDir -and $mounts[1].ReadOnly -eq 'false') 'only isolated staging and empty results mapped'
Check ($wsb.Configuration.LogonCommand.Command -match [regex]::Escape($sha)) 'guest pinned to original fingerprint'
Check (Refused { Get-SandboxConfig $inDir $inDir $sha }) 'input cannot be writable'
$report = Join-Path $outDir 'result.json'
Save-NewJson $report @{status='fixture'}
Check (Refused { Save-NewJson $report @{status='replacement'} }) 'cannot overwrite result'
Check ((Get-Content -LiteralPath $report -Raw | ConvertFrom-Json).status -eq 'fixture') 'preserve result'
$si = Get-ChildStartInfo $fake $root $inDir $outDir $root
Check ($si.UseShellExecute -eq $false -and $si.Arguments -eq '' -and $si.WorkingDirectory -eq $root) 'no runner/quickplay arguments and dedicated working directory'
Check ($si.EnvironmentVariables['LOCALAPPDATA'] -eq $inDir -and $si.EnvironmentVariables['USERPROFILE'] -eq $root -and $si.EnvironmentVariables['TEMP'] -eq $root -and $si.EnvironmentVariables['APPDATA'] -eq $outDir) 'temporary child profile and cache'
Check ($si.EnvironmentVariables['WEBVIEW2_USER_DATA_FOLDER'] -eq (Join-Path $inDir 'app.otormund.vodkarebirth\webview')) 'app-owned WV2 profile'
$envNames = @($si.EnvironmentVariables.Keys)
Check (-not ($envNames -match '^(LARP_|VODKA_|TAURI_)')) 'no inherited launcher or runner overrides'
$desktop = New-DisposableDirectory $root 'desktop'
$appLocal = New-DisposableDirectory $root 'app-local'
$original = @(Get-PortFingerprint $desktop $appLocal)
Check (@($original | Where-Object {$_.exists}).Count -eq 0) 'absent legacy roots reported, never created'
$v = New-DisposableDirectory $desktop 'VODKA'
$m = New-DisposableDirectory $v 'mods'
[IO.File]::WriteAllText((Join-Path $m 'fixture.ini'),'alpha')
[IO.File]::WriteAllText((Join-Path $m 'fixture.png'),'not real media')
$first = @(Get-PortFingerprint $desktop $appLocal)
$modsRecord = $first | Where-Object {$_.scope -eq 'VODKA mods'}
Check ($modsRecord.contentHashed -eq 1 -and $modsRecord.metadataOnly -eq 1) 'records contents of settings and metadata of media'
[IO.File]::WriteAllText((Join-Path $m 'fixture.ini'),'bravo')
$second = @(Get-PortFingerprint $desktop $appLocal)
Check (($second | Where-Object {$_.scope -eq 'VODKA mods'}).digest -ne $modsRecord.digest) 'detect changed settings without disclosing them'
$c = New-DisposableDirectory $v 'cache'
[IO.File]::WriteAllText((Join-Path $c 'shader.bin'),'fixture')
$third = @(Get-PortFingerprint $desktop $appLocal)
Check (($second | ConvertTo-Json -Compress) -ceq ($third | ConvertTo-Json -Compress)) 'skip unrequested shader caches'
$legacyTitle = New-FakeLegacySave $appLocal
$legacyFingerprint = Get-LegacyRootDigest 'synthetic previous title save' $legacyTitle 'save'
Check ($legacyFingerprint.files -eq 2 -and $legacyFingerprint.contentHashed -eq 2) 'old candidate path populated by synthetic save layout'
$rebirthBase = New-DisposableDirectory $appLocal 'app.otormund.vodkarebirth'
Check (Assert-LegacySaveNotAdopted $rebirthBase $legacyTitle $legacyFingerprint) 'previous save intact; new profile blank'
$d = New-DisposableDirectory $rebirthBase 'data'
$configFile=Join-Path $rebirthBase 'launcher-config.json'
Save-NewJson $configFile @{paths=@{dataDir=(Join-Path $appLocal 'larp\data')}}
Check (Refused {Assert-LegacySaveNotAdopted $rebirthBase $legacyTitle $legacyFingerprint}) 'reject configuration adopting older-port profile'
[IO.File]::WriteAllText($configFile,(@{paths=@{dataDir=$d}} | ConvertTo-Json -Compress))
Check (Assert-LegacySaveNotAdopted $rebirthBase $legacyTitle $legacyFingerprint) 'allow explicit isolated profile in persisted config'
$t = New-DisposableDirectory $d '7952987A'
[IO.File]::WriteAllText((Join-Path $t 'save'),'would-be imported data')
Check (Refused {Assert-LegacySaveNotAdopted $rebirthBase $legacyTitle $legacyFingerprint}) 'reject any copied title payload'
$loop=[pscustomobject]@{OperationalStatus='Up';NetworkInterfaceType='Loopback'}
$off=[pscustomobject]@{OperationalStatus='Down';NetworkInterfaceType='Wireless80211'}
$online=[pscustomobject]@{OperationalStatus='Up';NetworkInterfaceType='Ethernet'}
Check (-not (Refused { Assert-OfflineAdapters @($loop,$off) })) 'accept loopback-only active interfaces'
Check (Refused { Assert-OfflineAdapters @($loop,$online) }) 'refuse any up non-loopback interface'
Check (Refused { Assert-OfflineAdapters @() }) 'refuse unavailable adapter evidence'
Write-Output "$count synthetic smoke checks passed; no application launched."
