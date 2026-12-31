#[path = "bed/markup.rs"]
pub mod annotate;
#[path = "bed/catalog.rs"]
pub mod apps;
#[path = "bed/pasteboard.rs"]
pub mod clipboard;
#[path = "proof/halftone.rs"]
pub mod cv_watch;
#[path = "hands/stroke.rs"]
pub mod input;
#[path = "hands/slug.rs"]
pub mod overlay;
#[path = "proof/frame.rs"]
pub mod screenshot;
#[path = "proof/typecase.rs"]
pub mod typography;

pub use annotate::{AnnotationItem, clear_screen_annotations, show_screen_annotations};
pub use apps::{AppCatalog, FileEntry, InstalledApp};
pub use clipboard::{
    ClipboardContent, clipboard_read, clipboard_write_files,
    clipboard_write_image_file, clipboard_write_image_rgba, clipboard_write_text,
};
pub use cv_watch::{
    CvTransitionReport, FrameDelta, LumaFrame, capture_cv_frame, capture_cv_region,
    wait_for_visual_transition, wait_for_visual_transition_cancellable,
};
pub use input::{
    BatchCursorScope, DragOptions, MouseButton, WindowAction, catmull_rom_resample,
    compute_relative_drag_steps, focus_window_by_hwnd, foreground_window_rect,
    generate_arc_points, generate_ellipse_points, generate_star_points, hover_point,
    is_synthetic_escape_active, manage_window_hwnd, mouse_click, mouse_drag,
    mouse_drag_drop, mouse_drag_ext, mouse_draw_strokes, mouse_scroll, send_hotkey,
    subdivide_polyline, type_unicode_text,
};
pub use overlay::{CursorAnimator, CursorState};
pub use screenshot::{
    ScreenResolution, ScreenshotResult, ScreenshotScope, SnippetResult,
    capture_screenshot, capture_snippet, capture_snippet_sized,
};

#[path = "index/catalogue.rs"]
pub mod index;

#[cfg(target_os = "macos")]
#[path = "bed/bridge.rs"]
pub mod bridge;
