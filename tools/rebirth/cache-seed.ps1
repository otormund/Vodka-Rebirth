# Read-only preflight by default. Use outside the game; writes only with -Apply.
[CmdletBinding()] param([ValidateSet('Both','Shaders','Pipelines')][string]$Layer='Shaders',[switch]$Apply)
$ErrorActionPreference='Stop'
if (-not ('RebirthCacheSeed' -as [type])) {
Add-Type -TypeDefinition @'
using System;
using System.IO;
using System.Linq;
using System.Text;
using System.Diagnostics;
using System.Collections.Generic;
using System.Security.Cryptography;
using System.Runtime.InteropServices;
using System.Text.RegularExpressions;

public sealed class RebirthCacheReport {
    public long Entries,Bytes,ClusterBytes,MetadataAllowance,FreeBefore,FreeAfter,Reserve,ClusterSize;
    public bool Verified;
    public string InventorySHA256,SampleSHA256,Destination,Layers;
}
public static class RebirthCacheSeed {
    [DllImport("kernel32.dll",CharSet=CharSet.Unicode,SetLastError=true)]
    static extern bool GetDiskFreeSpace(string root,out uint sectors,out uint bytes,out uint free,out uint total);
    static readonly StringComparer Ord=StringComparer.Ordinal;
    static readonly StringComparison Win=StringComparison.OrdinalIgnoreCase;
    static readonly HashSet<string> Aux=new HashSet<string>(new[]{"created-pipelines.bin","created-shaders.bin","drawn-pipelines.txt","quad-pipelines.txt"},StringComparer.Ordinal);
    static string Hex(byte[] x){return BitConverter.ToString(x).Replace("-","").ToLowerInvariant();}
    static void Feed(HashAlgorithm h,string s){byte[] b=Encoding.UTF8.GetBytes(s);h.TransformBlock(b,0,b.Length,b,0);}
    static string Finish(HashAlgorithm h){h.TransformFinalBlock(new byte[0],0,0);return Hex(h.Hash);}
    static void Fail(string s){throw new IOException(s);}
    static void NoLink(FileAttributes a,string p){if ((a & FileAttributes.ReparsePoint)!=0) Fail("Reparse point refused: "+p);}
    static void Safe(string path) {
        for(DirectoryInfo i=new DirectoryInfo(Path.GetFullPath(path)); i!=null; i=i.Parent) {
            try { NoLink(File.GetAttributes(i.FullName), i.FullName); }
            catch(FileNotFoundException){}catch(DirectoryNotFoundException){}
        }
    }
    static void Idle(bool enforce) {
        if(!enforce)return;
        foreach(Process p in Process.GetProcesses()){using(p) {
            string n;
            try{n=p.ProcessName;}catch(InvalidOperationException){continue;}
            if(Regex.IsMatch(n,@"^(?:vodka|larp)(?:[- ]?rebirth)?(?:[- ]?launcher)?$",RegexOptions.IgnoreCase))
                Fail("Close the game/launcher before seeding: "+n);
        }}
    }
    static string Norm(string p){return Path.GetFullPath(p).TrimEnd(Path.DirectorySeparatorChar);}
    static bool Within(string child,string parent){return child.Equals(parent,Win)||child.StartsWith(parent+Path.DirectorySeparatorChar,Win);}
    static long Free(string path){return new DriveInfo(Path.GetPathRoot(path)).AvailableFreeSpace;}
    static bool HexName(string s,int len){return s.Length==len && s.All(c=>(c>='0' && c<='9')||(c>='a'&&c<='f'));}
    static IEnumerable<FileInfo> Walk(string dir,string layer,int depth,bool strict){
        Safe(dir);
        foreach(var e in new DirectoryInfo(dir).GetFileSystemInfos().OrderBy(x=>x.Name,Ord)){
            NoLink(e.Attributes,e.FullName);
            if((e.Attributes&FileAttributes.Directory)!=0){
                bool want=layer=="shaders"?(depth==0&&HexName(e.Name,2)):
                    ((depth==0&&e.Name=="blobs")||(depth==1&&HexName(e.Name,2)));
                if(want){foreach(var f in Walk(e.FullName,layer,depth+1,strict))yield return f;}
                else if(strict)Fail("Unexpected staged directory: "+e.FullName);
            }else{
                bool want=layer=="shaders"?(depth==1&&HexName(e.Name,62)):
                    ((depth==2&&HexName(e.Name,30))||(depth==0&&Aux.Contains(e.Name)));
                if(want)yield return (FileInfo)e;
                else if(strict)Fail("Unexpected staged file: "+e.FullName);
            }
        }
    }
    // Hash all relative names, lengths and exact UTC FILETIMEs without reading all payloads.
    // Hash the bytes of the first eligible file (<2 MiB) in each of six deterministic buckets.
    static RebirthCacheReport Scan(string root,string[] layers,long cluster,bool strict,string to,long reserve,bool guard){
        var r=new RebirthCacheReport(); var hits=new HashSet<string>(Ord);
        using(var inv=SHA256.Create())using(var samples=SHA256.Create()){
            foreach(var layer in layers) {
                var folder=Path.Combine(root,layer);
                Safe(folder);
                long start=r.Entries; var prefix=root.Length+1;
                foreach(var f in Walk(folder,layer,0,strict)){
                    var rel=f.FullName.Substring(prefix); var len=f.Length; var ts=f.LastWriteTimeUtc.Ticks;
                    Feed(inv,rel.Replace('\\','/')+"\0"+len.ToString(System.Globalization.CultureInfo.InvariantCulture)+"\0"+ts.ToString(System.Globalization.CultureInfo.InvariantCulture)+"\n");
                    r.Entries++;r.Bytes+=len;r.ClusterBytes+=((len+cluster-1)/cluster)*cluster;
                    if(to!=null) {
                        if((r.Entries%512)==1)Idle(guard);
                        // Disk space can change during a long local copy. Check the next file,
                        // rounded to NTFS clusters, not only the first file of a large batch.
                        long alloc=checked(((len+cluster-1)/cluster)*cluster);
                        if(Free(to)-reserve < alloc+8L*1024*1024) Fail("Free-space floor reached; unpublished stage retained.");
                        var target=Path.Combine(to,rel);
                        Directory.CreateDirectory(Path.GetDirectoryName(target));
                        // Copy only the unnamed stream into a NEW file. CopyFileW can propagate ADS.
                        using(var input=new FileStream(f.FullName,FileMode.Open,FileAccess.Read,FileShare.Read,65536,FileOptions.SequentialScan))
                        using(var output=new FileStream(target,FileMode.CreateNew,FileAccess.Write,FileShare.None,65536,FileOptions.SequentialScan))
                            input.CopyTo(output,65536);
                        File.SetLastWriteTimeUtc(target,f.LastWriteTimeUtc);
                    }
                    var bucket=f.Directory.Name;
                    if(len>0&&len<=2*1024*1024&&(bucket=="00"||bucket=="40"||bucket=="80"||bucket=="bf"||bucket=="fe"||bucket=="ff")&&hits.Add(layer+"/"+bucket)){
                        using(var sha=SHA256.Create())using(var stream=File.OpenRead(f.FullName))Feed(samples,rel+"\0"+Hex(sha.ComputeHash(stream))+"\n");
                    }
                }
                if(r.Entries==start)Fail("No usable cache files in "+folder);
            }
            r.InventorySHA256=Finish(inv);r.SampleSHA256=Finish(samples);
        }return r;
    }
    static void Same(RebirthCacheReport a,RebirthCacheReport b){
        if(a.Entries!=b.Entries || a.Bytes!=b.Bytes || a.InventorySHA256!=b.InventorySHA256 || a.SampleSHA256!=b.SampleSHA256)Fail("Inventory/sample mismatch; no further layer will be published.");
    }
    public static RebirthCacheReport Run(string someSource,string someDest,string[] input,bool apply,long reserve,bool guard){
        var src=Norm(someSource);var dst=Norm(someDest);
        var layers=input.Distinct(Ord).OrderBy(x=>x=="shaders"?0:1).ToArray();
        if(layers.Length==0||layers.Any(x=>x!="shaders"&&x!="pipelines")||reserve<0) Fail("Invalid cache seed request.");
        if(Within(src,dst)||Within(dst,src))Fail("Source and destination must be disjoint.");
        Safe(src);Safe(dst);
        if(File.Exists(dst))Fail("Destination is a file.");
        uint sectors,bps,unused,total;var driveRoot=Path.GetPathRoot(dst);
        if(!GetDiskFreeSpace(driveRoot,out sectors,out bps,out unused,out total))Fail("Cannot establish allocation-unit size.");
        var cluster=checked((long)sectors*bps);if(cluster<=0)Fail("Invalid allocation-unit size.");
        if(Directory.Exists(dst) && Directory.EnumerateFileSystemEntries(dst).Any())
            Fail("Destination is not empty; existing layers, hardlinks or unverified files cannot be reused.");
        if(apply)Idle(guard);
        var plan=Scan(src,layers,cluster,false,null,0,false);plan.Destination=dst;plan.Layers=string.Join("+",layers);plan.ClusterSize=cluster;plan.Reserve=reserve;
        plan.FreeBefore=Free(dst);plan.FreeAfter=plan.FreeBefore;
        plan.MetadataAllowance=checked(plan.Entries*1024L + 64L*1024*1024);
        if(!apply)return plan;
        if(plan.FreeBefore-reserve<plan.ClusterBytes+plan.MetadataAllowance)Fail("Insufficient free space for selected layers and reserve; no files copied.");
        Idle(guard);Safe(src);Safe(dst);
        string parent=Path.GetDirectoryName(dst);if(String.IsNullOrEmpty(parent))Fail("Missing safe destination parent.");
        Directory.CreateDirectory(parent);Safe(parent);
        if(Directory.EnumerateFileSystemEntries(parent,".cache-seed-*").Any())Fail("Previous cache seed stage exists; inspect it before retrying.");
        string stage=Path.Combine(parent,".cache-seed-"+Guid.NewGuid().ToString("N"));Directory.CreateDirectory(stage);
        bool published=false;
        try{
            var copy=Scan(src,layers,cluster,false,stage,reserve,guard);Same(plan,copy);
            Same(plan,Scan(stage,layers,cluster,true,null,0,false));
            Same(plan,Scan(src,layers,cluster,false,null,0,false));
            if(Free(stage)<reserve)Fail("Reserve not met; unpublished stage retained.");
            Idle(guard);Safe(dst);Safe(stage);
            // A single, no-replace same-volume rename publishes all selected layers.
            if(Directory.Exists(dst)){
                if(Directory.EnumerateFileSystemEntries(dst).Any())Fail("Destination changed; refusing overwrite.");
                Directory.Delete(dst,false); // NTFS refuses if any entry appeared since the check.
            }
            Directory.Move(stage,dst);published=true;plan.FreeAfter=Free(dst);
            if(plan.FreeAfter<reserve)Fail("Post-publication disk reserve not met; do not launch.");
            plan.Verified=true;return plan;
        }catch(Exception err){throw new IOException((published?"Cache published, final check failed at "+dst:"Seed stopped; inspect staged path "+stage)+". "+err.Message,err);}
    }
}
'@
}
if ($MyInvocation.InvocationName -eq '.') {return}
if ($env:OS -ne 'Windows_NT') { throw 'Windows is required' }
$src=Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'app.skuza.vodka\cache'
$dst=Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'app.otormund.vodkarebirth\cache'
$stages=if($Layer -eq 'Both'){@('shaders','pipelines')}else{@($Layer.ToLowerInvariant())}
[RebirthCacheSeed]::Run($src,$dst,[string[]]$stages,[bool]$Apply,[long]20GB,$true)
