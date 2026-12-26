//! Explicit owner-local QA target. Never the ordinary public release binary.
#[cfg(any(feature = "rebirth-playtest", feature = "replay", feature = "diagnostics",
    feature = "tracy", feature = "aftermath", feature = "pgo-flush"))]
compile_error!("The local QA pair must be built without internal playtest/diagnostic features.");
include!("main.rs");
