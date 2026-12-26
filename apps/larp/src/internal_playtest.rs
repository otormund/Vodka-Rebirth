//! The public launcher and CLI never enter here. No Run subcommand or options are forwarded.
use anyhow::{Result, ensure};

pub(crate) fn start() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let verified = rebirth_playgate::authorize(&args)?;
    let cfg = larp_core::Config::load()?;
    ensure!(
        cfg.data_dir == verified.data && cfg.cache_dir == verified.cache && cfg.game_dir.is_none(),
        "Playtest configuration does not match the dedicated session"
    );
    larp_hle::modules::files::enable_playtest_write_guard(&verified.data, &verified.cache)?;
    let marker = verified.data.join("rebirth-present-cadence.enable");
    let _cadence_guard = match std::fs::symlink_metadata(&marker) {
        Ok(meta) => {
            larp_core::rebirth::check(&marker)?;
            ensure!(
                meta.is_file() && meta.len() == 0,
                "Invalid presentation cadence opt-in file"
            );
            Some(larp_gpu::rebirth_present::begin(&verified.data)?)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    #[cfg(windows)]
    crate::tune_allocator();
    let low_memory = larp_hle::modules::xmem::reserve_low4g_cushion();
    larp_gpu::overlay::set_version(larp_core::rebirth::VERSION);
    larp_core::logging::init();
    struct Flush;
    impl Drop for Flush {
        fn drop(&mut self) {
            larp_core::logging::flush();
        }
    }
    let _flush = Flush;
    low_memory.log("local playtest");
    // Do not call remember_window/start_ultrawide/load_mods, driver profile helpers,
    // pipeline preparation, native command-line dispatch or updater. The normal renderer
    // can initialize the staged Super Resolution/frame generation backends, according
    // to the user's settings and native runtime support.
    crate::run::run(
        &verified.title,
        crate::Unimplemented::Trap,
        false,
        true,
        crate::Console::SeriesX,
        None,
        None,
        &[],
        None,
    )
}
