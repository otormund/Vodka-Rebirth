$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'playtest.ps1')
$root = Join-Path ([IO.Path]::GetTempPath()) ('rebirth-play-fixture-' + [Guid]::NewGuid().ToString('N'))
$null = New-Item -ItemType Directory -Path $root -ErrorAction Stop
$n = 0
function expect($value,$reason) { if (-not $value) { throw $reason }; $script:n++ }
function refused([ScriptBlock]$Code,[string]$What) { $hit=$false; try { & $Code | Out-Null } catch { $hit=$true }; expect $hit $What }
try {
  $null=New-Item -Path (Join-Path $root 'pack') -ItemType Directory
  $null=New-Item -Path (Join-Path $root 'pack\nvidia-od') -ItemType Directory
  [IO.File]::WriteAllText((Join-Path $root 'pack\a.dxil'),'A')
  [IO.File]::WriteAllText((Join-Path $root 'pack\nvidia-od\b.dxil'),'B')
  $pack=Get-PlayPack (Join-Path $root 'pack')
  $wantLines=(([string](Get-FileHash (Join-Path $root 'pack\a.dxil')).Hash).ToLowerInvariant()+'  a.dxil'+[char]10)+(([string](Get-FileHash (Join-Path $root 'pack\nvidia-od\b.dxil')).Hash).ToLowerInvariant()+'  nvidia-od/b.dxil'+[char]10)
  expect ($pack.Entries.Count -eq 2 -and $pack.Bytes -eq 2) 'Wrong pack count/bytes'
  expect ($pack.Digest -ceq (Get-PlayTextHash $wantLines)) 'Wrong pack recipe/order'
  Assert-PlayPack $pack 2 2 (Get-PlayTextHash $wantLines)
  refused { Assert-PlayPack $pack 1 2 $pack.Digest } 'Bad count accepted'
  refused { Assert-PlayPack $pack 2 2 ('a'*64) } 'Bad digest accepted'
  [IO.File]::WriteAllText((Join-Path $root 'pack\a.dxil'),'C')
  refused { Assert-PlayPack (Get-PlayPack (Join-Path $root 'pack')) 2 2 $pack.Digest } 'Changed file accepted'
  $from=Join-Path $root 'pack\a.dxil'; $dest=Join-Path $root 'copy.bin'
  $hash=(Get-FileHash $from).Hash
  refused { Copy-PlayFile $from $dest ('a'*64) } 'Bad source allowed'
  expect (-not (Test-Path -LiteralPath $dest)) 'Bad source created destination'
  Copy-PlayFile $from $dest $hash
  refused { Copy-PlayFile $from $dest $hash } 'Existing file overwritten'
  Assert-PlayNames (Join-Path $root 'pack') @('a.dxil','nvidia-od')
  [IO.File]::WriteAllText((Join-Path $root 'pack\extra.dll'),'not a real DLL')
  refused { Assert-PlayNames (Join-Path $root 'pack') @('a.dxil','nvidia-od') } 'Unexpected DLL accepted'
  $c=Get-PlayConstants
  refused { Assert-PlayHash $c.LockedSha $c.LockedSha } 'Inspection build accepted'
  refused { Assert-PlayHash 'nope' $c.LockedSha } 'Invalid release hash accepted'
  refused { Assert-PlayHash ('0'*64) $c.LockedSha } 'Zero release hash accepted'
  $fake=[pscustomobject]@{Entries=71411;Bytes=2364115827;InventorySHA256=$c.SeedInventory;SampleSHA256=$c.SeedSample}
  Assert-PlaySeed $fake $c
  $fake.Entries=1
  refused { Assert-PlaySeed $fake $c } 'Bad seed count accepted'
  $fake.Entries=71411; $fake.SampleSHA256='unknown'
  refused { Assert-PlaySeed $fake $c } 'Bad seed sample accepted'
  # Full packaging fixture: minimal DOS/COFF sentinel (not a runnable PE) and a fresh 198-entry local shader set.
  $install=Join-Path $root 'install'
  $null=[IO.Directory]::CreateDirectory((Join-Path $install 'D3D12'))
  $localPack=Join-Path $install 'shader-replace';$null=[IO.Directory]::CreateDirectory((Join-Path $localPack 'nvidia-od'))
  $core=Join-Path $install 'vodka-playtest.exe'
  $pe=[byte[]]::new(256);$pe[0]=77;$pe[1]=90;$pe[60]=128;$pe[128]=80;$pe[129]=69;$pe[132]=100;$pe[133]=134
  [IO.File]::WriteAllBytes($core,$pe)
  $coreHash=(Get-FileHash -LiteralPath $core).Hash
  [IO.File]::WriteAllText((Join-Path $install 'D3D12\D3D12Core.dll'),'synthetic placeholder, not a DLL')
  [IO.File]::WriteAllText((Join-Path $install 'D3D12\LICENSE.txt'),'test fixture')
  for($i=0;$i -lt 198;$i++){
    $f=[IO.File]::Create((Join-Path $localPack ($i.ToString('000')+'.dxil')))
    try {if ($i -eq 0){$f.SetLength(6971337)}} finally {$f.Dispose()}
  }
  $fixtureC=[pscustomobject]@{LockedSha=$c.LockedSha;Agility=(Get-FileHash (Join-Path $install 'D3D12\D3D12Core.dll')).Hash;License=(Get-FileHash (Join-Path $install 'D3D12\LICENSE.txt')).Hash;Pack=(Get-PlayPack $localPack).Digest}
  $vendor=Join-Path $root 'vendor'
  $dlls=[ordered]@{'dlss\nvngx_dlss.dll'='test-nvidia';'xess\libxess.dll'='test-intel'}
  $pins=[ordered]@{}
  foreach($rel in $dlls.Keys){
    $path=Join-Path $vendor $rel
    $null=[IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($path))
    [IO.File]::WriteAllText($path,$dlls[$rel])
    $pins[$rel]=(Get-FileHash -LiteralPath $path).Hash
  }
  $fgDlls=[ordered]@{
    'streamline\nvngx_dlssg.dll'='test-dlss-g';'streamline\sl.common.dll'='test-common'
    'streamline\sl.dlss_g.dll'='test-sl-dlss-g';'streamline\sl.interposer.dll'='test-interposer'
    'streamline\sl.pcl.dll'='test-pcl';'streamline\sl.reflex.dll'='test-reflex'
    'xess\libxess_fg.dll'='test-xess-fg';'xess\libxell.dll'='test-xell'
  }
  $fgPins=[ordered]@{}
  foreach($rel in $fgDlls.Keys){
    $path=Join-Path $vendor $rel
    $null=[IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($path))
    [IO.File]::WriteAllText($path,$fgDlls[$rel])
    $fgPins[$rel]=(Get-FileHash -LiteralPath $path).Hash
  }
  [IO.File]::WriteAllText((Join-Path $vendor 'dlss\nvngx_dlssd.dll'),'not approved')
  [IO.File]::WriteAllText((Join-Path $vendor 'streamline\unapproved.dll'),'not approved')
  $fixtureC | Add-Member NoteProperty SrHashes $pins
  $fixtureC | Add-Member NoteProperty FgHashes $fgPins
  $pe[200]=4;$srFixture=Join-Path $root 'sr-only.exe'
  [IO.File]::WriteAllBytes($srFixture,$pe);$srHash=(Get-FileHash -LiteralPath $srFixture).Hash
  $fixtureC | Add-Member NoteProperty SrSha $srHash
  $fullPins=Get-PlayLibraries $fixtureC
  $fresh=Join-Path $root 'fresh';$null=[IO.Directory]::CreateDirectory($fresh)
  Copy-PlayLibraries $vendor $fresh $fullPins
  Assert-PlayLibraries $fresh $fullPins
  expect ($fullPins.Count -eq 10) 'Full SR/FG manifest must have exactly the expected DLLs'
  expect (-not(Test-Path -LiteralPath (Join-Path $fresh 'streamline\unapproved.dll'))) 'Fresh install imported unapproved DLL'
  $fixtureC | Add-Member NoteProperty LegacySha $coreHash
  refused {Assert-PlayInstall $install $coreHash $fixtureC} 'New run allowed a legacy install'
  Assert-PlayInstall $install $coreHash $fixtureC -Legacy
  expect $true 'Fixture install not verified'
  $umd=Join-Path $install 'NVIDIA Corporation\umdlogs'
  $null=[IO.Directory]::CreateDirectory($umd)
  Assert-PlayInstall $install $coreHash $fixtureC -Legacy
  expect $true 'Known empty NVIDIA directory rejected'
  [IO.File]::WriteAllText((Join-Path $umd 'unknown.dll'),'invalid')
  refused {Assert-PlayInstall $install $coreHash $fixtureC -Legacy} 'Driver directory accepted executable contents'
  [IO.File]::Delete((Join-Path $umd 'unknown.dll'))
  [IO.Directory]::Delete($umd)
  [IO.File]::WriteAllText($umd,'not a directory')
  refused {Assert-PlayInstall $install $coreHash $fixtureC -Legacy} 'Driver directory accepted a file'
  [IO.File]::Delete($umd)
  $null=[IO.Directory]::CreateDirectory($umd)
  $extraDriver=Join-Path $install 'NVIDIA Corporation\extra'
  $null=[IO.Directory]::CreateDirectory($extraDriver)
  refused {Assert-PlayInstall $install $coreHash $fixtureC -Legacy} 'Driver directory accepted extra subdirectory'
  [IO.Directory]::Delete($extraDriver)
  [IO.Directory]::Delete($umd)
  $null=New-Item -ItemType Junction -Path $umd -Target $fresh
  refused {Assert-PlayInstall $install $coreHash $fixtureC -Legacy} 'Driver directory accepted junction'
  [IO.Directory]::Delete($umd)
  $null=[IO.Directory]::CreateDirectory($umd)
  refused { Assert-PlayInstall $install ('b'*64) $fixtureC } 'Unpinned fixture binary accepted'
  [IO.File]::WriteAllText((Join-Path $install 'D3D12\LICENSE.txt'),'modified')
  refused { Assert-PlayInstall $install $coreHash $fixtureC -Legacy } 'Mutated runtime accepted'
  $null=[IO.Directory]::CreateDirectory((Join-Path $install 'mods'))
  refused { Assert-PlayInstall $install $coreHash $fixtureC -Legacy } 'Extra loader root accepted'

  # Browser/network/game are not used. Inspect only the proposed child process start object.
  $t=Join-Path $root 'title'; $null=[IO.Directory]::CreateDirectory($t)
  [IO.File]::WriteAllText((Join-Path $t 'game_scarlett_master.exe'),'not executable')
  $p=Join-Path $root 'state'; $null=[IO.Directory]::CreateDirectory($p)
  $project=Join-Path $root 'project';$null=[IO.Directory]::CreateDirectory($project)
  expect ((Assert-PlayLocalTitle $t $p $project) -ieq $t) 'Valid title path refused'
  refused { Assert-PlayLocalTitle ($t+'\..\title') $p $project } 'Traversal accepted'
  refused { Assert-PlayLocalTitle $t $root $project } 'Profile parent overlap accepted'
  refused { Assert-PlayLocalTitle $t $p $t } 'Project overlap accepted'
  refused { Assert-PlayLocalTitle '' $p $project } 'Missing title accepted'
  refused { Assert-PlayRisk $false } 'Silent risk acceptance'
  $env:LARP_RESOLUTION='3840x2160'
  $env:LARP_DATA_DIR='not-allowed'
  $env:LARP_DLSS='not-allowed'
  $env:LARP_DLSS_PATH='arbitrary-parent-path'
  $session=Join-Path $root 'session'
  expect ((Get-PlaySystemDrive 'd:\Windows') -ceq 'D:') 'Drive was hardcoded or not canonicalized'
  foreach($invalid in @('C:Windows','C:','\Windows','\\server\share','\\?\C:\Windows','')){
    refused {Get-PlaySystemDrive $invalid} 'Non-absolute or non-local Windows directory accepted'
  }
  $windows=[Environment]::GetFolderPath('Windows')
  $expectedDrive=[IO.Path]::GetPathRoot($windows).Substring(0,2).ToUpperInvariant()
  $originalDrive=$env:SystemDrive;$originalProgramData=$env:ProgramData;$originalAllUsers=$env:ALLUSERSPROFILE
  try {
    $env:SystemDrive=if($expectedDrive -eq 'Z:'){'Y:'}else{'Z:'}
    $env:ProgramData='do-not-forward-parent-programdata';$env:ALLUSERSPROFILE='do-not-forward-parent-allusersprofile'
    $psi=Get-PlayStartInfo $install $session $t
    expect ($psi.EnvironmentVariables['SYSTEMDRIVE'] -ceq $expectedDrive) 'Wrong or missing derived SystemDrive (parent value must be ignored)'
    expect (-not $psi.EnvironmentVariables.ContainsKey('ProgramData') -and -not $psi.EnvironmentVariables.ContainsKey('ALLUSERSPROFILE')) 'Unlisted global paths inherited'
  } finally {
    $env:SystemDrive=$originalDrive;$env:ProgramData=$originalProgramData;$env:ALLUSERSPROFILE=$originalAllUsers
  }
  # Opt-in diagnostics are fixed and local to the child. Ambient values,
  # alternate logging knobs and the fixed CLI are not forwarded.
  $oldDetail=$env:LARP_LOG_HITCH_DETAIL;$oldThin=$env:LARP_THIN_TRACE_MS;$oldHitch=$env:LARP_HITCH_MS
  try {
    $env:LARP_LOG_HITCH_DETAIL='99';$env:LARP_THIN_TRACE_MS='9999';$env:LARP_HITCH_MS='0'
    $normal=Get-PlayStartInfo $install $session $t
    expect ($normal.EnvironmentVariables.Count -eq 12 -and -not $normal.EnvironmentVariables.ContainsKey('LARP_LOG_HITCH_DETAIL') -and -not $normal.EnvironmentVariables.ContainsKey('LARP_THIN_TRACE_MS')) 'Unrequested diagnostics inherited'
    $diag=Get-PlayStartInfo $install $session $t '' $true
    expect ($diag.EnvironmentVariables.Count -eq 14 -and $diag.EnvironmentVariables['LARP_LOG_HITCH_DETAIL'] -ceq '1' -and $diag.EnvironmentVariables['LARP_THIN_TRACE_MS'] -ceq '10') 'Exact diagnostic pair not passed'
    expect (-not $diag.EnvironmentVariables.ContainsKey('LARP_HITCH_MS') -and $diag.Arguments -ceq $normal.Arguments) 'Unexpected diagnostics override or CLI argument'
    foreach($key in $normal.EnvironmentVariables.Keys){expect ($normal.EnvironmentVariables[$key] -ceq $diag.EnvironmentVariables[$key]) "Diagnostics changed $key"}
    $sizedDiag=Get-PlayStartInfo $install $session $t '1280x720' $true
    expect ($sizedDiag.EnvironmentVariables.Count -eq 15 -and $sizedDiag.EnvironmentVariables['LARP_RESOLUTION'] -ceq '1280x720' -and $sizedDiag.EnvironmentVariables['LARP_LOG_HITCH_DETAIL'] -ceq '1' -and $sizedDiag.EnvironmentVariables['LARP_THIN_TRACE_MS'] -ceq '10') 'Resolution plus diagnostics not passed'
    expect ($env:LARP_LOG_HITCH_DETAIL -ceq '99' -and $env:LARP_THIN_TRACE_MS -ceq '9999') 'Parent diagnostics environment modified'
  } finally {
    $env:LARP_LOG_HITCH_DETAIL=$oldDetail;$env:LARP_THIN_TRACE_MS=$oldThin;$env:LARP_HITCH_MS=$oldHitch
  }
  Assert-PlayFrameTimeDiagnostics 'Run' $true
  Assert-PlayFrameTimeDiagnostics 'Plan' $false
  foreach($action in @('Plan','StageOnly','Verify','UpdateCandidate','RunOffline')){
    refused {Assert-PlayFrameTimeDiagnostics $action $true} "Diagnostics accepted for $action"
  }
  # Exercise actual script binding on the harmless Plan path and on Run with
  # the risk switch absent (refused before accessing the title or launching).
  $startScript=Join-Path $PSScriptRoot 'playtest.ps1'
  $planReason=$null
  try {& $startScript -Action Plan -FrameTimeDiagnostics | Out-Null} catch {$planReason=$_.Exception.Message}
  expect ($planReason -eq 'FrameTimeDiagnostics applies only to Run.') 'Plan did not refuse the diagnostic switch at dispatch'
  $runReason=$null
  try {& $startScript -Action Run -FrameTimeDiagnostics | Out-Null} catch {$runReason=$_.Exception.Message}
  expect ($runReason -like 'Run requires explicit -AcceptLocalRisk*') 'Diagnostic switch bypassed risk confirmation or failed parameter binding'
  # The 16T A/B is an explicit fixed opt-in, not a parent environment
  # passthrough or a new worker/priority override. Diagnostics stay separate.
  $oldCap=$env:LARP_THIN_CAP_16T;$oldThreads=$env:LARP_THIN_THREADS;$oldCores=$env:LARP_THIN_CORES
  try {
    $env:LARP_THIN_CAP_16T='1';$env:LARP_THIN_THREADS='99';$env:LARP_THIN_CORES='fast'
    $baseline=Get-PlayStartInfo $install $session $t
    expect ($baseline.EnvironmentVariables.Count -eq 12 -and -not $baseline.EnvironmentVariables.ContainsKey('LARP_THIN_CAP_16T')) 'Unrequested 16T cap inherited'
    $diagOnly=Get-PlayStartInfo $install $session $t '' $true
    expect ($diagOnly.EnvironmentVariables.Count -eq 14 -and -not $diagOnly.EnvironmentVariables.ContainsKey('LARP_THIN_CAP_16T') -and $diagOnly.EnvironmentVariables['LARP_LOG_HITCH_DETAIL'] -ceq '1' -and $diagOnly.EnvironmentVariables['LARP_THIN_TRACE_MS'] -ceq '10') 'Standalone diagnostics changed'
    $env:LARP_THIN_CAP_16T='bad-parent-value'
    $capped=Get-PlayStartInfo $install $session $t '' $false $true
    expect ($capped.EnvironmentVariables.Count -eq 13 -and $capped.EnvironmentVariables['LARP_THIN_CAP_16T'] -ceq '1') 'Exact 16T cap not passed'
    expect (-not $capped.EnvironmentVariables.ContainsKey('LARP_THIN_THREADS') -and -not $capped.EnvironmentVariables.ContainsKey('LARP_THIN_CORES')) 'Generic worker overrides inherited'
    expect (-not $capped.EnvironmentVariables.ContainsKey('LARP_THIN_TRACE_MS') -and -not $capped.EnvironmentVariables.ContainsKey('LARP_LOG_HITCH_DETAIL')) 'A/B contaminated by diagnostics'
    expect ($capped.Arguments -ceq $baseline.Arguments) '16T cap changed the fixed CLI'
    foreach($key in $baseline.EnvironmentVariables.Keys){expect ($baseline.EnvironmentVariables[$key] -ceq $capped.EnvironmentVariables[$key]) "16T cap changed $key"}
    $sizedCap=Get-PlayStartInfo $install $session $t '1280x720' $false $true
    expect ($sizedCap.EnvironmentVariables.Count -eq 14 -and $sizedCap.EnvironmentVariables['LARP_RESOLUTION'] -ceq '1280x720' -and $sizedCap.EnvironmentVariables['LARP_THIN_CAP_16T'] -ceq '1') 'Resolution plus 16T cap not passed'
    expect ($env:LARP_THIN_CAP_16T -ceq 'bad-parent-value') 'Parent 16T cap environment modified'
    refused {Get-PlayStartInfo $install $session $t '' $true $true} 'Combined diagnostics and 16T cap accepted'
  } finally {
    $env:LARP_THIN_CAP_16T=$oldCap;$env:LARP_THIN_THREADS=$oldThreads;$env:LARP_THIN_CORES=$oldCores
  }
  Assert-PlayThinCap16T 'Run' $true $false
  Assert-PlayThinCap16T 'Plan' $false $false
  foreach($action in @('Plan','StageOnly','Verify','UpdateCandidate','RunOffline')){
    refused {Assert-PlayThinCap16T $action $true $false} "16T cap accepted for $action"
  }
  refused {Assert-PlayThinCap16T 'Run' $true $true} 'Combined 16T cap and diagnostics accepted'
  # Actual script binding: these paths must stop before touching the title
  # (Plan, mutually exclusive flags, or absence of AcceptLocalRisk).
  $planCapReason=$null
  try {& $startScript -Action Plan -ThinCap16T | Out-Null} catch {$planCapReason=$_.Exception.Message}
  expect ($planCapReason -eq 'ThinCap16T applies only to Run.') 'Plan did not refuse 16T cap at dispatch'
  $combinedReason=$null
  try {& $startScript -Action Run -ThinCap16T -FrameTimeDiagnostics | Out-Null} catch {$combinedReason=$_.Exception.Message}
  expect ($combinedReason -eq 'ThinCap16T cannot be combined with FrameTimeDiagnostics.') 'Run accepted conflicting A/B and diagnostic switches'
  $runCapReason=$null
  try {& $startScript -Action Run -ThinCap16T | Out-Null} catch {$runCapReason=$_.Exception.Message}
  expect ($runCapReason -like 'Run requires explicit -AcceptLocalRisk*') '16T cap bypassed risk confirmation or failed parameter binding'
  expect (-not $psi.EnvironmentVariables.ContainsKey('LARP_RESOLUTION')) 'Unrequested parent resolution inherited'
  foreach($native in @('1280x720','1664x936','1920x1080','2560x1440','3840x2160')){
    $sized=Get-PlayStartInfo $install $session $t $native
    expect ($sized.EnvironmentVariables['LARP_RESOLUTION'] -ceq $native -and $sized.EnvironmentVariables.Count -eq 13) 'Explicit native resolution not passed'
    expect ($sized.Arguments -ceq $psi.Arguments) 'Resolution changed the fixed CLI'
  }
  foreach($bad in @('1280X720','1600x900','720p','1280x720 ')){
    refused {Get-PlayStartInfo $install $session $t $bad} 'Non-native or malformed output accepted'
  }
  expect ($psi.FileName -eq (Join-Path $install 'vodka-playtest.exe')) 'Wrong child binary'
  expect ($psi.Arguments -eq ('internal-playtest --game-dir "'+$t+'"')) 'Unexpected CLI forwarding'
  expect ($psi.WorkingDirectory -eq $install -and -not $psi.UseShellExecute -and -not $psi.CreateNoWindow) 'Wrong interactive child setup'
  expect ($psi.EnvironmentVariables.Count -eq 12 -and -not $psi.EnvironmentVariables.ContainsKey('LARP_DATA_DIR') -and -not $psi.EnvironmentVariables.ContainsKey('LARP_DLSS')) 'Inherited environment'
  expect ($psi.EnvironmentVariables['LARP_NO_MODS'] -eq '1' -and $psi.EnvironmentVariables['LARP_UPSCALER'] -eq 'on' -and $psi.EnvironmentVariables['LARP_DLSS_PATH'] -eq (Join-Path $install 'dlss')) 'Wrong SR launch configuration'
  expect ($psi.EnvironmentVariables['TEMP'] -eq (Join-Path $session 'Temp') -and $psi.EnvironmentVariables['TMP'] -eq (Join-Path $session 'Temp') -and $psi.EnvironmentVariables['LOCALAPPDATA'] -eq (Join-Path $session 'Local')) 'Wrong storage roots'
  refused { Get-PlayStartInfo $install $session ($t+'" --bad') } 'Argument injection accepted'
  $meta=Join-Path $root 'meta';$null=[IO.Directory]::CreateDirectory($meta)
  $ordinary=Join-Path $meta 'ordinary.txt';[IO.File]::WriteAllText($ordinary,'x')
  Assert-PlayTree $meta
  expect $true 'Regular tree denied'
  $null=New-Item -ItemType HardLink -Path (Join-Path $meta 'alias.txt') -Target $ordinary
  refused { Assert-PlayTree $meta } 'Hardlinked private data accepted'
  # Receipt validation is separate from checking the already pinned package.
  $receipt=Join-Path $p 'stage-receipt.json'
  [IO.File]::WriteAllText($receipt,(@{schema='rebirth-playtest/1';coreSha256=$coreHash;title=$t;seedEntries=71411;seedBytes=2364115827}|ConvertTo-Json -Compress))
  expect ((Get-PlayReceipt $p $coreHash).title -ieq $t) 'Valid receipt not read'
  refused { Get-PlayReceipt $p ('b'*64) } 'Receipt for wrong candidate accepted'
  # Candidate replacement transaction: fake PE data, never execute, no actual profile.
  [IO.File]::WriteAllText((Join-Path $install 'D3D12\LICENSE.txt'),'test fixture')
  [IO.Directory]::Delete((Join-Path $install 'mods'),$false)
  $null=[IO.Directory]::CreateDirectory((Join-Path $p 'session\Temp'))
  $null=[IO.Directory]::CreateDirectory((Join-Path $p 'session\Roaming'))
  $null=[IO.Directory]::CreateDirectory((Join-Path $p 'session\Local\app.otormund.vodkarebirth\data'))
  $null=[IO.Directory]::CreateDirectory((Join-Path $p 'session\Local\app.otormund.vodkarebirth\cache\shaders'))
  $sentinel=Join-Path $p 'session\Local\app.otormund.vodkarebirth\cache\shaders\dummy'
  $save=Join-Path $p 'session\Local\app.otormund.vodkarebirth\data\dummy'
  [IO.File]::WriteAllText($sentinel,'private cache');[IO.File]::WriteAllText($save,'private save')
  $cacheBefore=(Get-FileHash -LiteralPath $sentinel).Hash;$saveBefore=(Get-FileHash -LiteralPath $save).Hash
  $cacheMtime=[IO.File]::GetLastWriteTimeUtc($sentinel);$saveMtime=[IO.File]::GetLastWriteTimeUtc($save)
  [IO.Directory]::Move($install,(Join-Path $p 'install'))
  $live=Join-Path $p 'install\vodka-playtest.exe'
  $buildDir=Join-Path $root 'build';$null=[IO.Directory]::CreateDirectory($buildDir)
  $build=Join-Path $buildDir 'vodka-playtest.exe'; $pe[200]=5;[IO.File]::WriteAllBytes($build,$pe)
  $newHash=(Get-FileHash -LiteralPath $build).Hash
  Assert-PlayUpdateIdle @([pscustomobject]@{ProcessName='vodka'},[pscustomobject]@{ProcessName='vodka-launcher'})
  expect $true 'Original VODKA should not block candidate update'
  refused { Assert-PlayUpdateIdle @([pscustomobject]@{ProcessName='vodka-playtest'}) } 'Active Rebirth runner accepted'
  $sessionLockPath=Join-Path $p 'session\playtest.lock'
  expect ($null -eq (Get-PlayUpdateLock $p) -and -not (Test-Path -LiteralPath $sessionLockPath)) 'Idle check creates a session file'
  [IO.File]::WriteAllBytes($sessionLockPath,[byte[]]::new(0))
  $held=[IO.File]::Open($sessionLockPath,'Open','ReadWrite','None')
  try {refused { Get-PlayUpdateLock $p } 'Active native lock accepted'} finally {$held.Dispose()}
  $lockMtime=[IO.File]::GetLastWriteTimeUtc($sessionLockPath)
  # Inject the original process list during update fixture exercises; never start a host process.
  function Assert-PlayUpdateIdle {}
  refused { Update-PlayCandidate $p $build ('b'*64) $newHash $fixtureC $t } 'Wrong old build accepted'
  refused { Update-PlayCandidate $p $build $coreHash ('b'*64) $fixtureC $t } 'Wrong new build accepted'
  refused { Update-PlayCandidate $p $build $coreHash $newHash $fixtureC $project } 'Changed staged title accepted'
  $intel=Join-Path $vendor 'xess\libxess.dll'
  [IO.File]::WriteAllText($intel,'wrong vendor build')
  refused {Update-PlayCandidate $p $build $coreHash $newHash $fixtureC $t $vendor} 'Unpinned vendor binary accepted'
  [IO.File]::WriteAllText($intel,'test-intel')
  expect (-not(Test-Path -LiteralPath (Join-Path $p 'install\dlss'))) 'Failed preflight modified install'
  $lock=[IO.File]::Open($receipt,'Open','Read','Read')
  try {refused {Update-PlayCandidate $p $build $coreHash $newHash $fixtureC $t $vendor} 'Locked legacy receipt accepted'} finally {$lock.Dispose()}
  Assert-PlayNames (Join-Path $p 'install') @('D3D12','shader-replace','vodka-playtest.exe','NVIDIA Corporation')
  expect ((Get-FileHash -LiteralPath $live).Hash -eq $coreHash) 'Failed legacy migration changed runner'
  $result=Update-PlayCandidate $p $build $coreHash $newHash $fixtureC $t $vendor
  foreach($rel in $fullPins.Keys){expect ((Get-FileHash -LiteralPath (Join-Path $p ('install\'+$rel))).Hash -eq $fullPins[$rel]) 'Missing staged SR/FG library'}
  expect (-not(Test-Path -LiteralPath (Join-Path $p 'install\dlss\nvngx_dlssd.dll'))) 'Unrequested ray-reconstruction library imported'
  expect (-not(Test-Path -LiteralPath (Join-Path $p 'install\streamline\unapproved.dll'))) 'Unrequested Streamline library imported'
  $stagedIntel=Join-Path $p 'install\xess\libxess.dll'
  [IO.File]::WriteAllText($stagedIntel,'wrong staged build')
  refused {Assert-PlayInstall (Join-Path $p 'install') $newHash $fixtureC} 'Staged vendor fingerprint mismatch ignored'
  [IO.File]::WriteAllText($stagedIntel,'test-intel')
  expect ((Get-FileHash -LiteralPath $live).Hash -eq $newHash) 'New binary not installed'
  expect ((Get-PlayReceipt $p $newHash).title -ieq $t) 'New receipt not published'
  expect ((Get-FileHash -LiteralPath (Join-Path $result.Backup 'previous\vodka-playtest.exe')).Hash -eq $coreHash) 'Verified old binary not backed up'
  expect ((Get-PlayReceipt (Join-Path $result.Backup 'previous') $coreHash).title -ieq $t) 'Previous receipt backup invalid'
  expect ($result.SessionFilesWritten -eq 0 -and $result.CacheFilesWritten -eq 0 -and -not $result.GameStarted) 'Update result exceeded scope'
  $pe[200]=8;[IO.File]::WriteAllBytes($build,$pe);$laterHash=(Get-FileHash -LiteralPath $build).Hash
  $lock=[IO.File]::Open($receipt,'Open','Read','Read') # no delete-share: second file replacement fails after the first
  try {refused {Update-PlayCandidate $p $build $newHash $laterHash $fixtureC $t} 'Locked receipt accepted'} finally {$lock.Dispose()}
  $null=Assert-PlaySession $p $newHash $fixtureC
  expect ([bool]@(Get-ChildItem -LiteralPath $root -Filter 'playtest-update-*' | Where-Object {Test-Path -LiteralPath (Join-Path $_.FullName 'failed-vodka-playtest.exe')}).Count) 'Did not reach real executable rollback'
  # Independently simulate upgrade from the previous SR-only release; leave existing SR DLLs unchanged.
  $fgArchived=Join-Path $root 'fg-archive';$null=[IO.Directory]::CreateDirectory($fgArchived)
  $stagedRoot=Join-Path $p 'install'
  [IO.Directory]::Move((Join-Path $stagedRoot 'streamline'),(Join-Path $fgArchived 'streamline'))
  foreach($rel in @('libxess_fg.dll','libxell.dll')){[IO.File]::Move((Join-Path $stagedRoot ('xess\'+$rel)),(Join-Path $fgArchived $rel))}
  [IO.File]::Copy($srFixture,$live,$true)
  [IO.File]::WriteAllText($receipt,(@{schema='rebirth-playtest/1';coreSha256=$srHash;title=$t;seedEntries=71411;seedBytes=2364115827}|ConvertTo-Json -Compress))
  $srTimes=@{}
  foreach($rel in $pins.Keys){$srTimes[$rel]=[IO.File]::GetLastWriteTimeUtc((Join-Path $stagedRoot $rel))}
  $null=Assert-PlaySession $p $srHash $fixtureC -SrOnly
  refused {Assert-PlaySession $p $srHash $fixtureC} 'Prior SR runner accepted by normal verify'
  # Migration must not consult the original SR DLLs again.
  [IO.File]::WriteAllText($intel,'invalid original SR must be ignored')
  $fgIntel=Join-Path $vendor 'xess\libxess_fg.dll'
  [IO.File]::WriteAllText($fgIntel,'wrong vendor FG')
  refused {Update-PlayCandidate $p $build $srHash $laterHash $fixtureC $t $vendor} 'Wrong FG fingerprint accepted'
  [IO.File]::WriteAllText($fgIntel,$fgDlls['xess\libxess_fg.dll'])
  $lock=[IO.File]::Open($receipt,'Open','Read','Read')
  try {refused {Update-PlayCandidate $p $build $srHash $laterHash $fixtureC $t $vendor} 'Locked SR receipt accepted'} finally {$lock.Dispose()}
  $null=Assert-PlaySession $p $srHash $fixtureC -SrOnly
  expect (-not(Test-Path -LiteralPath (Join-Path $stagedRoot 'streamline'))) 'Failed FG migration retained Streamline'
  expect (-not(Test-Path -LiteralPath (Join-Path $stagedRoot 'xess\libxess_fg.dll'))) 'Failed FG migration retained XeFG'
  $srResult=Update-PlayCandidate $p $build $srHash $laterHash $fixtureC $t $vendor
  $null=Assert-PlaySession $p $laterHash $fixtureC
  foreach($rel in $pins.Keys){expect ([IO.File]::GetLastWriteTimeUtc((Join-Path $stagedRoot $rel)) -eq $srTimes[$rel]) 'Migration rewrote existing SR DLL'}
  expect ($srResult.CacheFilesWritten -eq 0 -and $srResult.SessionFilesWritten -eq 0) 'FG migration changed cache or saves'
  expect ((Get-FileHash -LiteralPath $sentinel).Hash -eq $cacheBefore -and [IO.File]::GetLastWriteTimeUtc($sentinel) -eq $cacheMtime) 'Private cache changed'
  expect ((Get-FileHash -LiteralPath $save).Hash -eq $saveBefore -and [IO.File]::GetLastWriteTimeUtc($save) -eq $saveMtime) 'Private save changed'
  expect ((Get-Item -LiteralPath $sessionLockPath).Length -eq 0 -and [IO.File]::GetLastWriteTimeUtc($sessionLockPath) -eq $lockMtime) 'Existing session lock changed'
  "PASS: $n playtest staging/start/update contract assertions; dummy files only; no child executed."
} finally {
  $parent=[IO.Path]::GetFullPath([IO.Path]::GetTempPath()).TrimEnd('\')
  $full=[IO.Path]::GetFullPath($root)
  if ([IO.Path]::GetDirectoryName($full) -ieq $parent -and [IO.Path]::GetFileName($full) -match '^rebirth-play-fixture-[0-9a-f]{32}$') {
    [IO.Directory]::Delete($full,$true)
  }
}
