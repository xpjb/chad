/// A rectangle in physical surface pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PhysicalRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl PhysicalRect {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self { x, y, width, height }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TextInputOptions {
    pub multiline: bool,
    pub secure: bool,
}

/// Configuration for a focused Android text session. The text client supplies the document.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextInputState {
    /// Keep the same ID while editing the same field or document.
    pub id: u64,
    /// Increment after app-owned text, selection, or composition changes so Android re-reads them.
    /// Edits made through the input connection report their new selection directly.
    pub revision: u64,
    pub caret_rect: PhysicalRect,
    pub options: TextInputOptions,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MobileViewport {
    pub visible: PhysicalRect,
    pub keyboard_visible: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MobileEvent {
    ViewportChanged(MobileViewport),
}
