//! Backend de capture par-fenêtre natif macOS via ScreenCaptureKit.
//!
//! `SCScreenshotManager::capture_image` est l'API one-shot de SCK (pas de flux à
//! monter/démonter), idéale pour un snapshot au clic. On cible la fenêtre au
//! premier plan et on exclut la nôtre.
//!
//! NOTE : écrit sans machine macOS pour tester — validé à la compilation en CI,
//! la correction runtime reste à vérifier sur un Mac.

use image::RgbaImage;
use screencapturekit::screenshot_manager::{CGImageExt, SCScreenshotManager};
use screencapturekit::shareable_content::SCShareableContent;
use screencapturekit::stream::configuration::SCStreamConfiguration;
use screencapturekit::stream::content_filter::SCContentFilter;

use crate::capture::{draw_click_marker, Grab, GrabError};
use crate::model::WindowInfo;

/// Window ids from the top of the stack down. `SCShareableContent::windows()`
/// has no documented order, so the stacking comes from xcap, which lists
/// `CGWindowListCopyWindowInfo` (front to back).
fn stacking_order() -> Vec<u32> {
    xcap::Window::all()
        .map(|ws| ws.iter().filter_map(|w| w.id().ok()).collect())
        .unwrap_or_default()
}

/// Capture la fenêtre sous le clic (la plus au premier plan), ou à défaut la
/// plus au premier plan. `Failed` si aucune fenêtre ou si la capture échoue.
pub fn capture_for_click(pos: Option<(i32, i32)>) -> Grab {
    let content = SCShareableContent::get().map_err(|_| GrabError::Failed)?;
    let own_pid = std::process::id() as i32;

    let candidates: Vec<_> = content
        .windows()
        .into_iter()
        .filter(|w| {
            w.is_on_screen()
                && w.window_layer() == 0
                && w.owning_application().map(|a| a.process_id()).unwrap_or(0) != own_pid
        })
        .collect();

    // Prefer the windows under the pointer; if none contains it, any candidate.
    let under_click: Vec<_> = pos
        .map(|(x, y)| {
            candidates
                .iter()
                .filter(|w| {
                    let f = w.frame();
                    (x as f64) >= f.origin.x
                        && (y as f64) >= f.origin.y
                        && (x as f64) < f.origin.x + f.size.width
                        && (y as f64) < f.origin.y + f.size.height
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let pool = if under_click.is_empty() {
        candidates
    } else {
        under_click
    };

    let order = stacking_order();
    let window = pool
        .into_iter()
        .min_by_key(|w| {
            order
                .iter()
                .position(|id| *id == w.window_id())
                .unwrap_or(usize::MAX)
        })
        .ok_or(GrabError::Failed)?;

    let frame = window.frame();
    let info = WindowInfo {
        title: window.title().unwrap_or_default(),
        app_name: window
            .owning_application()
            .map(|a| a.application_name())
            .unwrap_or_default(),
        pid: window
            .owning_application()
            .map(|a| a.process_id() as u32)
            .unwrap_or_default(),
        x: frame.origin.x as i32,
        y: frame.origin.y as i32,
        width: frame.size.width as u32,
        height: frame.size.height as u32,
    };

    let filter = SCContentFilter::create()
        .with_window(&window)
        .build()
        .map_err(|_| GrabError::Failed)?;
    // The frame is in points: ask for pixels, or a Retina window is captured
    // at half resolution and its text turns soft.
    let scale = f64::from(filter.point_pixel_scale()).max(1.0);
    let config = SCStreamConfiguration::new()
        .with_width((frame.size.width * scale).round() as u32)
        .with_height((frame.size.height * scale).round() as u32);

    let cg = SCScreenshotManager::capture_image(&filter, &config).map_err(|_| GrabError::Failed)?;
    let (w, h) = (cg.width() as u32, cg.height() as u32);
    let rgba = cg.rgba_data().map_err(|_| GrabError::Failed)?;

    let mut image = RgbaImage::from_raw(w, h, rgba).ok_or(GrabError::Failed)?;
    if let Some((px, py)) = pos {
        // The click is in points; the image is in pixels.
        let cx = (f64::from(px - info.x) * scale).round() as i32;
        let cy = (f64::from(py - info.y) * scale).round() as i32;
        draw_click_marker(&mut image, cx, cy);
    }
    Ok((image, Some(info)))
}
