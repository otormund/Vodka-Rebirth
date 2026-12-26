//! Explicit per-ID install of verified downloaded/imported bytes at the
//! original VODKA runtime destinations. No network, activation or generic
//! path override. The local stage remains untouched, including on repair.
use super::*;
use super::super::transaction::{NestedReady, commit_nested};

pub(in crate::runtimes) fn inspection_members(id: &str) -> Option<Vec<InspectionMember>> {
    let p = package(id).ok()?;
    Some(specs(p).into_iter().map(|s| InspectionMember {
        member: s.member, max_bytes: s.max_bytes, exact_bytes: s.exact_bytes,
    }).collect())
}

/// The launcher checks these exact DLL names when present in the shared
/// official DLSS directory, even if no experimental lane is selected. A
/// missing optional lane is allowed; a wrong installed file is never loaded.
/// The caller owns the held file and retains it through playback.
pub(crate) fn verify_shared_signed_member(name: &std::ffi::OsStr, file: &mut File) -> Result<()> {
    let id = if name.eq_ignore_ascii_case("nvngx_latewarp.dll") { "dlss-latewarp" }
        else if name.eq_ignore_ascii_case("nvngx_dlssnr.dll") { "dlss-nr" }
        else { bail!("Unknown signed experimental DLSS member") };
    let p = package(id)?;
    ensure!(p.folder == "dlss" && p.members.len() == 1, "Invalid signed experimental catalog");
    let s = specs(p);
    check_file(file,&s[0]).with_context(|| format!("Installed {} differs from the pinned component; repair it through System", name.to_string_lossy()))?;
    Ok(())
}

fn install_staged_at(
    base: &Path,
    pinned: &PinnedInstall,
    id: &str,
    files: &[DownloadSpec],
    batch: &InstallBatch,
    before_commit: impl FnOnce() -> Result<()>,
    mut report: impl FnMut(u64,u64),
) -> Result<()> {
    ensure!(!batch.automatic, "Experimental runtime requires explicit installation");
    let p = package(id)?;
    ensure!(!files.is_empty() && pinned.root() == base.join("install")
        && matches!(p.folder,"dlss"|"dlss-nr-compat"|"dlss-int8"|"mfg"),
        "Experimental runtime requires its original fixed Rebirth destination");
    expected_tree(files)?;
    batch.remaining()?;
    let base_guard = PinnedInstall::pin(base)?;
    pinned.recheck()?;

    // Validate the complete source and hold every leaf before writing to
    // install. A staged "matched" UI result is not itself install authority.
    let storage = PinnedInstall::pin(&base.join(ROOT_NAME))
        .context("No verified downloaded experimental package is available")?;
    let source_dir = staged_dir(base,id);
    let source_guard = PinnedInstall::pin(&source_dir)
        .context("Download or import the pinned experimental component first")?;
    exact_tree(&source_dir,files,true)?;
    let mut total = 0u64;
    let mut sources = Vec::with_capacity(files.len());
    for spec in files {
        batch.remaining()?;
        let path = source_dir.join(relative_member(spec.member.name)?);
        let parent = PinnedInstall::pin(path.parent().context("Missing source member directory")?)?;
        let mut file = open_read(&path)?;
        total = total.checked_add(check_file(&mut file,spec)?).context("Experimental package size overflow")?;
        ensure!(total <= TOTAL_LIMIT,"Experimental package exceeds size limit");
        sources.push(SourceFile { spec, parent, file });
    }
    exact_tree(&source_dir,files,true)?;
    source_guard.recheck()?;

    let target = ensure_child(pinned,p.folder.as_ref())?;
    // These two signed DLLs share the SR/RR folder. Never inspect as package
    // ownership, delete or alter its unrelated normal DLSS components.
    if p.folder != "dlss" {
        exact_tree_with_generated(target.root(),files,false,id=="dlss-int8").context("Unexpected entries in the experimental runtime destination; no files were overwritten")?;
    }
    let mut parents=Vec::with_capacity(files.len());
    let mut changed=Vec::new();
    let mut unchanged=Vec::new();
    for (i,spec) in files.iter().enumerate() {
        let relative=relative_member(spec.member.name)?;
        let mut parent=PinnedInstall::pin(target.root())?;
        for component in relative.parent().context("Missing member parent")?.components() {
            let Component::Normal(name)=component else { bail!("Invalid member directory"); };
            parent=ensure_child(&parent,name)?;
        }
        let leaf=spec.member.name.rsplit('/').next().context("Missing member filename")?;
        ensure!(relative.file_name().and_then(|n| n.to_str())==Some(leaf),"Unexpected member filename");
        let mut previous=HeldFile::existing(parent.root(),leaf)?;
        if previous.as_mut().map(|f| f.needs_replacement(spec)).transpose()?.unwrap_or(true) {
            changed.push((i,leaf,previous));
        } else {
            unchanged.push((i,previous.context("Missing verified installed file")?));
        }
        parents.push(parent);
    }
    let mut staged=Vec::new();
    let mut completed=0u64;
    for (i,leaf,previous) in changed {
        batch.remaining()?;
        let source=&mut sources[i];
        let parent=&parents[i];
        source.parent.recheck()?;
        parent.recheck()?;
        let expected=source.file.metadata()?.len();
        source.file.seek(SeekFrom::Start(0))?;
        let mut temp=new_stage(parent.root())?;
        let copied=std::io::copy(&mut (&mut source.file).take(source.spec.max_bytes+1),&mut temp.file)?;
        ensure!(copied==expected && copied<=source.spec.max_bytes,"Downloaded experimental source changed");
        verify_staged(parent.root(),source.spec,&mut temp)?;
        completed=completed.checked_add(copied).context("Experimental package size overflow")?;
        report(completed,total);
        staged.push(NestedReady {dir:parent.root().to_owned(),spec:leaf,previous,staged:temp});
    }
    let check_dirs=|| -> Result<()> {
        base_guard.recheck()?;
        storage.recheck()?;
        source_guard.recheck()?;
        pinned.recheck()?;
        target.recheck()?;
        for parent in &parents { parent.recheck()?; }
        for source in &sources { source.parent.recheck()?; }
        for (i,file) in &unchanged { file.recheck(parents[*i].root())?; }
        Ok(())
    };
    batch.remaining()?;
    check_dirs()?;
    for row in &staged {
        row.staged.recheck(&row.dir)?;
        if let Some(previous)=&row.previous { previous.recheck(&row.dir)?; }
    }
    if !staged.is_empty() {
        before_commit()?;
        commit_nested(staged,batch,check_dirs)?;
    }
    // All expected installed members are still exact hash-verified (either
    // retained in the transaction or independently unchanged); read-only
    // list() after return rechecks actual paths, not a success marker.
    report(total,total);
    Ok(())
}

pub(crate) fn install(app: &AppHandle, base: &Path, id: &str) -> Result<Vec<Status>> {
    ensure!(base==crate::rebirth::root()?,"Only Rebirth's local installation is allowed");
    let p=package(id)?;
    let pinned=PinnedInstall::open(&base.join("install"))?;
    let exe=pinned.root().join("vodka.exe");
    ensure_runner_stopped(&exe)?;
    let files=specs(p);
    let batch=InstallBatch::new(false);
    install_staged_at(base,&pinned,id,&files,&batch,|| ensure_runner_stopped(&exe),|bytes,total|{
        progress(app,p,"Installing verified local files",bytes,Some(total))
    })?;
    let result=crate::runtimes::list(Some(pinned.root()));
    ensure!(result.iter().any(|s| s.id==id && s.status==State::Verified),
        "Installed experimental component did not pass actual runtime verification");
    Ok(result)
}

#[cfg(test)]
#[path = "rebirth_experimental_install_tests.rs"]
mod tests;