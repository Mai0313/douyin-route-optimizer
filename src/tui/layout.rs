//! Compact 4-tab plus inspector layout geometry for the TUI.

/// Primary navigation tabs exposed in the compact TUI shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Tab {
    #[default]
    Nodes,
    Subnets,
    Events,
    Settings,
}
