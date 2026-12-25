// The target name (not the installed filename) selects the dedicated entry point.
#[cfg(any(feature = "replay", feature = "diagnostics", feature = "tracy", feature = "aftermath", feature = "pgo-flush"))]
compile_error!("The internal baseline must be built without replay, diagnostics, profilers or crash collectors.");
include!("main.rs");
