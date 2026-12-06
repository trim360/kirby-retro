//! Clients HTTP. Deux profils : le site de l'utilisateur (http toléré en LAN) et
//! les composants / mises à jour (https obligatoire, aucun repli en clair).

use std::time::Duration;

/// Cloudflare refuse les User-Agent exotiques : on se présente comme un navigateur.
pub const USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:128.0) Gecko/20100101 Firefox/128.0 KirbyRetroLauncher/2.0";

fn build(https_only: bool) -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .user_agent(USER_AGENT)
        .https_only(https_only)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        // Corps de réponse : durée totale, donc assez large pour RetroArch (200 Mo) sur une petite ligne.
        .timeout_recv_body(Some(Duration::from_secs(60 * 45)))
        .tls_config(ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).root_certs(ureq::tls::RootCerts::PlatformVerifier).build())
        .http_status_as_error(true)
        .build();
    ureq::Agent::new_with_config(config)
}

/// Pour le site configuré par l'utilisateur.
pub fn site_agent() -> ureq::Agent {
    build(false)
}

/// Pour les binaires et les mises à jour : https uniquement.
pub fn secure_agent() -> ureq::Agent {
    build(true)
}
