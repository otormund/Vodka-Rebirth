//! Alternate state roots are a local, explicitly registered Rebirth-only
//! capability. No discovery, adoption, moving or copying is done here.
use super::{check, rejected, ID};
use std::{
    fs::{self,File,OpenOptions}, io::{self,Read,Write}, path::{Component,Path,PathBuf},
};

pub const MARKER: &str = ".vodka-rebirth-state-root-v1";
const REGISTRY: &str = "state-roots-v1";
const LIMIT:u64=16*1024;
const HEADER:&str="app.otormund.vodkarebirth/state-root-v1\n";

fn valid_kind(kind:&str)->bool{matches!(kind,"data"|"cache")}
fn nonce_ok(id:&str)->bool{id.len()==32&&id.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))}
fn text(path:&Path)->io::Result<&str>{path.to_str().filter(|s|!s.chars().any(char::is_control)).ok_or_else(||rejected("Invalid Rebirth state path encoding"))}
fn compare(path:&Path)->String{
    let s=path.to_string_lossy();
    s.strip_prefix(r"\\?\").unwrap_or(&s).replace('\\',"/").trim_end_matches('/').to_lowercase()
}
fn equal(a:&Path,b:&Path)->bool{compare(a)==compare(b)}
pub fn overlaps(a:&Path,b:&Path)->bool{
    let (a,b)=(compare(a),compare(b));
    a==b || b.strip_prefix(&a).is_some_and(|s|s.starts_with('/')) || a.strip_prefix(&b).is_some_and(|s|s.starts_with('/'))
}
fn normal(name:&std::ffi::OsStr)->bool{
    let Some(s)=name.to_str() else{return false};
    if s.is_empty() || s.ends_with(['.',' ']) || s.contains([':', '~','<','>','"','|','*','?']) || s.chars().any(char::is_control){return false;}
    let stem=s.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    !matches!(stem.as_str(),"CON"|"PRN"|"AUX"|"NUL"|"CONIN$"|"CONOUT$"|"CLOCK$")
        && !["COM","LPT"].iter().any(|p|stem.strip_prefix(p).is_some_and(|n|matches!(n,"0"|"1"|"2"|"3"|"4"|"5"|"6"|"7"|"8"|"9"|"¹"|"²"|"³")))
}
#[cfg(windows)]
mod win{
    use super::*;
    use std::os::windows::{fs::{MetadataExt,OpenOptionsExt},io::AsRawHandle};
    #[repr(C)] #[derive(Default)]
    struct FileInfo{attrs:u32,creation:[u32;2],access:[u32;2],write:[u32;2],volume:u32,size_high:u32,size_low:u32,links:u32,index_high:u32,index_low:u32}
    #[link(name="kernel32")]
    unsafe extern "system"{
        fn GetDriveTypeW(root:*const u16)->u32;
        fn GetFileInformationByHandle(handle:*mut core::ffi::c_void,info:*mut FileInfo)->i32;
    }
    pub(super) fn fixed( letter:u8)->bool{
        let root=[letter as u16,b':' as u16,b'\\' as u16,0];
        // SAFETY: exact terminated DOS drive root.
        (unsafe{GetDriveTypeW(root.as_ptr())})==3
    }
    pub(super) fn read_file(path:&Path)->io::Result<File>{
        let file=OpenOptions::new().read(true).share_mode(1).custom_flags(0x00200000).open(path)?;
        let mut info=FileInfo::default();
        // SAFETY: live file handle and Win32 BY_HANDLE_FILE_INFORMATION layout.
        if unsafe{GetFileInformationByHandle(file.as_raw_handle(),&mut info)}==0 || info.links!=1 || info.attrs&0x410!=0{
            return Err(rejected("Linked or non-regular Rebirth ownership record"));
        }
        Ok(file)
    }
    pub(super) fn pin_dir(path:&Path)->io::Result<File>{
        let file=OpenOptions::new().read(true).access_mode(0x81).share_mode(3).custom_flags(0x02200000).open(path)?;
        let meta=file.metadata()?;
        if !meta.is_dir()||meta.file_attributes()&0x400!=0{return Err(rejected("Linked Rebirth state folder"));}
        Ok(file)
    }
    pub(super) fn disk(path:&Path,require_fixed:bool,allow_root:bool)->io::Result<()> {
        use std::path::Prefix;
        let mut parts=path.components();
        let letter=match parts.next(){Some(Component::Prefix(p))=>match p.kind(){Prefix::Disk(l)=>l,_=>return Err(rejected("Select an ordinary fixed local drive"))},_=>return Err(rejected("Select an ordinary fixed local drive"))};
        if matches!(letter.to_ascii_uppercase(),b'G'|b'T') || require_fixed&&!fixed(letter) || !matches!(parts.next(),Some(Component::RootDir)){
            return Err(rejected("Select a fixed local drive other than the title's reserved G: and T: drives"));
        }
        if !parts.all(|c|matches!(c,Component::Normal(n) if normal(n)))||(!allow_root&&path.parent().is_none()){return Err(rejected("Unsafe Rebirth state folder component"));}
        Ok(())
    }
}
#[cfg(not(windows))]
mod win{
    use super::*;
    pub(super) fn disk(_:&Path,_:bool,_:bool)->io::Result<()>{Err(rejected("Alternate Rebirth state folders require Windows"))}
    pub(super) fn read_file(_: &Path)->io::Result<File>{Err(rejected("Alternate Rebirth state folders require Windows"))}
    pub(super) fn pin_dir(_: &Path)->io::Result<File>{Err(rejected("Alternate Rebirth state folders require Windows"))}
}

fn metadata(path:&Path)->io::Result<Option<fs::Metadata>>{
    match fs::symlink_metadata(path){
        Ok(m)=>Ok(Some(m)),
        Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(None),
        Err(e)=>Err(e),
    }
}
fn canonical_dir(path:&Path)->io::Result<PathBuf>{
    check(path)?;
    if !fs::metadata(path)?.is_dir(){return Err(rejected("Expected a Rebirth state folder"));}
    let path=path.canonicalize()?;
    let s=text(&path)?;
    let path=PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(s));
    win::disk(&path,true,true)?;
    check(&path)?;
    Ok(path)
}
fn proposed(path:&Path)->io::Result<PathBuf>{
    win::disk(path,true,false)?;
    check(path)?;
    if metadata(path)?.is_some(){return canonical_dir(path);}
    let parent=canonical_dir(path.parent().ok_or_else(||rejected("Select an existing parent folder"))?)?;
    Ok(parent.join(path.file_name().ok_or_else(||rejected("Select a dedicated folder"))?))
}
fn protected(base:&Path,path:&Path,game:Option<&Path>)->io::Result<()>{
    if overlaps(base,path)||game.is_some_and(|g|g.is_absolute()&&overlaps(g,path)){
        return Err(rejected("The state folder overlaps the Rebirth installation or the title"));
    }
    for dir in path.ancestors(){
        let name=dir.file_name().and_then(|n|n.to_str()).unwrap_or("").to_ascii_lowercase();
        if matches!(name.as_str(),"vodka"|"vodka lowspec"|"app.skuza.vodka"|"app.skuza.vodka-launcher"|"larpmorebetter"|"larpmorebetter-0.8.1"|"larp more better"|"larpcity"|"windows"|"program files"|"program files (x86)"|"programdata"|"$recycle.bin"|"system volume information"){
            return Err(rejected("Do not place Rebirth writable state in a legacy port or system directory"));
        }
        for marker in [".git",".larp-root","vodka.exe","vodka-launcher.exe","larp.exe","larp-launcher.exe","lmb.exe","larpmorebetter.exe","game_scarlett_master.exe","MicrosoftGame.config","MicrosoftGame.Config.txt",".vise-install-manifest.json"]{
            if metadata(&dir.join(marker))?.is_some(){return Err(rejected("Select a folder outside game, other port and source directories"));}
        }
    }
    Ok(())
}
fn read_record(path:&Path)->io::Result<String>{
    check(path)?;
    let mut file=win::read_file(path)?;
    let size=file.metadata()?.len();
    if size==0||size>LIMIT{return Err(rejected("Invalid Rebirth ownership record size"));}
    let mut raw=Vec::new();
    (&mut file).take(LIMIT+1).read_to_end(&mut raw)?;
    if raw.len() as u64!=size{return Err(rejected("Changed Rebirth ownership record"));}
    String::from_utf8(raw).map_err(|_|rejected("Invalid Rebirth ownership record encoding"))
}
fn marker(kind:&str,id:&str)->String{format!("{HEADER}kind={kind}\nid={id}\n")}
fn read_marker(path:&Path)->io::Result<(String,String)>{
    let raw=read_record(&path.join(MARKER))?;
    let body=raw.strip_prefix(HEADER).ok_or_else(||rejected("Unrecognized Rebirth ownership marker"))?;
    let (kind,tail)=body.strip_prefix("kind=").and_then(|s|s.split_once('\n')).ok_or_else(||rejected("Invalid state ownership marker"))?;
    let id=tail.strip_prefix("id=").and_then(|s|s.strip_suffix('\n')).ok_or_else(||rejected("Invalid state ownership marker"))?;
    if !valid_kind(kind)||!nonce_ok(id)||marker(kind,id)!=raw{return Err(rejected("Invalid state ownership marker"));}
    Ok((kind.to_owned(),id.to_owned()))
}
fn registration(kind:&str,id:&str,path:&Path)->io::Result<String>{Ok(format!("{}path={}\n",marker(kind,id),text(path)?))}
fn read_registration(base:&Path,id:&str)->io::Result<(String,PathBuf)>{
    if !nonce_ok(id){return Err(rejected("Invalid state ownership ID"));}
    let raw=read_record(&base.join(REGISTRY).join(format!("{id}.txt")))?;
    let body=raw.strip_prefix(HEADER).ok_or_else(||rejected("Invalid local Rebirth state registration"))?;
    let (kind,tail)=body.strip_prefix("kind=").and_then(|s|s.split_once('\n')).ok_or_else(||rejected("Invalid state registration"))?;
    let (record_id,tail)=tail.strip_prefix("id=").and_then(|s|s.split_once('\n')).ok_or_else(||rejected("Invalid state registration"))?;
    let path=PathBuf::from(tail.strip_prefix("path=").and_then(|s|s.strip_suffix('\n')).ok_or_else(||rejected("Invalid state registration"))?);
    if !valid_kind(kind)||record_id!=id||registration(kind,id,&path)?!=raw{return Err(rejected("Invalid state registration"));}
    win::disk(&path,false,false)?;
    Ok((kind.to_owned(),path))
}
fn ensure_no_prior_overlap(base:&Path,chosen:&Path)->io::Result<()>{
    let dir=base.join(REGISTRY);
    check(&dir)?;
    if metadata(&dir)?.is_none(){return Ok(());}
    for (i,entry) in fs::read_dir(&dir)?.enumerate(){
        if i>=64{return Err(rejected("Too many registered Rebirth state folders"));}
        let entry=entry?;
        let fname=entry.file_name().into_string().map_err(|_|rejected("Invalid state registration name"))?;
        let id=fname.strip_suffix(".txt").filter(|s|nonce_ok(s)).ok_or_else(||rejected("Unexpected state registry member"))?;
        let (_,old)=read_registration(base,id)?;
        if overlaps(&old,chosen){return Err(rejected("The folder overlaps an existing Rebirth state registration"));}
    }
    Ok(())
}

pub fn resolve(base:&Path,kind:&str,explicit:Option<&Path>)->io::Result<PathBuf>{
    if !valid_kind(kind){return Err(rejected("Unknown Rebirth state directory"));}
    let expected=base.join(kind);
    let Some(path)=explicit.filter(|p|!equal(p,&expected)) else{
        check(&expected)?;
        if metadata(&expected)?.is_some_and(|m|!m.is_dir()){return Err(rejected("Rebirth state directory is a file"));}
        return Ok(expected);
    };
    let actual=proposed(path)?;
    protected(base,&actual,None)?;
    if !actual.is_dir(){return Err(rejected("Registered Rebirth state folder is unavailable"));}
    let (marker_kind,id)=read_marker(&actual).map_err(|_|rejected("Select an explicitly registered Rebirth-only state folder"))?;
    let (registered_kind,registered_path)=read_registration(base,&id)?;
    if marker_kind!=kind||registered_kind!=kind||!equal(&actual,&registered_path){
        return Err(rejected("Rebirth state ownership does not match the selected folder and purpose"));
    }
    Ok(actual)
}
fn require_empty(path:&Path)->io::Result<()>{
    if fs::read_dir(path)?.next().transpose()?.is_some(){return Err(rejected("Select an empty new folder or an already registered Rebirth folder"));}
    Ok(())
}
fn write_new(path:&Path,bytes:&[u8])->io::Result<()>{
    check(path)?;
    let mut file=OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}
pub fn register(base:&Path,kind:&str,chosen:&Path,other:&Path,game:Option<&Path>,nonce:&str)->io::Result<PathBuf>{
    if !valid_kind(kind)||!nonce_ok(nonce){return Err(rejected("Invalid Rebirth state registration request"));}
    let default=base.join(kind);
    if equal(chosen,&default){
        let chosen=resolve(base,kind,Some(chosen))?;
        if overlaps(&chosen,other)||game.is_some_and(|g|g.is_absolute()&&overlaps(g,&chosen)){
            return Err(rejected("State folders must not overlap the title or each other"));
        }
        return Ok(chosen);
    }
    let chosen=proposed(chosen)?;
    protected(base,&chosen,game)?;
    if overlaps(&chosen,other){return Err(rejected("Data and cache folders must be separate"));}
    if let Ok(owned)=resolve(base,kind,Some(&chosen)){return Ok(owned);}
    ensure_no_prior_overlap(base,&chosen)?;
    if metadata(&chosen)?.is_some(){require_empty(&chosen)?;}
    // Only an explicitly chosen new leaf, never recursive folder creation or
    // copying/removing any old files. A partial marker is not authorization.
    if metadata(&chosen)?.is_none(){fs::create_dir(&chosen)?;}
    let _pin=win::pin_dir(&chosen)?;
    check(&chosen)?;
    require_empty(&chosen)?;
    let registry=base.join(REGISTRY);
    check(&registry)?;
    if metadata(&registry)?.is_none(){fs::create_dir(&registry)?;}
    let _registry_pin=win::pin_dir(&registry)?;
    let record=registry.join(format!("{nonce}.txt"));
    if metadata(&record)?.is_some(){return Err(rejected("State ownership ID already exists"));}
    write_new(&chosen.join(MARKER),marker(kind,nonce).as_bytes())?;
    let entries=fs::read_dir(&chosen)?.collect::<io::Result<Vec<_>>>()?;
    if entries.len()!=1||entries[0].file_name()!=MARKER{return Err(rejected("New state folder changed before registration"));}
    write_new(&record,registration(kind,nonce,&chosen)?.as_bytes())?;
    resolve(base,kind,Some(&chosen))
}

/// Hold the alternate ownership records and root directory names for the
/// duration of the authorized operation. Ordinary default roots remain
/// implicit; the guards elsewhere already check their ancestry.
pub fn pin_pair(base:&Path,data:&Path,cache:&Path,game:Option<&Path>)->io::Result<Vec<File>>{
    let (data,cache)=validate_pair(base,data,cache,game)?;
    let mut pins=Vec::new();
    for (kind,path) in [("data",&data),("cache",&cache)]{
        if equal(&base.join(kind),path){continue;}
        pins.push(win::pin_dir(path)?);
        pins.push(win::read_file(&path.join(MARKER))?);
        let (marker_kind,id)=read_marker(path)?;
        if marker_kind!=kind{return Err(rejected("State ownership changed before launch"));}
        pins.push(win::read_file(&base.join(REGISTRY).join(format!("{id}.txt")))?);
    }
    // Read again while all exact records are protected against writes/deletion.
    validate_pair(base,&data,&cache,game)?;
    Ok(pins)
}
pub fn validate_pair(base:&Path,data:&Path,cache:&Path,game:Option<&Path>)->io::Result<(PathBuf,PathBuf)>{
    let data=resolve(base,"data",Some(data))?;
    let cache=resolve(base,"cache",Some(cache))?;
    if overlaps(&data,&cache)||game.is_some_and(|g|g.is_absolute()&&(overlaps(g,&data)||overlaps(g,&cache))){
        return Err(rejected("State folders must not overlap the title or each other"));
    }
    Ok((data,cache))
}

#[cfg(all(test,windows))]
mod tests{
    use super::*;
    use std::sync::atomic::{AtomicU64,Ordering};
    static SEQ:AtomicU64=AtomicU64::new(0);
    const A:&str="0123456789abcdef0123456789abcdef";
    const B:&str="abcdef0123456789abcdef0123456789";
    struct Fixture{root:PathBuf,base:PathBuf}
    impl Fixture{
        fn new()->Self{
            let temp=std::env::temp_dir().canonicalize().unwrap();
            let temp_text=temp.to_str().unwrap().strip_prefix(r"\\?\").unwrap_or(temp.to_str().unwrap());
            let root=PathBuf::from(temp_text).join(format!("rebirth-state-fixture-{}-{}",std::process::id(),SEQ.fetch_add(1,Ordering::Relaxed)));
            fs::create_dir(&root).unwrap();
            let base=root.join(ID);
            fs::create_dir(&base).unwrap();
            Self{root,base}
        }
    }
    impl Drop for Fixture{
        fn drop(&mut self){
            // All fixture paths are uniquely owned, no OS/user state.
            assert!(self.root.file_name().unwrap().to_string_lossy().starts_with("rebirth-state-fixture-"));
            fs::remove_dir_all(&self.root).unwrap();
        }
    }
    #[test]
    fn default_roots_stay_implicit_and_read_only(){
        let f=Fixture::new();
        assert_eq!(resolve(&f.base,"data",None).unwrap(),f.base.join("data"));
        assert_eq!(resolve(&f.base,"cache",Some(&f.base.join("cache"))).unwrap(),f.base.join("cache"));
        assert!(!f.base.join(REGISTRY).exists());assert!(!f.base.join("data").exists());
    }
    #[test]
    fn register_dedicated_root_once_and_reuse_without_changing_existing_contents(){
        let f=Fixture::new();let custom=f.root.join("custom data");let other=f.base.join("cache");
        fs::create_dir(&custom).unwrap();
        assert!(resolve(&f.base,"data",Some(&custom)).is_err());
        let got=register(&f.base,"data",&custom,&other,None,A).unwrap();assert_eq!(got,custom);
        assert!(custom.join(MARKER).is_file());assert!(f.base.join(REGISTRY).join(format!("{A}.txt")).is_file());
        fs::write(custom.join("settings.ini"),b"fixture settings").unwrap();
        let read=resolve(&f.base,"data",Some(&custom)).unwrap();assert_eq!(read,got);
        assert_eq!(register(&f.base,"data",&custom,&other,None,B).unwrap(),got);
        assert_eq!(fs::read(custom.join("settings.ini")).unwrap(),b"fixture settings");
        assert!(resolve(&f.base,"cache",Some(&custom)).is_err());
        assert!(!f.base.join("data").exists());
    }
    #[test]
    fn unowned_nonempty_old_port_source_and_game_overlap_never_get_marker(){
        let f=Fixture::new();let other=f.base.join("data");
        let occupied=f.root.join("old data");fs::create_dir(&occupied).unwrap();fs::write(occupied.join("save"),b"foreign").unwrap();
        assert!(register(&f.base,"cache",&occupied,&other,None,A).is_err());assert!(!occupied.join(MARKER).exists());
        let source=f.root.join("source");fs::create_dir(&source).unwrap();fs::write(source.join(".larp-root"),b"source").unwrap();
        let game=f.root.join("game");fs::create_dir(&game).unwrap();fs::write(game.join("game_scarlett_master.exe"),b"fixture").unwrap();
        let old=f.root.join("VODKA");fs::create_dir(&old).unwrap();fs::write(old.join("vodka.exe"),b"fixture").unwrap();
        for bad in [source.join("empty"),game.join("empty"),old.join("empty"),f.base.join("new cache")]{
            assert!(register(&f.base,"cache",&bad,&other,Some(&game),A).is_err(),"{bad:?}");
            assert!(!bad.exists());
        }
        assert!(!f.base.join(REGISTRY).exists());
    }
    #[test]
    fn marker_kind_owner_and_registry_identity_are_bound_to_exact_path(){
        let f=Fixture::new();let owned=f.root.join("owned");let other=f.base.join("data");
        register(&f.base,"cache",&owned,&other,None,A).unwrap();
        let marker=fs::read(owned.join(MARKER)).unwrap();
        let foreign=f.root.join("foreign");fs::create_dir(&foreign).unwrap();fs::write(foreign.join(MARKER),&marker).unwrap();
        assert!(resolve(&f.base,"cache",Some(&foreign)).is_err());
        assert!(register(&f.base,"cache",&foreign,&other,None,B).is_err());
        fs::write(owned.join(MARKER),b"tampered").unwrap();
        assert!(resolve(&f.base,"cache",Some(&owned)).is_err());
        assert!(register(&f.base,"cache",&owned,&other,None,B).is_err());
    }
    #[test]
    fn linked_marker_is_rejected_and_running_ownership_records_cannot_be_changed(){
        let f=Fixture::new();let data=f.root.join("owned");let cache=f.base.join("cache");
        register(&f.base,"data",&data,&cache,None,A).unwrap();
        let marker=data.join(MARKER);
        let linked=f.root.join("marker alias");
        fs::hard_link(&marker,&linked).unwrap();
        assert!(resolve(&f.base,"data",Some(&data)).is_err());
        fs::remove_file(linked).unwrap();
        let pins=pin_pair(&f.base,&data,&cache,None).unwrap();
        assert!(fs::write(&marker,b"tampered").is_err());
        assert!(fs::remove_file(&marker).is_err());
        assert!(fs::write(f.base.join(REGISTRY).join(format!("{A}.txt")),b"tampered").is_err());
        drop(pins);
        assert_eq!(resolve(&f.base,"data",Some(&data)).unwrap(),data);
    }
    #[test]
    fn pair_and_prior_roots_cannot_overlap_even_if_new_child_is_empty(){
        let f=Fixture::new();let data=f.root.join("data elsewhere");let cache=f.root.join("cache elsewhere");
        register(&f.base,"data",&data,&f.base.join("cache"),None,A).unwrap();
        register(&f.base,"cache",&cache,&data,None,B).unwrap();
        assert_eq!(validate_pair(&f.base,&data,&cache,None).unwrap(),(data.clone(),cache.clone()));
        assert!(validate_pair(&f.base,&data,&data,None).is_err());
        assert!(validate_pair(&f.base,&data,&cache,Some(&data)).is_err());
        let child=data.join("empty");fs::create_dir(&child).unwrap();
        assert!(register(&f.base,"cache",&child,&f.base.join("data"),None,"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").is_err());
        assert!(!child.join(MARKER).exists());
    }
}
