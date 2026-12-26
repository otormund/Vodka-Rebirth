# Windows PowerShell 5.1+; does not provision software or change network adapters.
[CmdletBinding()]param(
    [ValidateSet('Plan','StageOnly','HostOffline')][string]$Action='Plan',
    [string]$CoreSha256,
    [switch]$IncludeAgility
)
Set-StrictMode -Version Latest
$ErrorActionPreference='Stop'
. (Join-Path $PSScriptRoot 'smoke-launcher.ps1')  # definitions only when dot-sourced
function Get-CoreSmokeRuntime {
    [pscustomobject]@{File='D3D12Core.dll';Hash='70A6D47D335B4A15180544C01A35B84474522A369DC582D85FE057313A3AEAA0'}
    [pscustomobject]@{File='LICENSE.txt';Hash='C30B054818F141F016901BBB6260069BED3BDB0EE30BBAD52F389258EC1A50AF'}
}
function Get-CoreSmokeCases([string]$Exe,[string]$Absent) {
    if($Exe.Contains('"') -or $Absent.Contains('"')){throw 'Invalid fixture filename.'}
    [pscustomobject]@{Name='version';Arg='--version'}
    [pscustomobject]@{Name='config';Arg='config'}
    [pscustomobject]@{Name='inspect';Arg=('inspect "'+$Exe+'"')}
    [pscustomobject]@{Name='run-blocked';Arg=('run "'+$Absent+'" --execute')}
    [pscustomobject]@{Name='prepare-blocked';Arg=('prepare-shaders "'+$Absent+'"')}
}
function Assert-CoreSmokeResult([string]$Name,[int]$ExitCode,[string]$Output,[string]$State,[string]$Exe){
    if($Name -in 'run-blocked','prepare-blocked'){
        # Unsigned development builds have no trust key; signed release smoke
        # deliberately uses a disposable profile, not the real token root.
        if($ExitCode -eq 0 -or $Output -notmatch '(No authenticated Rebirth release is configured; use its paired launcher|Public launch requires the canonical Rebirth state root)'){throw "Did not observe the public-launch deny gate: $Name ($ExitCode)."}
        return
    }
    if($ExitCode -ne 0){throw "Inspection failed: $Name ($ExitCode)."}
    switch($Name){
        'version'{if($Output -notmatch '(?m)^vodka 0\.0\.1\s*$'){throw 'Unexpected core identity.'}}
        'config'{
            if($Output -notmatch '(?m)^game_dir\s*:\s*\(not set\)\s*$' -or $Output -match 'POLICY VIOLATION'){throw 'Unexpected game_dir or policy violation.'}
            foreach($kind in 'data','cache'){
                $expected=[regex]::Escape((Join-Path $State $kind))
                if($Output -notmatch "(?m)^${kind}_dir\s*:\s*$expected\s*$"){throw "Wrong $kind path."}
            }
        }
        'inspect'{
            if($Output -notmatch ('(?m)^file\s+'+[regex]::Escape($Exe)+'\s*$') -or $Output -notmatch '(?m)^kind\s+exe\s*$' -or $Output -notmatch '(?m)^blake3\s+[a-f0-9]{64}\s*$'){
                throw 'Self-inspection did not identify the staged executable.'
            }
        }
        default {throw 'Unexpected smoke case.'}
    }
}
function Copy-CoreSmokeInput([string]$From,[string]$To,[string]$Digest) {
    $null=Assert-RegularPath $From
    if($Digest -notmatch '^[a-f0-9]{64}$' -or (Get-FileHash -LiteralPath $From -Algorithm SHA256).Hash -ne $Digest){throw "Source fingerprint mismatch: $(Split-Path $From -Leaf)"}
    $null=Assert-RegularPath (Split-Path -LiteralPath $To)
    [IO.File]::Copy($From,$To,$false)
    $null=Assert-RegularPath $To
    if((Get-FileHash -LiteralPath $To -Algorithm SHA256).Hash -ne $Digest){throw "Staged fingerprint mismatch: $(Split-Path $To -Leaf)"}
}
function Invoke-CoreSmokeCase($Case,[string]$Exe,[string]$Root,[string]$Local,[string]$Roaming,[string]$Tmp,[string]$State){
    Assert-OfflineAdapters
    $psi=Get-ChildStartInfo $Exe $Root $Local $Roaming $Tmp
    $psi.Arguments=$Case.Arg
    $psi.RedirectStandardOutput=$true
    $psi.RedirectStandardError=$true
    $proc=[Diagnostics.Process]::new();$proc.StartInfo=$psi
    $started=$false
    try{
        $started=$proc.Start()
        if(-not $started){throw 'Core did not start.'}
        $stdout=$proc.StandardOutput.ReadToEndAsync()
        $stderr=$proc.StandardError.ReadToEndAsync()
        $clock=[Diagnostics.Stopwatch]::StartNew()
        while(-not $proc.WaitForExit(150)){
            Assert-OfflineAdapters
            if($clock.Elapsed.TotalSeconds -gt 20){throw "Core smoke timeout: $($Case.Name)."}
        }
        Assert-OfflineAdapters
        $text=$stdout.GetAwaiter().GetResult()+[Environment]::NewLine+$stderr.GetAwaiter().GetResult()
        Assert-CoreSmokeResult $Case.Name $proc.ExitCode $text $State $Exe
        [pscustomobject]@{check=$Case.Name;exit=$proc.ExitCode;outcome='passed'}
    }finally{
        if($started -and -not $proc.HasExited){$proc.Kill();$null=$proc.WaitForExit(3000)}
        $proc.Dispose()
    }
}
if ($MyInvocation.InvocationName -eq '.') {return}
if ($Action -eq 'Plan') {Write-Output 'StageOnly: verified release core to a new temporary profile; optional pinned Agility only. HostOffline: same, plus version, config, self-inspect and two blocked commands. No title, save or shader cache.';return}
if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) {throw 'Windows only.'}
if ($Action -eq 'HostOffline') {Assert-OfflineAdapters}
$repo=[IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
$source=Join-Path $repo 'target\release\vodka.exe'
$null=Assert-Artifact $source $CoreSha256
$root=New-DisposableDirectory ([IO.Path]::GetTempPath()) ('rebirth-core-'+[guid]::NewGuid().ToString('N'))
$local=New-DisposableDirectory $root 'Local'
$state=New-DisposableDirectory $local 'app.otormund.vodkarebirth'
$install=New-DisposableDirectory $state 'install'
$roaming=New-DisposableDirectory $root 'Roaming'
$tmp=New-DisposableDirectory $root 'Temp'
$exe=Join-Path $install 'vodka.exe'
Copy-CoreSmokeInput $source $exe $CoreSha256
if($IncludeAgility){
    $legacy=Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) 'VODKA\D3D12'
    $agility=New-DisposableDirectory $install 'D3D12'
    foreach($file in (Get-CoreSmokeRuntime)){Copy-CoreSmokeInput (Join-Path $legacy $file.File) (Join-Path $agility $file.File) $file.Hash}
}
$cases=@()
if($Action -eq 'HostOffline'){
    $absent=Join-Path $root 'absent-fixture.exe'
    if(Test-Path -LiteralPath $absent){throw 'Negative-test fixture must not exist.'}
    foreach($case in (Get-CoreSmokeCases $exe $absent)){$cases+=Invoke-CoreSmokeCase $case $exe $root $local $roaming $tmp $state}
    $null=Assert-Artifact $exe $CoreSha256
    foreach($dir in 'data','cache'){if(Test-Path -LiteralPath (Join-Path $state $dir)){throw "Inspection unexpectedly created $dir."}}
    Assert-OfflineAdapters
}
$report=[ordered]@{mode=$Action;coreSha256=$CoreSha256.ToLowerInvariant();localProfile=$local;install=$install;agilityStaged=$IncludeAgility.IsPresent;checks=$cases;gameStarted=$false;originalSaveOrGameContentRead=$false;shaderCacheCopied=$false}
Save-NewJson (Join-Path $root 'result.json') $report
[pscustomobject]$report | ConvertTo-Json -Depth 5
