use super::*;
use std::collections::BTreeSet;
use std::fs;

fn exact_entries(path: &Path, allowed: &[&str]) -> io::Result<()> {
    let actual = fs::read_dir(path)?
        .map(|p| {
            p.and_then(|p| {
                p.file_name()
                    .into_string()
                    .map_err(|_| denied("Invalid name in internal install"))
            })
        })
        .collect::<io::Result<BTreeSet<_>>>()?;
    if actual != allowed.iter().map(|x| x.to_string()).collect() {
        return Err(denied("Unexpected contents in runtime install"));
    }
    Ok(())
}

// The staging harness additionally authenticates all bytes against the independent build record.
// Check the staged structure/non-linked files; the ordinary user can still write these files.
pub(crate) fn frozen_install(install: &Path) -> io::Result<()> {
    let mut names = vec![
        "D3D12",
        "dlss",
        "shader-replace",
        "streamline",
        "xess",
        RUNNER,
    ];
    // The NVIDIA driver has been observed to create this empty directory tree
    // beside the executable. Treat precisely that shape as optional; never
    // trust files or follow links under it.
    let driver = install.join("NVIDIA Corporation");
    match fs::symlink_metadata(&driver) {
        Ok(_) => {
            super::win::plain(&driver, true)?;
            exact_entries(&driver, &["umdlogs"])?;
            let logs = driver.join("umdlogs");
            super::win::plain(&logs, true)?;
            exact_entries(&logs, &[])?;
            names.push("NVIDIA Corporation");
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    exact_entries(install, &names)?;
    for (dir, allowed) in [
        ("dlss", &["nvngx_dlss.dll"][..]),
        (
            "xess",
            &["libxess.dll", "libxess_fg.dll", "libxell.dll"][..],
        ),
        (
            "streamline",
            &[
                "nvngx_dlssg.dll",
                "sl.common.dll",
                "sl.dlss_g.dll",
                "sl.interposer.dll",
                "sl.pcl.dll",
                "sl.reflex.dll",
            ][..],
        ),
    ] {
        let dir = install.join(dir);
        super::win::plain(&dir, true)?;
        exact_entries(&dir, allowed)?;
        for name in allowed {
            let file = dir.join(name);
            super::win::plain(&file, false)?;
            super::win::one_regular_link(&file)?;
        }
    }
    let d3d = install.join("D3D12");
    exact_entries(&d3d, &["D3D12Core.dll", "LICENSE.txt"])?;
    for p in [d3d.join("D3D12Core.dll"), d3d.join("LICENSE.txt")] {
        super::win::plain(&p, false)?;
        super::win::one_regular_link(&p)?;
    }
    super::win::plain(&d3d, true)?;

    let pack = install.join("shader-replace");
    let mut count = 0;
    for dir in [&pack, &pack.join("nvidia-od")] {
        super::win::plain(dir, true)?;

        for entry in fs::read_dir(dir)? {
            let p = entry?.path();
            if dir == &pack && p == pack.join("nvidia-od") {
                continue;
            }
            if !matches!(
                p.extension().and_then(|s| s.to_str()),
                Some("dxil" | "cbvs" | "interface" | "srvs" | "tsrvs" | "tuavs" | "views")
            ) {
                return Err(denied("Unexpected file in shader-replace"));
            }
            super::win::plain(&p, false)?;
            super::win::one_regular_link(&p)?;
            count += 1;
            if count > 198 {
                return Err(denied("Too many replacement shaders"));
            }
        }
    }
    if count != 198 {
        return Err(denied("Wrong replacement shader count"));
    }
    Ok(())
}
