use wasm_encoder::reencode;
use wasmparser::BinaryReaderError;

/// Why a module or a page's document stays as it is.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The module holds a section, named here, with offsets into its code,
    /// such as the lines for a debugger or the hints for its branches. They
    /// would no longer fit the code.
    #[error("its section {0} holds offsets into the code")]
    CodeOffsets(String),
    /// The marks were not recorded on this module.
    #[error("the marks belong to another module")]
    OtherModule,
    /// The document does not surely load the module, for the reason given here.
    #[error("{0}")]
    Document(&'static str),
    /// The module is not valid wasm.
    #[error("the module is not valid: {0}")]
    Module(#[from] BinaryReaderError),
    /// The module holds what this crate cannot write again.
    #[error("the module cannot be written again: {0}")]
    Unwritable(String),
    /// The module written is not valid wasm.
    #[error("the module written is not valid: {0}")]
    Written(BinaryReaderError),
}

impl From<reencode::Error> for Error {
    fn from(error: reencode::Error) -> Self {
        match error {
            reencode::Error::ParseError(error) => Self::Module(error),
            error => Self::Unwritable(error.to_string()),
        }
    }
}
