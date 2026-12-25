# Offline regression; never opens either real installation.
$ErrorActionPreference = 'Stop'
$engine=Join-Path $PSScriptRoot 'cache-seed.ps1'
if (-not (Test-Path -LiteralPath $engine)) { throw 'missing validated cache seeder' }
. $engine
$t=Join-Path ([IO.Path]::GetTempPath()) ('rebirth-cache-test-'+[guid]::NewGuid().ToString('N'))
$s=Join-Path $t source; $d=Join-Path $t dest
function Fixture($p,$v) { [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($p)); [IO.File]::WriteAllText($p,$v) }
function Check($ok,$why){if(-not $ok){throw $why}}
function Throws([scriptblock]$work,$why){try{& $work | Out-Null}catch{return};throw "Expected rejection: $why"}
try {
 $h='0'*62; $b='a'*30
 Fixture "$s\shaders\00\$h" 'dxil'; Fixture "$s\shaders\prep-crashes.log" 'not for transfer'
 Fixture "$s\pipelines\blobs\aa\$b" 'blob'; Fixture "$s\pipelines\created-pipelines.bin" 'drawdata'
 Fixture "$s\pipelines\blobs\warm-manifest-v2-old.bin" 'old'; Fixture "$s\pipelines\driver-cache-files.txt" 'old'
 Fixture "$s\dstorage\unrelated" 'excluded'; [void][IO.Directory]::CreateDirectory($t)
 $plan=[RebirthCacheSeed]::Run($s,$d,@('shaders','pipelines'),$false,0,$false)
 Check ($plan.Entries -eq 3) 'allowlist'; Check (-not (Test-Path $d)) 'plan wrote to disk'
 Throws { [RebirthCacheSeed]::Run($s,$d,@('shaders'),$true,[long]::MaxValue,$false) } 'reserve'
 Throws { [RebirthCacheSeed]::Run($s,$s,@('shaders'),$true,0,$false) } 'same path'
 $one=[RebirthCacheSeed]::Run($s,$d,@('shaders'),$true,0,$false); Check ($one.Verified -and $one.Entries -eq 1) 'shaders'
 Throws { [RebirthCacheSeed]::Run($s,$d,@('pipelines'),$true,0,$false) } 'refuse preexisting shaders even when they match'
 $both=Join-Path $t both; $two=[RebirthCacheSeed]::Run($s,$both,@('shaders','pipelines'),$true,0,$false)
 Check ($two.Verified -and $two.Entries -eq 3) 'atomic both'
 $hard=Join-Path $t unsafe; [void][IO.Directory]::CreateDirectory("$hard\shaders\00")
 [void](New-Item -ItemType HardLink -Path "$hard\shaders\00\$h" -Target "$s\shaders\00\$h")
 Throws { [RebirthCacheSeed]::Run($s,$hard,@('pipelines'),$true,0,$false) } 'preexisting hardlinked layer'
 Check (-not (Test-Path "$hard\pipelines")) 'preexisting hardlink must prevent publication'
 $empty=Join-Path $t empty; [void][IO.Directory]::CreateDirectory($empty); Set-Content -LiteralPath "$s\shaders\00\$h" -Stream test-stream -Value "must not transfer"; Check (@(Get-Item -LiteralPath "$s\shaders\00\$h" -Stream * | ForEach-Object Stream) -contains "test-stream") 'missing ADS fixture'
 $three=[RebirthCacheSeed]::Run($s,$empty,@('shaders'),$true,0,$false)
 Check ($three.Verified) 'empty destination'
 Check (@(Get-Item -LiteralPath "$empty\shaders\00\$h" -Stream * | ForEach-Object Stream) -notcontains "test-stream") 'copied ADS'
 Check (-not(Test-Path "$both\pipelines\driver-cache-files.txt")) 'driver metadata'
 Check (-not(Test-Path "$both\pipelines\blobs\warm-manifest-v2-old.bin")) 'warm manifest'
 Check (-not(Test-Path "$d\shaders\prep-crashes.log")) 'crash log'
 Check (-not(Test-Path "$d\dstorage")) 'dstorage'
 [IO.File]::WriteAllText("$d\shaders\00\$h",'NEW'); Check ([IO.File]::ReadAllText("$s\shaders\00\$h") -eq 'dxil') 'hardlink'
 Throws { [RebirthCacheSeed]::Run($s,$d,@('shaders'),$true,0,$false) } 'existing destination'
 $dd=Join-Path $t invalid; Fixture "$dd\unrelated.txt" 'refuse'
 Throws { [RebirthCacheSeed]::Run($s,$dd,@('shaders'),$true,0,$false) } 'nonempty destination'
 # A junction at an eligible shard must be refused before any copied output.
 $j=Join-Path $s 'shaders\bb'; $outside=Join-Path $t fixture-outside; [void][IO.Directory]::CreateDirectory($outside)
 [void](New-Item -ItemType Junction -Path $j -Target $outside)
 try { Throws { [RebirthCacheSeed]::Run($s,(Join-Path $t 'guarded'),@('shaders'),$true,0,$false) } 'source junction' }
 finally { [IO.Directory]::Delete($j,$false) }
 $dj=Join-Path $t target-junction; [void](New-Item -ItemType Junction -Path $dj -Target $outside)
 try { Throws { [RebirthCacheSeed]::Run($s,(Join-Path $dj 'cache'),@('shaders'),$true,0,$false) } 'destination parent junction' }
 finally { [IO.Directory]::Delete($dj,$false) }
 Check (-not ([IO.Directory]::GetFileSystemEntries($outside))) 'junction target changed'
 Write-Output 'PASS: plan, allowlist, reserve, disjoint roots, atomic publication, ADS omitted, preexisting hardlinked layers refused, two junction cases, byte samples, metadata exclusions, independent files, refuse overwrite or unrelated paths'
} finally {
 # Only fixture files beneath the freshly generated, explicitly verified temp child.
 $tempRoot=[IO.Path]::GetFullPath([IO.Path]::GetTempPath()).TrimEnd('\')
 $target=[IO.Path]::GetFullPath($t)
 if ([IO.Path]::GetDirectoryName($target) -eq $tempRoot -and [IO.Path]::GetFileName($target) -match '^rebirth-cache-test-[a-f0-9]{32}$' -and (Test-Path -LiteralPath $target)) { Remove-Item -LiteralPath $target -Recurse -Force }
}
