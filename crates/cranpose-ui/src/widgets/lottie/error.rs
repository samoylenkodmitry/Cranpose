/// Errors returned when decoding a Lottie JSON or gzipped `.tgs` composition.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LottieError {
    /// Gzip decompression of a `.tgs` payload failed.
    #[error("failed to decompress Lottie stream: {0}")]
    Decompress(String),
    /// The decompressed stream exceeded the safety limit.
    #[error("decompressed Lottie payload exceeds {limit} bytes")]
    DecompressedTooLarge {
        /// Maximum allowed decompressed size in bytes.
        limit: usize,
    },
    /// The JSON document was malformed or missing required animation fields.
    #[error("failed to parse Lottie JSON: {0}")]
    Parse(String),
    /// Canvas width or height was non-finite or non-positive.
    #[error("Lottie composition dimensions must be finite and positive")]
    InvalidDimensions,
    /// Frame rate or frame range (`ip..op`) was non-finite or non-positive.
    #[error("Lottie composition frame rate and range must be finite and positive")]
    InvalidFrameRange,
}
