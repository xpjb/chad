//! Android-specific types and JNI entry macro for `org.rustwindowing.winit.WinitActivity`.

#[doc(hidden)]
pub use winit_android_support as __winit_android;
#[doc(hidden)]
pub use crate::runner::Runner as __Runner;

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
pub struct TextInputConfig {
    /// Keep the same ID while editing the same field or document.
    pub id: u64,
    /// Increment after app-owned text, selection, or composition changes so Android re-reads them.
    pub revision: u64,
    pub caret_rect: PhysicalRect,
    pub options: TextInputOptions,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MobileViewport {
    pub visible: PhysicalRect,
    pub keyboard_visible: bool,
}

/// Export the JNI bridge consumed by `org.rustwindowing.winit.WinitActivity`.
#[macro_export]
macro_rules! android_entry {
    ($app:ty, $config:expr, $init:expr) => {
        $crate::android::__winit_android::java_activity_entry!(
            $crate::android::__Runner<$app>,
            $crate::android::__Runner::<$app>::new_android($config, $init)
        );
    };
}
