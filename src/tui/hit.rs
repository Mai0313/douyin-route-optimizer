//! Mouse hit-test region registry and interactive actions for the TUI.

use std::net::IpAddr;

use ratatui::layout::Rect;

use crate::tui::layout::{EventFilter, NodeFilter, SortColumn, Tab};

/// Interactive target mapped to a rendered terminal rectangle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HitRegion<T> {
    pub rect: Rect,
    pub target: T,
}

/// Ordered collection of mouse hit-test targets captured during a frame render.
#[derive(Debug, Clone)]
pub struct HitMap<T> {
    regions: Vec<HitRegion<T>>,
}

impl<T> Default for HitMap<T> {
    fn default() -> Self {
        Self {
            regions: Vec::new(),
        }
    }
}

impl<T> HitMap<T> {
    /// Clears all recorded regions before rendering the next frame.
    pub fn clear(&mut self) {
        self.regions.clear();
    }

    /// Registers a clickable region.
    pub fn push(&mut self, rect: Rect, target: T) {
        if rect.width == 0 || rect.height == 0 {
            return;
        }
        self.regions.push(HitRegion { rect, target });
    }

    /// Returns the topmost target containing terminal cell `(column, row)`.
    pub fn hit_test(&self, column: u16, row: u16) -> Option<&T> {
        self.regions
            .iter()
            .rev()
            .find(|region| {
                column >= region.rect.x
                    && column < region.rect.x.saturating_add(region.rect.width)
                    && row >= region.rect.y
                    && row < region.rect.y.saturating_add(region.rect.height)
            })
            .map(|region| &region.target)
    }

    /// Returns all recorded hit regions in registration order.
    pub fn regions(&self) -> &[HitRegion<T>] {
        &self.regions
    }
}

/// Action triggered by clicking a rendered TUI control.
#[derive(Debug, Clone, PartialEq)]
pub enum HitAction {
    SelectTab(Tab),
    ToggleAutoBlock,
    SetNodeFilter(NodeFilter),
    SortBy(SortColumn),
    SelectNodeRow(usize),
    SetNodeBlocked { ip: IpAddr, block: bool },
    ReprobeNode(IpAddr),
    ClearAll,
    SetSubnetQuarantined { prefix: String, quarantine: bool },
    SelectSubnetRow(usize),
    SetEventFilter(EventFilter),
    SettingsToggleTarget(String),
    SettingsStartAddTarget,
    SettingsTogglePort(u16),
    SettingsStartAddPort,
    SettingsToggleIpv6,
    SettingsToggleSubnet,
    SettingsToggleRestartNetSvc,
    SettingsAdjustLatency(f64),
    SettingsAdjustJitter(f64),
    SettingsSetCooldown(u64),
    ToggleHelp,
    CloseModal,
    ModalBody,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_test_returns_topmost_overlapping_region() {
        let mut map = HitMap::default();
        map.push(Rect::new(0, 0, 80, 24), HitAction::CloseModal);
        map.push(Rect::new(10, 5, 40, 10), HitAction::ModalBody);
        map.push(Rect::new(40, 6, 8, 1), HitAction::CloseModal);

        assert_eq!(map.hit_test(2, 2), Some(&HitAction::CloseModal));
        assert_eq!(map.hit_test(15, 8), Some(&HitAction::ModalBody));
        assert_eq!(map.hit_test(42, 6), Some(&HitAction::CloseModal));
    }

    #[test]
    fn ignores_empty_rects() {
        let mut map = HitMap::default();
        map.push(Rect::new(5, 5, 0, 1), HitAction::ToggleHelp);
        map.push(Rect::new(5, 5, 10, 0), HitAction::ToggleHelp);
        assert!(map.regions().is_empty());
        assert_eq!(map.hit_test(5, 5), None);
    }
}
