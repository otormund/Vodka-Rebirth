//! Exact optional community runtime launch authorization shared by launcher
//! and core. Installing a package is not activation; this only admits the
//! explicitly selected original option and held canonical member bytes.
use anyhow::{Context,Result,ensure,bail};
use std::{ffi::OsString,path::{Path,PathBuf}};

pub const INT8_MODES:&[&str]=&["auto-precision","auto-performance","m-int8","m-perf","l-int8","l-perf"];
pub const SELECTORS:&[&str]=&["LARP_DLSS_INT8","LARP_DLSS_INT8_DIR","LARP_DLSS_INT8_FG","LARP_MFG_UNLOCKER","REBIRTH_COMMUNITY_MFG_MULTIPLIER"];
#[derive(Debug,Clone,PartialEq,Eq)]
pub enum Choice { Int8{mode:String,fg:bool}, Mfg{multiplier:u32} }
#[derive(Clone,Copy)]
pub struct Member { pub name:&'static str,pub sha256:&'static str,pub exact_bytes:Option<u64> }
const fn member(name:&'static str,sha256:&'static str)->Member{Member{name,sha256,exact_bytes:None}}
pub const INT8:&[Member]=&[
    member("dlssg_sm86.dll","898190fe1521027cd6b3a2a881a2558a993be7dbf9c94ec90c6128e36f634a56"),
    member("dlssg_sm86/backend/sm86_backend.dll","2e73ff16db16cf75bd9aecfdbe918520c112db4595572602bab0be311e472fdb"),
    member("dlssg_sm86/kernels/fg_kernels.dll","1b98a185873edefbfac0fbc2874b1da85289b84c963d340f87c7cc5e7eaff7b3"),
    member("dlssg_sm86/runtime/nvngx_dlssg.dll","cadee1aa6db3907babdc3285da2aebc4553d92b89c38ba3eae8abd8bba1bea72"),
    member("dlssg_sm86/sr/nvngx_dlss.dll","858ccff96360c3098db9264cd6f13d04a027e09b6ce7ad5bbc297570e824b4f2"),
    member("dlssg_sm86/sr/sr_kernels.dll","da77fb2ee39137145545511b68a179c85942b32615ddc615dcc4807a9c48801c"),
    member("dlssg_sm86/rr/nvngx_dlssd.dll","8be37e0da7a04852a84e45315f7d231ca59a3c3c71f6b4ea9680e883966b3cbf"),
    member("dlssg_sm86/rr/rr_kernels.dll","66450c1e516c8341323adb95eb4b872b8165ee6bec0edc0c7919368c94d4cc7a"),
    member("THIRD_PARTY_NOTICES.txt","4963071aad4988b4b2323a35eb36ae0fbb23faba3d50be03cf0d85313f5206b9"),
];
pub const MFG:&[Member]=&[Member{name:"MFGUnlocker.dll",sha256:"ae31d1d40ad47c017e7a61c94b40ee828475ebc544bf4a84711c70b7fa46db7c",exact_bytes:Some(15_880_704)}];

impl Choice {
    pub fn folder(&self)->&'static str { match self {Self::Int8{..}=>"dlss-int8",Self::Mfg{..}=>"mfg"} }
    pub fn members(&self)->&'static [Member] { match self {Self::Int8{..}=>INT8,Self::Mfg{..}=>MFG} }
}
/// Inspect only the explicit environment emitted by the launch planner (or
/// the paired child). No inherited defaults or alternate paths are accepted.
pub fn requested(install:&Path,play:bool,get:impl Fn(&str)->Option<OsString>)->Result<Option<Choice>> {
    let mode=get("LARP_DLSS_INT8");
    let dir=get("LARP_DLSS_INT8_DIR");
    let fg=get("LARP_DLSS_INT8_FG");
    let mfg=get("LARP_MFG_UNLOCKER");
    let multiplier_hint=get("REBIRTH_COMMUNITY_MFG_MULTIPLIER");
    if mode.is_none()&&dir.is_none()&&fg.is_none()&&mfg.is_none()&&multiplier_hint.is_none(){return Ok(None)}
    ensure!(play,"Community runtimes are Play-only");
    if let Some(mfg)=mfg{
        ensure!(mode.is_none()&&dir.is_none()&&fg.is_none(),"INT8 and MFG cannot hook NGX together");
        ensure!(Path::new(&mfg)==install.join("mfg/MFGUnlocker.dll"),"MFG requires the canonical installed runtime");
        ensure!(get("LARP_XESS_FG").is_none(),"MFG cannot replace an active XeSS swapchain");
        let rate=multiplier_hint.context("MFG requires the original startup DLSS multiplier")?;
        let multiplier=match rate.to_str(){Some("2")=>2,Some("3")=>3,Some("4")=>4,_=>bail!("Invalid MFG startup multiplier")};
        ensure!(get("LARP_STREAMLINE_DIR").is_some_and(|v|Path::new(&v)==install.join("streamline")),"MFG requires canonical Streamline");
        return Ok(Some(Choice::Mfg{multiplier}))
    }
    ensure!(multiplier_hint.is_none(),"MFG multiplier without an MFG selection");
    let mode=mode.context("INT8 requires an explicit runtime mode")?;
    let mode=mode.to_str().filter(|m|INT8_MODES.contains(m)).context("Invalid original INT8 mode")?;
    ensure!(dir.is_some_and(|v|Path::new(&v)==install.join("dlss-int8")),"INT8 requires the canonical installed runtime");
    let fg=match fg.as_deref().and_then(|v|v.to_str()){None if fg.is_none()=>false,Some("1")=>true,_=>bail!("Invalid INT8 FG flag")};
    if fg {
        ensure!(get("LARP_XESS_FG").is_none()&&get("LARP_STREAMLINE_DIR").is_some_and(|v|Path::new(&v)==install.join("streamline")),
            "INT8 FG requires canonical Streamline without an active XeSS swapchain");
    }
    Ok(Some(Choice::Int8{mode:mode.to_owned(),fg}))
}

#[cfg(windows)]
pub fn pin(install:&Path,choice:&Choice)->Result<Vec<std::fs::File>> {
    use crate::rebirth_native_mod_policy::windows_files::{pin_file,pin_chain,pe_x64_dll};
    use crate::rebirth_experimental_policy::windows_files::sha256;
    use std::{collections::BTreeSet,fs,io::{Read,Seek,SeekFrom}};
    use std::os::windows::fs::MetadataExt;
    const MAX:u64=192*1024*1024;
    let root=install.join(choice.folder());
    let members=choice.members();
    let mut dirs=BTreeSet::new();
    let leaves:BTreeSet<PathBuf>=members.iter().map(|member|PathBuf::from(member.name)).collect();
    for path in &leaves {
        for parent in path.ancestors().skip(1).filter(|p|!p.as_os_str().is_empty()){dirs.insert(parent.to_owned());}
    }
    let mut pins=pin_chain(&root)?;
    // Catalog-owned parent directories and all immutable DLLs are held.
    // The only non-catalog output is the original generated INT8 INI/logs;
    // verify those paths plain but don't deny writes by the selected runtime.
    for dir in &dirs {pins.extend(pin_chain(&root.join(dir))?);}
    let int8=matches!(choice,Choice::Int8{..});
    let mut pending=vec![root.clone()];
    while let Some(dir)=pending.pop(){
        for entry in fs::read_dir(dir)?{
            let entry=entry?;
            let path=entry.path();
            let rel=path.strip_prefix(&root)?;
            let meta=fs::symlink_metadata(&path)?;
            ensure!(meta.file_attributes()&0x400==0,"Linked community runtime path");
            if leaves.contains(rel){ensure!(meta.is_file(),"Invalid community runtime member");}
            else if dirs.contains(rel){ensure!(meta.is_dir(),"Invalid community runtime directory");pending.push(path);}
            else if int8&&rel==Path::new("dlssg_sm86.ini"){
                ensure!(meta.is_file(),"Invalid INT8 configuration path");let _checked=pin_file(&path)?;
            }else if int8&&rel==Path::new("dlssg_sm86/logs"){
                ensure!(meta.is_dir(),"Invalid INT8 logs directory");
                pins.extend(pin_chain(&path)?);
                for child in fs::read_dir(&path)?{
                    let p=child?.path();
                    let m=fs::symlink_metadata(&p)?;
                    ensure!(m.is_file()&&m.file_attributes()&0x400==0,"Linked INT8 log path");
                    let _checked=pin_file(&p)?;
                }
            }else{bail!("Unexpected member in selected community runtime: {}",rel.display());}
        }
    }
    for member in members {
        let mut file=pin_file(&root.join(member.name)).with_context(||format!("Install or repair {}",member.name))?;
        let size=file.metadata()?.len();
        ensure!((1..=MAX).contains(&size)&&member.exact_bytes.is_none_or(|n|n==size),"Invalid installed runtime size: {}",member.name);
        ensure!(sha256((&mut file).take(size+1))?==member.sha256,"Installed runtime hash mismatch: {}",member.name);
        if member.name.ends_with(".dll"){file.seek(SeekFrom::Start(0))?;pe_x64_dll(&mut file,size)?;}
        file.seek(SeekFrom::Start(0))?;
        pins.push(file);
    }
    Ok(pins)
}

#[cfg(test)]
mod tests{
    use super::*;
    use std::collections::BTreeMap;
    fn ask(vars:&[(&str,&str)],play:bool)->Result<Option<Choice>>{
        let v:BTreeMap<_,_>=vars.iter().copied().collect();
        requested(Path::new("C:/rebirth/install"),play,|k|v.get(k).map(|s|OsString::from(*s)))
    }
    #[test]
    fn original_selectors_exact_canonical_play_only(){
        assert!(ask(&[],false).unwrap().is_none());
        assert_eq!(ask(&[("LARP_DLSS_INT8","m-int8"),("LARP_DLSS_INT8_DIR","C:/rebirth/install/dlss-int8")],true).unwrap(),
            Some(Choice::Int8{mode:"m-int8".into(),fg:false}));
        let mfg=[("LARP_MFG_UNLOCKER","C:/rebirth/install/mfg/MFGUnlocker.dll"),("REBIRTH_COMMUNITY_MFG_MULTIPLIER","3"),
            ("LARP_STREAMLINE_DIR","C:/rebirth/install/streamline")];
        assert_eq!(ask(&mfg,true).unwrap(),Some(Choice::Mfg{multiplier:3}));
        assert!(ask(&mfg,false).is_err());
        for v in [vec![("LARP_DLSS_INT8","m-int8")],
            vec![("LARP_DLSS_INT8_DIR","C:/rebirth/install/dlss-int8")],
            vec![("LARP_DLSS_INT8","m-int8"),("LARP_DLSS_INT8_DIR","C:/other")],
            vec![("LARP_DLSS_INT8","off"),("LARP_DLSS_INT8_DIR","C:/rebirth/install/dlss-int8")],
            vec![("LARP_DLSS_INT8","m-int8"),("LARP_DLSS_INT8_DIR","C:/rebirth/install/dlss-int8"),("LARP_DLSS_INT8_FG","1")],
            vec![("LARP_MFG_UNLOCKER","C:/other/MFGUnlocker.dll"),("REBIRTH_COMMUNITY_MFG_MULTIPLIER","3")],
            vec![("LARP_MFG_UNLOCKER","C:/rebirth/install/mfg/MFGUnlocker.dll"),("LARP_DLSS_INT8","m-int8")]]{
            assert!(ask(&v,true).is_err(),"{v:?}");
        }
    }
    #[test]
    fn exact_immutable_package_inventory(){
        assert_eq!(INT8.len(),9);assert_eq!(MFG.len(),1);
        assert_eq!(MFG[0].exact_bytes,Some(15_880_704));
        for m in INT8.iter().chain(MFG){assert_eq!(m.sha256.len(),64);}
    }
}