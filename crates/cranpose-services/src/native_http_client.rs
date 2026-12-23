use std::time::Duration;

use crate::http::HttpError;

pub(crate) fn build_native_client(idle: Duration) -> Result<reqwest::blocking::Client, HttpError> {
    configure_native_client_builder(
        reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(30))
            .timeout(idle)
            .user_agent(concat!("cranpose/", env!("CARGO_PKG_VERSION"))),
    )?
    .build()
    .map_err(|err| HttpError::ClientInit(err.to_string()))
}

#[cfg(any(target_os = "ios", target_os = "macos"))]
fn configure_native_client_builder(
    builder: reqwest::blocking::ClientBuilder,
) -> Result<reqwest::blocking::ClientBuilder, HttpError> {
    Ok(builder)
}

#[cfg(not(any(target_os = "ios", target_os = "macos")))]
fn configure_native_client_builder(
    builder: reqwest::blocking::ClientBuilder,
) -> Result<reqwest::blocking::ClientBuilder, HttpError> {
    #[cfg(target_os = "android")]
    let builder = builder.tls_certs_only(android_root_certificates()?);
    Ok(builder.connector_layer(tower_layer::layer_fn(|connector| {
        open_random_generator_of_this_thread();
        connector
    })))
}

// aws-lc closes its random generator when the process ends. A thread that draws
// from it for the first time after that aborts the program; a thread that drew
// from it before waits for the end. reqwest applies a connector's layers on the
// thread that connects while the caller of `build` waits, so no request is the
// first to draw.
#[cfg(not(any(target_os = "ios", target_os = "macos")))]
fn open_random_generator_of_this_thread() {
    if aws_lc_rs::rand::fill(&mut [0]).is_err() {
        log::warn!("the random generator of the HTTP thread gave no bytes");
    }
}

#[cfg(target_os = "android")]
fn android_root_certificates() -> Result<Vec<reqwest::Certificate>, HttpError> {
    certificates_from_der_chain(
        webpki_root_certs::TLS_SERVER_ROOT_CERTS
            .iter()
            .map(AsRef::as_ref),
    )
}

#[cfg(any(test, target_os = "android"))]
pub(crate) fn certificates_from_der_chain<'a, I>(
    certificates: I,
) -> Result<Vec<reqwest::Certificate>, HttpError>
where
    I: IntoIterator<Item = &'a [u8]>,
{
    certificates
        .into_iter()
        .enumerate()
        .map(|(index, der)| {
            reqwest::Certificate::from_der(der).map_err(|err| {
                HttpError::ClientInit(format!(
                    "Failed to load TLS root certificate {index}: {err}"
                ))
            })
        })
        .collect()
}
