use super::*;
use std::cell::Cell;

fn fixture() -> Result<(tempfile::TempDir, PathBuf, Vec<DownloadSpec>)> {
    let temp = tempfile::tempdir()?;
    let base = temp.path().join("rebirth");
    fs::create_dir_all(base.join("install"))?;
    let files = vec![spec("first.dll", b"new first"), spec("nested/second.dll", b"new second")];
    let staged=staged_dir(&base,"dlss-int8");
    fs::create_dir_all(staged.join("nested"))?;
    fs::write(staged.join("first.dll"),b"new first")?;
    fs::write(staged.join("nested/second.dll"),b"new second")?;
    Ok((temp,base,files))
}
fn spec(name:&'static str,bytes:&[u8])->DownloadSpec{
    let pin=Box::leak(format!("{:x}",Sha256::digest(bytes)).into_boxed_str());
    DownloadSpec{member:Member::new(name,"",pin),url:"",max_bytes:128,exact_bytes:Some(bytes.len() as u64)}
}
fn run(base:&Path,files:&[DownloadSpec],before:impl FnOnce()->Result<()>) -> Result<()> {
    let pinned=PinnedInstall::pin(&base.join("install"))?;
    install_staged_at(base,&pinned,"dlss-int8",files,&InstallBatch::new(false),before,|_,_| ())
}
#[test]
fn canonical_five_upstream_destinations_and_pinned_member_inventory(){
    let expected=[("dlss-latewarp","dlss","nvngx_latewarp.dll"),("dlss-nr","dlss","nvngx_dlssnr.dll"),
        ("dlss-nr-compat","dlss-nr-compat","nvngx_dlssnr.dll"),("dlss-int8","dlss-int8","dlssg_sm86.dll"),("mfg","mfg","MFGUnlocker.dll")];
    for (id,folder,member) in expected{
        let p=package(id).unwrap();
        assert_eq!(p.folder,folder);
        assert!(p.members.iter().any(|m|m.name==member));
        assert_eq!(inspection_members(id).unwrap().len(),p.members.len());
    }
    assert!(inspection_members("agility").is_none());
    assert!(inspection_members("../mfg").is_none());
}
#[test]
fn staged_download_is_not_installed_then_manual_copy_and_repair_actual_files() -> Result<()>{
    let (_temp,base,files)=fixture()?;
    let target=base.join("install/dlss-int8");
    assert_eq!(state_at(&base,"dlss-int8",&files),"matched");
    assert!(!target.exists());
    let called=Cell::new(0);
    run(&base,&files,||{called.set(called.get()+1);Ok(())})?;
    assert_eq!(called.get(),1);
    assert_eq!(fs::read(target.join("first.dll"))?,b"new first");
    assert_eq!(fs::read(target.join("nested/second.dll"))?,b"new second");
    assert_eq!(fs::read(staged_dir(&base,"dlss-int8").join("first.dll"))?,b"new first");
    fs::write(target.join("first.dll"),b"old broken")?;
    run(&base,&files,||{called.set(called.get()+1);Ok(())})?;
    assert_eq!(called.get(),2);
    assert_eq!(fs::read(target.join("first.dll"))?,b"new first");
    run(&base,&files,||panic!("verified actual files must not enter commit"))?;
    assert!(!base.join("install/dlss").exists());
    Ok(())
}
#[test]
fn source_tampering_and_destination_links_fail_before_publication() -> Result<()>{
    let (_temp,base,files)=fixture()?;
    let staged=staged_dir(&base,"dlss-int8");
    fs::write(staged.join("nested/second.dll"),b"bad")?;
    assert!(run(&base,&files,||panic!("bad source must not commit")).is_err());
    assert!(!base.join("install/dlss-int8").exists());
    fs::write(staged.join("nested/second.dll"),b"new second")?;
    let target=base.join("install/dlss-int8");fs::create_dir(&target)?;
    let outside=base.join("outside.dll");fs::write(&outside,b"keep")?;
    fs::hard_link(&outside,target.join("first.dll"))?;
    assert!(run(&base,&files,||panic!("linked destination must not commit")).is_err());
    assert_eq!(fs::read(&outside)?,b"keep");
    assert!(!target.join("nested/second.dll").exists());
    Ok(())
}
#[test]
fn nested_destination_race_rolls_back_prior_repaired_member_without_clobbering() -> Result<()> {
    let (_temp,base,files)=fixture()?;
    let target=base.join("install/dlss-int8");fs::create_dir(&target)?;
    fs::write(target.join("first.dll"),b"old first")?;
    assert!(run(&base,&files,||{
        fs::write(target.join("nested/second.dll"),b"racing outside writer")?;
        Ok(())
    }).is_err());
    assert_eq!(fs::read(target.join("first.dll"))?,b"old first");
    assert_eq!(fs::read(target.join("nested/second.dll"))?,b"racing outside writer");
    assert_eq!(fs::read(staged_dir(&base,"dlss-int8").join("nested/second.dll"))?,b"new second");
    Ok(())
}
#[test]
fn isolated_destination_extra_and_automatic_mode_refused_without_source_changes() -> Result<()> {
    let (_temp,base,files)=fixture()?;
    let target=base.join("install/dlss-int8");fs::create_dir(&target)?;
    fs::write(target.join("foreign.dll"),b"keep")?;
    assert!(run(&base,&files,||panic!("foreign entry must not commit")).is_err());
    assert_eq!(fs::read(target.join("foreign.dll"))?,b"keep");
    let pinned=PinnedInstall::pin(&base.join("install"))?;
    assert!(install_staged_at(&base,&pinned,"dlss-int8",&files,&InstallBatch::new(true),||panic!("automatic install"),|_,_|()).is_err());
    Ok(())
}
#[test]
fn shared_dlss_install_never_touches_normal_sr_rr_or_licenses() -> Result<()> {
    let temp=tempfile::tempdir()?;
    let base=temp.path().join("rebirth");
    let dir=base.join("install/dlss");
    fs::create_dir_all(&dir)?;
    for name in ["nvngx_dlss.dll","nvngx_dlssd.dll","NVIDIA-DLSS-310.9.16-LICENSE.txt"]{
        fs::write(dir.join(name),name.as_bytes())?;
    }
    let source=staged_dir(&base,"dlss-latewarp");
    fs::create_dir_all(&source)?;
    fs::write(source.join("nvngx_latewarp.dll"),b"fixture latewarp")?;
    let files=[spec("nvngx_latewarp.dll",b"fixture latewarp")];
    let pinned=PinnedInstall::pin(&base.join("install"))?;
    install_staged_at(&base,&pinned,"dlss-latewarp",&files,&InstallBatch::new(false),||Ok(()),|_,_| ())?;
    assert_eq!(fs::read(dir.join("nvngx_latewarp.dll"))?,b"fixture latewarp");
    for name in ["nvngx_dlss.dll","nvngx_dlssd.dll","NVIDIA-DLSS-310.9.16-LICENSE.txt"]{
        assert_eq!(fs::read(dir.join(name))?,name.as_bytes());
    }
    // Fixture bytes are not approved production artifacts and cannot pass
    // the actual shared-folder launch verification.
    let mut f=File::open(dir.join("nvngx_latewarp.dll"))?;
    assert!(verify_shared_signed_member(std::ffi::OsStr::new("nvngx_latewarp.dll"),&mut f).is_err());
    assert!(verify_shared_signed_member(std::ffi::OsStr::new("unreviewed.dll"),&mut f).is_err());
    Ok(())
}
#[test]
fn community_launch_manifest_matches_the_original_install_catalog() {
    use crate::process::public_launch::community_policy::{INT8,MFG,INT8_MODES};
    for (id,manifest) in [("dlss-int8",INT8),("mfg",MFG)] {
        let p=package(id).unwrap();
        let installed=specs(p);
        assert_eq!(installed.len(),manifest.len());
        for (i,m) in installed.iter().zip(manifest){
            assert_eq!((i.member.name,i.member.sha256,i.exact_bytes),(m.name,m.sha256,m.exact_bytes));
        }
    }
    assert_eq!(&crate::config::DLSS_INT8_MODES[1..],INT8_MODES);
}

#[test]
fn prior_generated_int8_config_is_preserved_on_repair() -> Result<()> {
    let (_temp,base,files)=fixture()?;
    let target=base.join("install/dlss-int8");
    fs::create_dir(&target)?;
    fs::write(target.join("dlssg_sm86.ini"),b"local runtime config")?;
    run(&base,&files,||Ok(()))?;
    assert_eq!(fs::read(target.join("dlssg_sm86.ini"))?,b"local runtime config");
    assert_eq!(fs::read(target.join("first.dll"))?,b"new first");
    Ok(())
}