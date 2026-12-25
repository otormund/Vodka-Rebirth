# Windows PowerShell 5.1+. Plan never launches a binary. StageOnly never edits an existing session.
[CmdletBinding()]param(
  [ValidateSet('Plan','StageOnly','Verify','UpdateCandidate','Run','RunOffline')][string]$Action='Plan',
  [string]$PlaytestSha256,[string]$PreviousPlaytestSha256,[string]$GameDir,[string]$UpscalerSource=(Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) 'VODKA'),[switch]$AcceptLocalRisk,
  [ValidateNotNullOrEmpty()][string]$Resolution,[switch]$FrameTimeDiagnostics,[switch]$ThinCap16T
)
Set-StrictMode -Version Latest
$ErrorActionPreference='Stop'
. (Join-Path $PSScriptRoot 'smoke-launcher.ps1')
function Get-PlayConstants {
  [pscustomobject]@{
    LockedSha='ac40492dd7c734943969ceae3e822028895cd60c8a39dfe4815459ce50950aad'
    # Older local runner layouts are accepted solely for a verified migration/rollback.
    LegacySha='23f50c458c29153e5f249e15721d834b26b78151e6e960218a79c75ca633a8fe'
    SrSha='24d16fbfdf85355ed4200a3069bd021a5ce5615ad475af19884c90f3a9236500'
    SrHashes=[ordered]@{
      'dlss\nvngx_dlss.dll'='d00b5b0ab29c3ca101b70c3a5ecb3a01b7ef33766a3383a28a18623083e6123e'
      'xess\libxess.dll'='251659dd84a3e84de67c886a4186e01f3eca49b00641906fe38bb6b807e5d5b7'
    }
    FgHashes=[ordered]@{
      'streamline\nvngx_dlssg.dll'='8d59d49b36410dd6b62fef2503a5871d347415bd85d943fa0848563a95dd50c7'
      'streamline\sl.common.dll'='38eea3b4209afc455636ea372b5933d65fcc13becec6c84d101dcfc4d8648f75'
      'streamline\sl.dlss_g.dll'='3ed9538df724993bea8a050195a6a78b9c8c8a566d5b05ade477aab3c390e90f'
      'streamline\sl.interposer.dll'='b1d7395aebd7b9722841d64dcf7433680020b6a8e421f851c16d5ba0c2182edf'
      'streamline\sl.pcl.dll'='5698c38e722318681f215c9fe68e45b9bedd51378acc699d8eee26e961e57770'
      'streamline\sl.reflex.dll'='443577e869352436ff7ec8f4d9c90418d3e95368436ce219261e0f4f07a38122'
      'xess\libxess_fg.dll'='ec5e0c65e075570c6ede72618bb666d0be0c2e10b2ea9762c0fe8cb8e375ab27'
      'xess\libxell.dll'='d2030dcd694fda8f2ec7e044b13e6db8f0b56d4ba9113a5efad334e3f3ded8c7'
    }
    Agility='70a6d47d335b4a15180544c01a35b84474522a369dc582d85fe057313a3aeaa0'
    License='c30b054818f141f016901bbb6260069bed3bdb0ee30bbad52f389258ec1a50af'
    Pack='d4aa2fd305267efc82024c71a0b1d2108c2a50185e40e52e2db2855ab0d0b966'
    SeedInventory='64e66d3ecd02ca7991746c275453ebbdd5261bae058844da0313679c7284b6f7'
    SeedSample='767a692c8871dce2d8cd0125b008c2c478566fc179807c2677fd37d78cb0815d'
  }
}
function Assert-PlayHash([string]$Hash,[string]$Locked){
  if($Hash -notmatch '^[0-9a-fA-F]{64}$' -or $Hash -eq ('0'*64) -or $Hash -eq $Locked) {throw 'A distinct internal build SHA-256 from the verified build is required; the foundation core is not playable.'}
}
function Get-PlayTextHash([string]$Text){
  $alg=[Security.Cryptography.SHA256]::Create()
  try {[BitConverter]::ToString($alg.ComputeHash([Text.Encoding]::UTF8.GetBytes($Text))).Replace('-','').ToLowerInvariant()} finally {$alg.Dispose()}
}
function Assert-PlayNames([string]$Dir,[string[]]$Allowed){
  $null=Assert-RegularPath $Dir
  $found=@(Get-ChildItem -LiteralPath $Dir -Force)
  if ($found.Count -ne $Allowed.Count){throw "Unexpected contents: $Dir"}
  foreach($entry in $found) {
    if ($entry.Name -cnotin $Allowed -or ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint)) {throw "Unexpected or redirected entry in $Dir"}
  }
}
function Get-PlayPack([string]$Dir){
  $dirAbs=(Assert-RegularPath $Dir).TrimEnd('\')
  $dirs=[Collections.Generic.Stack[string]]::new();$dirs.Push($dirAbs)
  $rows=[Collections.Generic.SortedDictionary[string,string]]::new([StringComparer]::Ordinal)
  $bytes=[long]0
  while($dirs.Count -gt 0){
    foreach($entry in (Get-ChildItem -LiteralPath $dirs.Pop() -Force)){
      if(($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0){throw 'Redirected shader-pack component.'}
      if($entry.PSIsContainer) {
        if($entry.FullName -ine (Join-Path $dirAbs 'nvidia-od')){throw "Unexpected shader-pack directory: $($entry.Name)"}
        $dirs.Push($entry.FullName); continue
      }
      if($rows.Count -ge 256){throw 'Shader pack too large.'}
      $relative=$entry.FullName.Substring($dirAbs.Length+1).Replace('\','/')
      $rows.Add($relative,(Get-FileHash -LiteralPath $entry.FullName -Algorithm SHA256).Hash.ToLowerInvariant())
      $bytes += $entry.Length
    }
  }
  $manifest=[Text.StringBuilder]::new()
  foreach($row in $rows.GetEnumerator()){[void]$manifest.Append($row.Value+'  '+$row.Key+[char]10)}
  [pscustomobject]@{Entries=$rows;Bytes=$bytes;Digest=Get-PlayTextHash $manifest.ToString()}
}
function Assert-PlayPack($Pack,[int]$Count,[long]$Bytes,[string]$Hash) {
  if($Pack.Entries.Count -ne $Count -or $Pack.Bytes -ne $Bytes -or $Hash -ne $Pack.Digest){throw 'Replacement pack count, size or SHA-256 differs; no playtest.'}
}
function Assert-PlaySeed($Seed,$Constants){
  if($Seed.Entries -ne 71411 -or $Seed.Bytes -ne 2364115827 -or $Seed.InventorySHA256 -cne $Constants.SeedInventory -or $Seed.SampleSHA256 -cne $Constants.SeedSample){throw 'Translation seed differs from the audited 0.9.2 inventory/samples. Do not merge or overwrite it.'}
}
function Copy-PlayFile([string]$From,[string]$To,[string]$Expected){
  $null=Assert-RegularPath $From; $null=Assert-RegularPath ([IO.Path]::GetDirectoryName($To))
  if((Get-FileHash -LiteralPath $From -Algorithm SHA256).Hash -ne $Expected){throw 'Build input digest mismatch.'}
  $s=[IO.File]::Open($From,'Open','Read','Read')
  try{
    $d=[IO.File]::Open($To,'CreateNew','Write','None')
    try{$s.CopyTo($d)} finally{$d.Dispose()}
  }finally{$s.Dispose()}
  if((Get-FileHash -LiteralPath $To -Algorithm SHA256).Hash -ne $Expected){throw 'Fresh staged copy failed hash verification.'}
}
# Stage only the audited graphics libraries. Never enumerate or merge a vendor tree.
function Get-PlayLibraries($C){
  $hashes=[ordered]@{}
  foreach($manifest in @($C.SrHashes,$C.FgHashes)){
    foreach($rel in $manifest.Keys){$hashes[$rel]=$manifest[$rel]}
  }
  return $hashes
}
function Copy-PlayLibraries([string]$Source,[string]$Destination,$Hashes){
  if(-not $Source){throw 'Specify the local VODKA directory containing the audited DLSS/XeSS libraries.'}
  foreach($group in ($Hashes.Keys | Group-Object -Property {Split-Path -Parent $_})){
    $dir=New-DisposableDirectory $Destination $group.Name
    foreach($rel in $group.Group){
      Copy-PlayFile (Join-Path $Source $rel) (Join-Path $dir (Split-Path -Leaf $rel)) $Hashes[$rel]
    }
  }
}
function Assert-PlayLibraryFile([string]$Install,[string]$Rel,[string]$Hash){
  $file=Join-Path $Install $Rel
  $null=Assert-RegularPath $file
  if(-not [IO.File]::Exists($file) -or (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ne $Hash){throw "Staged graphics library fingerprint mismatch: $Rel"}
}
function Assert-PlayLibraries([string]$Install,$Hashes){
  foreach($group in ($Hashes.Keys | Group-Object -Property {Split-Path -Parent $_})){
    Assert-PlayNames (Join-Path $Install $group.Name) @($group.Group | ForEach-Object {Split-Path -Leaf $_})
    foreach($rel in $group.Group){Assert-PlayLibraryFile $Install $rel $Hashes[$rel]}
  }
}
function Assert-PlayInstall([string]$Install,[string]$Digest,$C,[switch]$Legacy,[switch]$SrOnly){
  Assert-PlayHash $Digest $C.LockedSha
  if(($Legacy -ne ($Digest -eq $C.LegacySha)) -or ($SrOnly -ne ($Digest -eq $C.SrSha))){throw 'Previous runner layouts are allowed only for their pinned migrations.'}
  $names=@('D3D12','shader-replace','vodka-playtest.exe')
  if(-not $Legacy){$names+=@('dlss','xess')}
  if(-not ($Legacy -or $SrOnly)){$names+='streamline'}
  # NVIDIA may create this directory chain even when no logs are emitted.
  # It is tolerated only if exact, plain and empty at the leaf; never removed or copied.
  $driverDir=Join-Path $Install 'NVIDIA Corporation'
  if(Test-Path -LiteralPath $driverDir){
    $names+='NVIDIA Corporation'
    $umdlogs=Join-Path $driverDir 'umdlogs'
    if(-not [IO.Directory]::Exists($driverDir) -or -not [IO.Directory]::Exists($umdlogs)){throw 'Expected plain NVIDIA driver directories.'}
    Assert-PlayNames $driverDir @('umdlogs')
    Assert-PlayNames $umdlogs @()
  }
  Assert-PlayNames $Install $names
  if($SrOnly){Assert-PlayLibraries $Install $C.SrHashes}
  elseif(-not $Legacy){Assert-PlayLibraries $Install (Get-PlayLibraries $C)}
  Assert-PlayNames (Join-Path $Install 'D3D12') @('D3D12Core.dll','LICENSE.txt')
  $null=Assert-Artifact (Join-Path $Install 'vodka-playtest.exe') $Digest
  foreach($row in @(@('D3D12Core.dll',$C.Agility),@('LICENSE.txt',$C.License))){
    if((Get-FileHash -LiteralPath (Join-Path $Install ('D3D12\'+$row[0])) -Algorithm SHA256).Hash -ne $row[1]){throw 'Staged Agility runtime fingerprint mismatch.'}
  }
  Assert-PlayPack (Get-PlayPack (Join-Path $Install 'shader-replace')) 198 6971337 $C.Pack
}
function Assert-PlayLocalTitle([string]$Dir,[string]$State,[string]$Project){
  if($Dir -notmatch '^[A-Za-z]:\\[^\\/]' -or $Dir.Substring(3).Contains(':') -or $Dir -match '[/~*?"<>|\x00-\x1f]'){throw 'Specify the actual absolute local game directory, without aliases.'}
  foreach($name in $Dir.Substring(3).Split('\')){if(-not $name -or $name.EndsWith('.') -or $name.EndsWith(' ')){throw 'Canonical title path required.'}}
  $resolved=(Assert-RegularPath $Dir)
  if($Dir -ine $resolved -or -not [IO.Directory]::Exists($resolved) -or -not [IO.DriveInfo]::new([IO.Path]::GetPathRoot($resolved)).DriveType.Equals([IO.DriveType]::Fixed)){throw 'An existing fixed-disk title directory is required.'}
  foreach($protected in $State,$Project){
    $p=[IO.Path]::GetFullPath($protected).TrimEnd('\')
    if($resolved -ieq $p -or $resolved.StartsWith($p+'\',[StringComparison]::OrdinalIgnoreCase) -or $p.StartsWith($resolved+'\',[StringComparison]::OrdinalIgnoreCase)){throw 'Title root must not overlap project or profile.'}
  }
  $image=(Assert-RegularPath (Join-Path $resolved 'game_scarlett_master.exe'))
  if(-not [IO.File]::Exists($image)){throw 'Selected title executable missing.'}
  return $resolved
}
function Assert-PlayIdle {
  if(@(Get-Process -Name 'vodka','vodka-playtest','larp','lmb','LarpMoreBetter','vodka-launcher','vodka-rebirth-launcher','game_scarlett_master' -ErrorAction SilentlyContinue).Count){throw 'Close the existing game, playtest and launchers before proceeding.'}
}

function Assert-PlayUpdateIdle([object[]]$Processes = @(Get-Process -Name 'vodka-playtest' -ErrorAction SilentlyContinue)){
  if(@($Processes | Where-Object {$_.ProcessName -ieq 'vodka-playtest'}).Count){throw 'Close the internal Rebirth playtest before updating its executable.'}
}
function Get-PlayUpdateLock([string]$Root){
  $lockPath=Join-Path $Root 'session\playtest.lock'
  if(-not (Test-Path -LiteralPath $lockPath)){return $null}
  $null=Assert-RegularPath $lockPath
  if(-not [IO.File]::Exists($lockPath)){throw 'Invalid internal session lock.'}
  # Open existing only. Hold a read-only exclusive handle; never create or alter session files.
  try{return [IO.File]::Open($lockPath,'Open','Read','None')}
  catch{throw 'The internal session lock is busy or inaccessible; refusing candidate update.'}
}
function Assert-PlayRisk([bool]$Accepted){
  if(-not $Accepted){throw 'Run requires explicit -AcceptLocalRisk: normal Windows process; no filesystem or network sandbox.'}
}
function Assert-PlayResolution([string]$Value){
  if($Value -cnotin @('1280x720','1664x936','1920x1080','2560x1440','3840x2160')){throw 'Choose a native playtest resolution, for example 1280x720.'}
}
function Get-PlaySystemDrive([string]$Windows){
  if($Windows -cnotmatch '^[A-Za-z]:\\'){throw 'Windows directory is not an absolute local drive path.'}
  $root=[IO.Path]::GetPathRoot($Windows)
  if($root -cnotmatch '^[A-Za-z]:\\$'){throw 'Windows directory has no local drive.'}
  return $root.Substring(0,2).ToUpperInvariant()
}
function Assert-PlayFrameTimeDiagnostics([string]$Action,[bool]$Specified){
  if($Specified -and $Action -ne 'Run'){throw 'FrameTimeDiagnostics applies only to Run.'}
}
function Assert-PlayThinCap16T([string]$Action,[bool]$Specified,[bool]$DiagnosticsSpecified){
  if($Specified -and $Action -ne 'Run'){throw 'ThinCap16T applies only to Run.'}
  if($Specified -and $DiagnosticsSpecified){throw 'ThinCap16T cannot be combined with FrameTimeDiagnostics.'}
}
function Get-PlayStartInfo([string]$Install,[string]$Session,[string]$Title,[string]$Resolution,[bool]$FrameTimeDiagnostics=$false,[bool]$ThinCap16T=$false){
  Assert-PlayThinCap16T 'Run' $ThinCap16T $FrameTimeDiagnostics
  if($Title -match '["\x00-\x1f]' -or $Title.EndsWith('\')){throw 'Invalid title argument.'}
  $windows=[Environment]::GetFolderPath('Windows')
  if(-not $windows){throw 'Windows directory unknown.'}
  $systemDrive=Get-PlaySystemDrive $windows
  $info=[Diagnostics.ProcessStartInfo]::new(); $info.FileName=Join-Path $Install 'vodka-playtest.exe'
  $info.WorkingDirectory=$Install;$info.UseShellExecute=$false;$info.CreateNoWindow=$false
  $info.Arguments=('internal-playtest --game-dir "'+$Title+'"')
  $vars=$info.EnvironmentVariables;$vars.Clear()
  $vars['LOCALAPPDATA']=Join-Path $Session 'Local'
  $vars['APPDATA']=Join-Path $Session 'Roaming'
  $vars['TEMP']=Join-Path $Session 'Temp';$vars['TMP']=$vars['TEMP']
  $vars['USERPROFILE']=$Session
  $vars['SYSTEMROOT']=$windows;$vars['WINDIR']=$windows;$vars['PATH']=Join-Path $windows 'System32'
  # Needed by Windows KnownFolder resolution in NGX; never inherit the parent value.
  $vars['SYSTEMDRIVE']=$systemDrive
  $vars['LARP_NO_MODS']='1';$vars['LARP_UPSCALER']='on';$vars['LARP_DLSS_PATH']=Join-Path $Install 'dlss'
  if($Resolution){Assert-PlayResolution $Resolution; $vars['LARP_RESOLUTION']=$Resolution}
  if($FrameTimeDiagnostics){$vars['LARP_LOG_HITCH_DETAIL']='1';$vars['LARP_THIN_TRACE_MS']='10'}
  if($ThinCap16T){$vars['LARP_THIN_CAP_16T']='1'}
  return $info
}
function Initialize-PlayMetadataChecker {
  if('RebirthPlayMetadata' -as [type]){return}
  # Metadata only. No contents or streams read, and no file creation or attribute modification.
  $cs=@"
using System;
using System.IO;
using System.Runtime.InteropServices;
using System.ComponentModel;
using System.Collections.Generic;
using Microsoft.Win32.SafeHandles;
public static class RebirthPlayMetadata {
    [StructLayout(LayoutKind.Sequential)]
    struct Info { public uint attr, c1,c2,a1,a2,w1,w2,vol,high,low,links,i1,i2; }
    [DllImport("kernel32.dll", SetLastError=true, CharSet=CharSet.Unicode)]
    static extern SafeFileHandle CreateFile(string name,uint access,uint sharing,IntPtr sec,uint disposition,uint flags,IntPtr tpl);
    [DllImport("kernel32.dll", SetLastError=true)]
    static extern bool GetFileInformationByHandle(SafeFileHandle h,out Info info);
    static void CheckFile(string path) {
        // FILE_READ_ATTRIBUTES / SHARE_{READ,WRITE,DELETE} / OPEN_EXISTING / OPEN_REPARSE_POINT
        using(var h=CreateFile(path,0x80,7,IntPtr.Zero,3,0x00200000,IntPtr.Zero)){
            if(h.IsInvalid)throw new Win32Exception(Marshal.GetLastWin32Error());
            Info f;
            if(!GetFileInformationByHandle(h,out f))throw new Win32Exception(Marshal.GetLastWin32Error());
            if(f.links!=1 || (f.attr & 0x410)!=0)throw new IOException("Linked/nonregular playtest file refused: "+path);
        }
    }
    public static void Tree(string dir) {
        var pending=new Stack<string>();pending.Push(dir);
        while(pending.Count!=0) {
            var d=new DirectoryInfo(pending.Pop());
            if((d.Attributes&FileAttributes.ReparsePoint)!=0)throw new IOException("Redirected playtest folder.");
            foreach(var f in d.EnumerateFileSystemInfos()){
                if((f.Attributes&FileAttributes.ReparsePoint)!=0)throw new IOException("Redirected playtest component.");
                if((f.Attributes&FileAttributes.Directory)!=0)pending.Push(f.FullName);
                else CheckFile(f.FullName);
            }
        }
    }
}
"@
  Add-Type -TypeDefinition $cs
}
function Assert-PlayTree([string]$Root){
  $null=Assert-RegularPath $Root
  Initialize-PlayMetadataChecker
  [RebirthPlayMetadata]::Tree($Root)
}
function Get-PlayReceipt([string]$Root,[string]$Hash){
  $path=Join-Path $Root 'stage-receipt.json'
  $null=Assert-RegularPath $path
  $file=Get-Item -LiteralPath $path
  if($file.PSIsContainer -or $file.Length -gt 4096){throw 'Invalid stage receipt.'}
  $r=[IO.File]::ReadAllText($path) | ConvertFrom-Json
  if($r.schema -cne 'rebirth-playtest/1' -or $r.coreSha256 -ine $Hash -or $r.seedEntries -ne 71411 -or $r.seedBytes -ne 2364115827){throw 'Stage receipt differs from requested build or audited seed.'}
  return $r
}
function Assert-PlaySession([string]$Root,[string]$Hash,$Constants,[switch]$Legacy,[switch]$SrOnly) {
  Assert-PlayNames $Root @('install','session','stage-receipt.json')
  Assert-PlayInstall (Join-Path $Root 'install') $Hash $Constants -Legacy:$Legacy -SrOnly:$SrOnly
  foreach($leaf in 'Temp','Roaming','Local\app.otormund.vodkarebirth\data','Local\app.otormund.vodkarebirth\cache\shaders'){$null=Assert-RegularPath (Join-Path $Root ('session\'+$leaf))}
  # Check that no hardlink (an alternate name for the user's files) or reparse point
  # entered the private session or package. This is not an OS sandbox or full save-content audit.
  Assert-PlayTree $Root
  return Get-PlayReceipt $Root $Hash
}
function Invoke-PlayRun([string]$Root,[string]$Title,[string]$Hash,$Constants,[bool]$Accepted,[string]$Resolution,[bool]$FrameTimeDiagnostics=$false,[bool]$ThinCap16T=$false){
  Assert-PlayRisk $Accepted
  Assert-PlayIdle
  $mutex=[Threading.Mutex]::new($false,'Local\VodkaRebirth-Internal-Playtest-v1');$acquired=$false
  $p=$null;$started=$false
  try {
    try {$acquired=$mutex.WaitOne(0)} catch [Threading.AbandonedMutexException] { $acquired=$true;throw 'Previous playtest supervisor was interrupted; review private session first.' }
    if(-not $acquired){throw 'A playtest supervisor is already active.'}
    $receipt=Assert-PlaySession $Root $Hash $Constants
    if($receipt.title -ine $Title){throw 'Selected directory differs from the one recorded at staging.'}
    if([IO.DriveInfo]::new([IO.Path]::GetPathRoot($Root)).AvailableFreeSpace -lt 20GB){throw 'At least 20 GiB free is required before launch.'}
    $install=Join-Path $Root 'install'
    $psi=Get-PlayStartInfo $install (Join-Path $Root 'session') $Title $Resolution $FrameTimeDiagnostics $ThinCap16T
    # Check again after hashing, just before creating the single owned process.
    Assert-PlayIdle
    $p=[Diagnostics.Process]::new();$p.StartInfo=$psi
    if(-not $p.Start()){throw 'Failed to start the diagnostic executable.'}
    $started=$true;Write-Host ('Rebirth internal playtest PID '+$p.Id+'. Keep this console open. Close in-game normally. Network not isolated.')
    while(-not $p.WaitForExit(1000)){}
    $code=$p.ExitCode
    $null=Assert-PlaySession $Root $Hash $Constants
    [pscustomobject]@{Action='Run';CoreSHA256=$Hash;RunnerPid=$p.Id;ExitCode=$code;RunnerStarted=$true;TitleBootVerified=$false;HostSandbox=$false;NetworkIsolated=$false;PostSessionMetadataChecked=$true;GameplayVerified=$false}
    if($code -ne 0){throw "Internal process returned $code. Inspect failure before retrying."}
  } finally {
    if($p){
      try{
        if($started -and -not $p.HasExited){
          # Interrupted observer or unexpected supervisor error: stop our child only.
          # Never enumerate or terminate other processes. A forced stop may lose the disposable save.
          Write-Warning 'Supervisor stopping the owned playtest process; disposable progress may be incomplete.'
          $p.Kill();if(-not $p.WaitForExit(5000)){throw 'Owned process did not exit; close it locally before retrying.'}
        }
      } finally{$p.Dispose()}
    }
    if($acquired){$mutex.ReleaseMutex()}
    $mutex.Dispose()
  }
}
function Write-PlayReceiptNew([string]$Path,$Receipt){
  $stream=[IO.File]::Open($Path,'CreateNew','Write','None')
  try{
    $bytes=[Text.UTF8Encoding]::new($false).GetBytes(($Receipt | ConvertTo-Json -Compress))
    $stream.Write($bytes,0,$bytes.Length); $stream.Flush($true)
  }finally{$stream.Dispose()}
}
function Restore-PlayFile([string]$Backup,[string]$Live,[string]$Old,[string]$New,[string]$Workspace,[string]$Name){
  $null=Assert-RegularPath $Live
  $current=(Get-FileHash -LiteralPath $Live -Algorithm SHA256).Hash
  if($current -eq $Old){return}
  if($current -ne $New){throw 'Live file changed unexpectedly; refusing rollback over different bytes.'}
  $restore=Join-Path $Workspace ('restore-'+$Name)
  Copy-PlayFile $Backup $restore $Old
  [IO.File]::Replace($restore,$Live,(Join-Path $Workspace ('failed-'+$Name)),$false)
  if((Get-FileHash -LiteralPath $Live -Algorithm SHA256).Hash -ne $Old){throw 'Rollback verification failed.'}
}
function Update-PlayCandidate([string]$Root,[string]$Build,[string]$OldHash,[string]$NewHash,$C,[string]$Title,[string]$SrSource){
  $legacy=$OldHash -eq $C.LegacySha
  $srOnly=$OldHash -eq $C.SrSha
  $newLibraries=if($legacy){Get-PlayLibraries $C}elseif($srOnly){$C.FgHashes}else{[ordered]@{}}
  $addedDirs=[Collections.Generic.List[string]]::new()
  $addedFiles=[Collections.Generic.List[string]]::new()
  Assert-PlayHash $OldHash $C.LockedSha;Assert-PlayHash $NewHash $C.LockedSha
  if($OldHash -eq $NewHash){throw 'The candidate hash has not changed.'}
  if($NewHash -in @($C.LegacySha,$C.SrSha)){throw 'Cannot update to a prior runner layout.'}
  if((Split-Path -Leaf $Build) -cne 'vodka-playtest.exe'){throw 'Wrong executable basename.'}
  $null=Assert-Artifact $Build $NewHash
  Assert-PlayUpdateIdle
  $mutex=[Threading.Mutex]::new($false,'Local\VodkaRebirth-Internal-Playtest-v1')
  $acquired=$false;$backup=$null;$replacing=$false;$sessionLock=$null
  try {
    try {$acquired=$mutex.WaitOne(0)} catch [Threading.AbandonedMutexException] {$acquired=$true;throw 'Previous supervisor was interrupted; inspect the candidate first.' }
    if(-not $acquired){throw 'A playtest supervisor is already active.'}
    $sessionLock=Get-PlayUpdateLock $Root
    $receipt=Assert-PlaySession $Root $OldHash $C -Legacy:$legacy -SrOnly:$srOnly
    if($receipt.title -ine $Title){throw 'Selected directory differs from the staged title.'}
    $live=Join-Path $Root 'install\vodka-playtest.exe'
    $liveReceipt=Join-Path $Root 'stage-receipt.json'
    $oldReceiptHash=(Get-FileHash -LiteralPath $liveReceipt -Algorithm SHA256).Hash
    $space=[IO.DriveInfo]::new([IO.Path]::GetPathRoot($Root)).AvailableFreeSpace
    $libraryBytes=if($legacy){170514648L}elseif($srOnly){33762032L}else{0L}
    if($space -lt (20GB+$libraryBytes+2*(Get-Item -LiteralPath $live).Length+2*(Get-Item -LiteralPath $Build).Length+2MB)){throw 'Insufficient space for replacement and verified rollback copies plus 20 GiB reserve.'}
    $backup=New-DisposableDirectory ([IO.Directory]::GetParent($Root).FullName) ('playtest-update-'+[Guid]::NewGuid().ToString('N'))
    $prior=New-DisposableDirectory $backup 'previous';$pending=New-DisposableDirectory $backup 'pending'
    $oldExe=Join-Path $prior 'vodka-playtest.exe';$oldReceipt=Join-Path $prior 'stage-receipt.json'
    $nextExe=Join-Path $pending 'vodka-playtest.exe';$nextReceipt=Join-Path $pending 'stage-receipt.json'
    if($newLibraries.Count){Copy-PlayLibraries $SrSource $pending $newLibraries;Assert-PlayLibraries $pending $newLibraries}
    Copy-PlayFile $live $oldExe $OldHash
    Copy-PlayFile $liveReceipt $oldReceipt $oldReceiptHash
    Copy-PlayFile $Build $nextExe $NewHash
    $receipt.coreSha256=$NewHash.ToLowerInvariant()
    Write-PlayReceiptNew $nextReceipt $receipt
    $newReceiptHash=(Get-FileHash -LiteralPath $nextReceipt -Algorithm SHA256).Hash
    # Validate independent backups and the unpublished replacement before replacing either live file.
    Assert-PlayTree $backup
    $null=Assert-Artifact $oldExe $OldHash;$null=Assert-Artifact $nextExe $NewHash
    $null=Get-PlayReceipt $prior $OldHash;$null=Get-PlayReceipt $pending $NewHash
    $null=Assert-PlaySession $Root $OldHash $C -Legacy:$legacy -SrOnly:$srOnly
    if((Get-FileHash -LiteralPath $liveReceipt -Algorithm SHA256).Hash -ne $oldReceiptHash){throw 'Receipt changed during preparation.'}
    Assert-PlayUpdateIdle
    $replacing=$true
    foreach($group in ($newLibraries.Keys | Group-Object -Property {Split-Path -Parent $_})){
      $dir=$group.Name
      $liveDir=Join-Path $Root ('install\'+$dir)
      if($srOnly -and $dir -eq 'xess'){
        foreach($rel in $group.Group){
          [IO.File]::Move((Join-Path $pending $rel),(Join-Path $Root ('install\'+$rel)))
          $addedFiles.Add($rel)
        }
      }else{
        [IO.Directory]::Move((Join-Path $pending $dir),$liveDir)
        $addedDirs.Add($dir)
      }
    }
    [IO.File]::Replace($nextExe,$live,(Join-Path $backup 'atomic-previous-core.bak'),$false)
    [IO.File]::Replace($nextReceipt,$liveReceipt,(Join-Path $backup 'atomic-previous-receipt.bak'),$false)
    $null=Assert-PlaySession $Root $NewHash $C
    $replacing=$false
    [pscustomobject]@{Action='UpdateCandidate';PreviousSHA256=$OldHash;PlaytestSHA256=$NewHash;Backup=$backup;SessionFilesWritten=0;CacheFilesWritten=0;GameStarted=$false}
  } catch {
    $failure=$_.Exception.Message
    if($replacing){
      try {
        Assert-PlayUpdateIdle
        Restore-PlayFile $oldReceipt $liveReceipt $oldReceiptHash $newReceiptHash $backup 'stage-receipt.json'
        Restore-PlayFile $oldExe $live $OldHash $NewHash $backup 'vodka-playtest.exe'
        # Undo just the published additions. Refuse to move any unexpected file or directory.
        foreach($rel in $addedFiles){
          Assert-PlayLibraryFile (Join-Path $Root 'install') $rel $newLibraries[$rel]
          [IO.File]::Move((Join-Path $Root ('install\'+$rel)),(Join-Path $pending $rel))
        }
        foreach($dir in $addedDirs){
          $manifest=[ordered]@{}
          foreach($rel in $newLibraries.Keys){if((Split-Path -Parent $rel) -eq $dir){$manifest[$rel]=$newLibraries[$rel]}}
          Assert-PlayLibraries (Join-Path $Root 'install') $manifest
          [IO.Directory]::Move((Join-Path $Root ('install\'+$dir)),(Join-Path $pending $dir))
        }
        $null=Assert-PlaySession $Root $OldHash $C -Legacy:$legacy -SrOnly:$srOnly
      } catch {throw "Candidate update interrupted; rollback could not be verified. DO NOT RUN. Backup: '$backup'. Original error: $failure. Recovery error: $($_.Exception.Message)"}
      throw "Candidate update failed and previous build was verified after rollback. Backup: '$backup'. $failure"
    }
    throw "Candidate update refused before replacing any live file. Backup (if prepared): '$backup'. $failure"
  } finally {
    if($sessionLock){$sessionLock.Dispose()}
    if($acquired){$mutex.ReleaseMutex()}
    $mutex.Dispose()
  }
}
function Prepare-PlayRoot([string]$State,[string]$Build,[string]$Digest,$C,[string]$SeedTool,[string]$Title,[string]$SrSource){
  Assert-PlayIdle
  Assert-PlayHash $Digest $C.LockedSha
  if($Digest -in @($C.LegacySha,$C.SrSha)){throw 'StageOnly requires a current runner.'}
  $null=Assert-Artifact $Build $Digest
  if((Split-Path -Leaf $Build) -cne 'vodka-playtest.exe'){throw 'Wrong executable basename.'}
  $null=Assert-RegularPath $State
  $dest=Join-Path $State 'playtest'
  if(Test-Path -LiteralPath $dest){throw 'Internal playtest already exists; refusing merge, replacement or reset. Use Verify.'}
  if(@(Get-ChildItem -LiteralPath $State -Filter '.playtest-stage-*' -Force).Count){throw 'A previous uncompleted stage exists. Inspect it manually before retrying.'}
  $prior=Join-Path $State 'install'
  $source=Join-Path $State 'cache'
  Assert-PlayNames $source @('shaders')
  $null=Assert-RegularPath (Join-Path $State 'cache\shaders')
  $pack=Get-PlayPack (Join-Path $prior 'shader-replace')
  Assert-PlayPack $pack 198 6971337 $C.Pack
  # This inventory reads local Rebirth translation metadata and six samples, not legacy game assets.
  . $SeedTool
  $report=[RebirthCacheSeed]::Run($source,(Join-Path $dest 'session\Local\app.otormund.vodkarebirth\cache'),[string[]]@('shaders'),$false,[long]20GB,$true)
  Assert-PlaySeed $report $C
  $runtimeBytes=(Get-Item -LiteralPath $Build).Length + 170514648L + 6971337 + (Get-Item -LiteralPath (Join-Path $prior 'D3D12\D3D12Core.dll')).Length + 8MB
  if(($report.FreeBefore - $runtimeBytes - $report.ClusterBytes - $report.MetadataAllowance) -lt 20GB){throw '20 GiB reserve not available for isolated copy.'}
  Assert-PlayIdle
  $stage=New-DisposableDirectory $State ('.playtest-stage-'+[Guid]::NewGuid().ToString('N'))
  try {
    $install=New-DisposableDirectory $stage 'install'
    Copy-PlayLibraries $SrSource $install (Get-PlayLibraries $C)
    $d3d=New-DisposableDirectory $install 'D3D12'
    $newPack=New-DisposableDirectory $install 'shader-replace'; $null=New-DisposableDirectory $newPack 'nvidia-od'
    Copy-PlayFile $Build (Join-Path $install 'vodka-playtest.exe') $Digest
    foreach($row in @(@('D3D12Core.dll',$C.Agility),@('LICENSE.txt',$C.License))){Copy-PlayFile (Join-Path $prior ('D3D12\'+$row[0])) (Join-Path $d3d $row[0]) $row[1]}
    foreach($row in $pack.Entries.GetEnumerator()){
      $rel=$row.Key.Replace('/','\')
      Copy-PlayFile (Join-Path $prior ('shader-replace\'+$rel)) (Join-Path $newPack $rel) $row.Value
    }
    Assert-PlayInstall $install $Digest $C
    $session=New-DisposableDirectory $stage 'session'
    $null=New-DisposableDirectory $session 'Temp';$null=New-DisposableDirectory $session 'Roaming'
    $local=New-DisposableDirectory $session 'Local'
    $gameState=New-DisposableDirectory $local 'app.otormund.vodkarebirth'
    $null=New-DisposableDirectory $gameState 'data'
    $copied=[RebirthCacheSeed]::Run($source,(Join-Path $gameState 'cache'),[string[]]@('shaders'),$true,[long]20GB,$true)
    Assert-PlaySeed $copied $C
    if(-not $copied.Verified){throw 'Private seed copy unverified.'}
    Assert-PlayIdle
    $receipt=[ordered]@{schema='rebirth-playtest/1';coreSha256=$Digest.ToLowerInvariant();title=$Title;seedEntries=$copied.Entries;seedBytes=$copied.Bytes}
    $receiptFile=Join-Path $stage 'stage-receipt.json'
    $stream=[IO.File]::Open($receiptFile,'CreateNew','Write','None')
    try{$bytes=[Text.UTF8Encoding]::new($false).GetBytes(($receipt | ConvertTo-Json -Compress));$stream.Write($bytes,0,$bytes.Length)}finally{$stream.Dispose()}
    $null=Assert-PlaySession $stage $Digest $C
    # No-replace same-volume publication only after file/pack/cache checks are complete.
    [IO.Directory]::Move($stage,$dest)
    [pscustomobject]@{Action='StageOnly';Playtest=$dest;PlaytestSHA256=$Digest;SeedEntries=$copied.Entries;SeedBytes=$copied.Bytes;GameStarted=$false;ACLsChanged=$false;ReadyForHostLaunch=$false}
  } catch {throw "Playtest stage failed; original kept, inspect '$stage'. $($_.Exception.Message)"}
}
if($MyInvocation.InvocationName -eq '.'){return}
if($env:OS -ne 'Windows_NT'){throw 'Windows is required.'}
Assert-PlayFrameTimeDiagnostics $Action ($PSBoundParameters.ContainsKey('FrameTimeDiagnostics'))
Assert-PlayThinCap16T $Action ($PSBoundParameters.ContainsKey('ThinCap16T')) ($PSBoundParameters.ContainsKey('FrameTimeDiagnostics'))
if($PSBoundParameters.ContainsKey('Resolution')){
  if($Action -notin @('Plan','Run','RunOffline')){throw 'Resolution applies only to Plan or Run.'}
  Assert-PlayResolution $Resolution
}
$c=Get-PlayConstants
$state=Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'app.otormund.vodkarebirth'
$root=Join-Path $state 'playtest'
$project=(Get-Item -LiteralPath $PSScriptRoot).Parent.Parent.FullName
$build=Join-Path $project 'target\release\vodka-playtest.exe'
switch($Action){
  'Plan'{
    $title=if($GameDir){Assert-PlayLocalTitle $GameDir $state $project}else{$null}
    [pscustomobject]@{Action='Plan';RequestedResolution=$Resolution;Build=$build;BuildPresent=[IO.File]::Exists($build);IsolatedProfile=$root;IsolatedProfilePresent=[IO.Directory]::Exists($root);Seed=Join-Path $state 'cache\shaders';Title=$title;SelectedTitlePresent=[bool]$title;TitleContentRead=$false;GameStarted=$false;MinimumFreeGiB=20;ReadyForHostLaunch=$false}
  }
  'StageOnly'{
    $title=Assert-PlayLocalTitle $GameDir $state $project
    Prepare-PlayRoot $state $build $PlaytestSha256 $c (Join-Path $PSScriptRoot 'cache-seed.ps1') $title $UpscalerSource
  }
  'Verify'{
    $receipt=Assert-PlaySession $root $PlaytestSha256 $c
    $null=Assert-PlayLocalTitle $receipt.title $state $project
    [pscustomobject]@{Action='Verify';RuntimeAndPack='verified';SelectedTitle=$receipt.title;CacheContentsRehashed=$false;GameStarted=$false;ReadyForHostLaunch=$false}
  }
  'UpdateCandidate'{
    $title=Assert-PlayLocalTitle $GameDir $state $project
    Update-PlayCandidate $root $build $PreviousPlaytestSha256 $PlaytestSha256 $c $title $UpscalerSource
  }
  {$_ -in 'Run','RunOffline'}{
    Assert-PlayRisk ([bool]$AcceptLocalRisk)
    $title=Assert-PlayLocalTitle $GameDir $state $project
    Invoke-PlayRun $root $title $PlaytestSha256 $c ([bool]$AcceptLocalRisk) $Resolution ([bool]$FrameTimeDiagnostics) ([bool]$ThinCap16T)
  }
}
