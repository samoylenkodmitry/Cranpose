use wasmparser::BinaryReaderError;

/// Why a module stays as it is.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The offsets in a module's debug sections would no longer fit its code.
    #[error("the module holds debug sections")]
    DebugSections,
    /// The marks were not recorded on this module.
    #[error("the marks belong to another module")]
    OtherModule,
    /// The module is not valid wasm.
    #[error("the module is not valid: {0}")]
    Module(#[from] BinaryReaderError),
    /// The module written is not valid wasm.
    #[error("the module with its branches moved is not valid: {0}")]
    Moved(BinaryReaderError),
}
