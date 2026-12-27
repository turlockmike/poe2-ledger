//! Native Windows capture (GDI/WGC), DirectComposition + Direct2D/DirectWrite click-through HUD,
//! WinRT OCR, and passive hotkey/clipboard helpers.
#![allow(unknown_lints, clippy::chunks_exact_to_as_chunks)]

pub mod capture;
pub mod chat;
pub mod credential;
pub mod gpu;
pub mod input;
pub mod ocr;
pub mod overlay;
pub mod poe_login;

pub use gpu::trim_gpu_memory;
