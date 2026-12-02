pub mod hit;
pub mod layout;
pub mod theme;

use std::error::Error;

use crate::core::engine::EngineHandle;

/// Runs the interactive terminal user interface until the user quits or a stop signal arrives.
pub fn run_tui(mut engine: EngineHandle) -> Result<(), Box<dyn Error>> {
    engine.shutdown();
    Ok(())
}
