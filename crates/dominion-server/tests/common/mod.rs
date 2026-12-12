/// rmcp enables reqwest's rustls-no-provider feature even for loopback HTTP.
pub fn http_client() -> reqwest::Client {
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::new()
}
