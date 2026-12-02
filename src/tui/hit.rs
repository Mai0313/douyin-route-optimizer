//! Mouse hit-test region registry for interactive TUI controls.

use ratatui::layout::Rect;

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
}
