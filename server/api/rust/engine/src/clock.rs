//! The time. WebAssembly in a browser has none of its own, so its host gives it.

use chrono::{DateTime, Utc};

#[cfg(not(target_arch = "wasm32"))]
pub use std::time::Instant;

#[cfg(target_arch = "wasm32")]
pub use browser::Instant;

/// The date and time now.
pub fn now() -> DateTime<Utc> {
    #[cfg(not(target_arch = "wasm32"))]
    return Utc::now();
    #[cfg(target_arch = "wasm32")]
    return DateTime::from_timestamp_millis(browser::date_now()).unwrap_or_default();
}

#[cfg(target_arch = "wasm32")]
mod browser {
    use std::time::Duration;

    #[link(wasm_import_module = "requara")]
    unsafe extern "C" {
        /// Date.now(): milliseconds since 1970.
        #[link_name = "date_now"]
        safe fn js_date_now() -> f64;
        /// performance.now(): milliseconds, never going back.
        #[link_name = "performance_now"]
        safe fn js_performance_now() -> f64;
    }

    pub fn date_now() -> i64 {
        js_date_now() as i64
    }

    /// std::time::Instant, which panics here.
    #[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
    pub struct Instant(f64);

    impl Instant {
        pub fn now() -> Self {
            Self(js_performance_now())
        }

        pub fn duration_since(&self, earlier: Self) -> Duration {
            Duration::from_secs_f64((self.0 - earlier.0).max(0.0) / 1000.0)
        }

        pub fn elapsed(&self) -> Duration {
            Self::now().duration_since(*self)
        }

        pub fn max(self, other: Self) -> Self {
            Self(self.0.max(other.0))
        }
    }
}
