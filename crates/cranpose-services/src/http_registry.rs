use crate::http::{HttpClient, HttpClientRef};

static PLATFORM_HTTP_CLIENT: crate::registry::ServiceRegistry<dyn HttpClient> =
    crate::registry::ServiceRegistry::new();

pub(crate) fn current() -> Option<HttpClientRef> {
    PLATFORM_HTTP_CLIENT.get()
}

/// Installs a custom process-wide HTTP client returned by [`crate::default_http_client`].
pub fn set_platform_http_client(client: HttpClientRef) {
    // forwards on purpose: the registry is private to this crate.
    PLATFORM_HTTP_CLIENT.set(client);
}

/// Removes a custom HTTP client previously installed via [`set_platform_http_client`].
pub fn clear_platform_http_client() {
    // forwards on purpose: pairs with `set_platform_http_client`.
    PLATFORM_HTTP_CLIENT.clear();
}
