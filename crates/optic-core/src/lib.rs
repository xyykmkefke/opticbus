//! Pure compute core: pixel transforms, modality engine, 3D geometry, gaze calibration, filters.

pub mod engine;
pub mod filter;
pub mod geometry;
#[cfg(feature = "ort-backend")]
pub mod ort_backend;
pub mod pixel;
