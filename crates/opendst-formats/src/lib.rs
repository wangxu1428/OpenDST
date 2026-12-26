//! Pure Rust decoders for DST byte and text formats.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum FormatError {
    #[error("unexpected end of input while reading {0}")]
    UnexpectedEof(&'static str),
    #[error("invalid format: {0}")]
    Invalid(String),
    #[error("unsupported format: {0}")]
    Unsupported(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("ZIP error: {0}")]
    Zip(#[from] zip::result::ZipError),
}

pub mod anim;
pub mod atlas;
pub mod dyn_anim;
pub mod fev;
pub mod fsb5;
pub mod ktex;
pub mod save;
pub mod vorbis_dec;
pub mod vorbis_headers;
