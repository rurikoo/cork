use std::sync::{PoisonError, RwLock};

pub const DEFAULT_WINDOW_WIDTH: i32 = 1280;
pub const DEFAULT_WINDOW_HEIGHT: i32 = 720;
pub const DEFAULT_DPI_SCALE: f32 = 2.0;

const ORIENTATION_PORTRAIT: i32 = 1;
const ORIENTATION_LANDSCAPE: i32 = 2;

/// window size in physical pixels and dpi scale
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowMetricsSnapshot {
    pub width: i32,
    pub height: i32,
    pub dpi_scale: f32,
}

impl WindowMetricsSnapshot {
    pub fn new(width: i32, height: i32, dpi_scale: f32) -> Self {
        Self {
            width: width.max(1),
            height: height.max(1),
            dpi_scale: if dpi_scale.is_finite() && dpi_scale > 0.0 {
                dpi_scale
            } else {
                1.0
            },
        }
    }

    pub fn density_dpi(self) -> i32 {
        (self.dpi_scale * 160.0).round().max(1.0) as i32
    }

    pub fn xdpi(self) -> f32 {
        self.dpi_scale * 160.0
    }

    pub fn ydpi(self) -> f32 {
        self.dpi_scale * 160.0
    }

    pub fn screen_width_dp(self) -> i32 {
        (f64::from(self.width) / f64::from(self.dpi_scale))
            .round()
            .max(1.0) as i32
    }

    pub fn screen_height_dp(self) -> i32 {
        (f64::from(self.height) / f64::from(self.dpi_scale))
            .round()
            .max(1.0) as i32
    }

    pub fn orientation(self) -> i32 {
        if self.width >= self.height {
            ORIENTATION_LANDSCAPE
        } else {
            ORIENTATION_PORTRAIT
        }
    }
}

/// shared window size and dpi scale
#[derive(Debug)]
pub struct WindowMetrics {
    inner: RwLock<WindowMetricsSnapshot>,
}

impl WindowMetrics {
    pub fn new(width: i32, height: i32, dpi_scale: f32) -> Self {
        Self {
            inner: RwLock::new(WindowMetricsSnapshot::new(width, height, dpi_scale)),
        }
    }

    pub fn headless_default() -> Self {
        Self::new(
            DEFAULT_WINDOW_WIDTH,
            DEFAULT_WINDOW_HEIGHT,
            DEFAULT_DPI_SCALE,
        )
    }

    pub fn snapshot(&self) -> WindowMetricsSnapshot {
        *self.inner.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// update size and dpi scale and return true if anything changed
    pub fn update(&self, width: i32, height: i32, dpi_scale: f32) -> bool {
        let next = WindowMetricsSnapshot::new(width, height, dpi_scale);
        let mut guard = self.inner.write().unwrap_or_else(PoisonError::into_inner);
        if *guard == next {
            false
        } else {
            *guard = next;
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_invalid_boundary_inputs() {
        let m = WindowMetrics::new(0, -50, f32::NAN);
        let s = m.snapshot();
        assert_eq!(s.width, 1);
        assert_eq!(s.height, 1);
        assert!((s.dpi_scale - 1.0).abs() < f32::EPSILON);
        assert_eq!(s.density_dpi(), 160);
        assert_eq!(s.screen_width_dp(), 1);
        assert_eq!(s.screen_height_dp(), 1);

        assert!(m.update(800, 1200, -2.0));
        let s = m.snapshot();
        assert!((s.dpi_scale - 1.0).abs() < f32::EPSILON);
        assert_eq!(s.orientation(), ORIENTATION_PORTRAIT);

        assert!(!m.update(800, 1200, 1.0));
    }

    #[test]
    fn headless_default_matches_android_baseline() {
        let s = WindowMetrics::headless_default().snapshot();
        assert_eq!(s.width, 1280);
        assert_eq!(s.height, 720);
        assert!((s.dpi_scale - 2.0).abs() < f32::EPSILON);
        assert_eq!(s.density_dpi(), 320);
        assert_eq!(s.screen_width_dp(), 640);
        assert_eq!(s.screen_height_dp(), 360);
        assert_eq!(s.orientation(), ORIENTATION_LANDSCAPE);
    }
}
