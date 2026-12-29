//! Trusted host boundary. Hand only Session to the UI.
use crate::{AccountId, Client, Credentials, HttpRemote, Session, UploadError};
use emblem_native::{Config, LoginRegistration, LoginRoutes, NativeClient, SessionSnapshot};
pub use emblem_native::{DeviceVault, Error as NativeError, LoginRoute, LogoutOutcome};
use reqwest::Url;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

#[cfg(target_vendor = "apple")]
mod apple;
#[cfg(target_vendor = "apple")]
pub use apple::AppleVault;

#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
pub use android::AndroidVault;

#[cfg(test)]
mod emblem_live;

pub const ONLINE_ISSUER: &str = match option_env!("MURMUR_EMBLEM_ISSUER") {
    Some(v) => v,
    None => STAGING_ISSUER,
};
pub const ONLINE_API: &str = match option_env!("MURMUR_API_ORIGIN") {
    Some(v) => v,
    None => "https://api.example.com",
};
pub const ONLINE_CALLBACK: &str = match option_env!("MURMUR_OAUTH_CALLBACK") {
    Some(v) => v,
    None => STAGING_QA_CALLBACK,
};
pub const ONLINE_PRIMARY_CALLBACK: &str = match option_env!("MURMUR_PRIMARY_CALLBACK") {
    Some(v) => v,
    None => STAGING_CALLBACK,
};

pub const PRODUCTION_ISSUER: &str = "https://auth.example.com";
pub const PRODUCTION_API: &str = "https://api.example.com";
pub const PRODUCTION_CALLBACK: &str = "https://api.example.com/oauth/callback";

pub const STAGING_ISSUER: &str = "https://auth.staging.example.com";
pub const STAGING_API: &str = "https://api.staging.example.com";
pub const STAGING_CALLBACK: &str = "https://api.staging.example.com/oauth/callback";

pub const STAGING_COMPAT_CALLBACK: &str = "com.murmur.app.compat:/oauth/callback";

// Bound to the existing Keychain / Keystore namespace on installed devices.
const STAGING_COMPAT_CLIENT: &str = "murmur-mobile-compat";
pub const STAGING_QA_CALLBACK: &str = "com.murmur.app.qa:/oauth/callback";
const STAGING_QA_CLIENT: &str = "murmur-mobile-qa";
pub const DEVELOPMENT_CALLBACK: &str = "com.murmur.app:/oauth/callback";

// The installed online app owns the QA scheme and its existing device vault.
// Only the API origin differs between online and staging QA.
const QA_PAIR: LoginRegistration = LoginRegistration {
    app_id: "murmur",
    platform: "shared",
    issuer: ONLINE_ISSUER,
    audience: "murmur-api",
    primary_client_id: "murmur-mobile",
    primary_redirect_uri: ONLINE_PRIMARY_CALLBACK,
    compat_client_id: STAGING_QA_CLIENT,
    compat_redirect_uri: ONLINE_CALLBACK,
};

const COMPAT_PAIR: LoginRegistration = LoginRegistration {
    issuer: STAGING_ISSUER,
    primary_redirect_uri: STAGING_CALLBACK,
    compat_client_id: STAGING_COMPAT_CLIENT,
    compat_redirect_uri: STAGING_COMPAT_CALLBACK,
    ..QA_PAIR
};

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error(transparent)]
    Sdk(#[from] NativeError),
    #[error(transparent)]
    Core(#[from] crate::Error),
}

pub struct Settings {
    config: Config,
    api: String,
}

impl Settings {
    pub fn development(issuer: &str, api: &str) -> Result<Self, AuthError> {
        Self::build(issuer, api, DEVELOPMENT_CALLBACK, true)
    }

    fn registered_private(api: &str, pair: LoginRegistration) -> Result<Self, AuthError> {
        let mut settings = Self::production(pair.issuer, api, pair.primary_redirect_uri)?;
        settings.config.registration = Some(pair);
        let routes = LoginRoutes::for_primary(settings.config)?;
        settings.config = routes.config(LoginRoute::Compat).clone();
        Ok(settings)
    }

    pub fn staging_compat() -> Result<Self, AuthError> {
        Self::registered_private(STAGING_API, COMPAT_PAIR)
    }

    pub fn online() -> Result<Self, AuthError> {
        Self::registered_private(ONLINE_API, QA_PAIR)
    }

    pub fn staging_qa() -> Result<Self, AuthError> {
        Self::registered_private(STAGING_API, QA_PAIR)
    }

    /// Supply the exact registered, OS-associated HTTPS callback.
    pub fn production(issuer: &str, api: &str, callback: &str) -> Result<Self, AuthError> {
        Self::build(issuer, api, callback, false)
    }

    fn build(
        issuer: &str,
        api: &str,
        callback: &str,
        development: bool,
    ) -> Result<Self, AuthError> {
        let redirect_uri = Url::parse(callback).map_err(|_| NativeError::Configuration)?;
        if issuer.ends_with('/')
            || redirect_uri.as_str() != callback
            || !redirect_uri.username().is_empty()
            || redirect_uri.password().is_some()
            || redirect_uri.query().is_some()
            || redirect_uri.fragment().is_some()
            || (!development && redirect_uri.scheme() != "https")
        {
            return Err(NativeError::Configuration.into());
        }
        HttpRemote::endpoint(api, development)?;
        Ok(Self {
            config: Config {
                issuer: issuer.into(),
                redirect_uri,
                development,
                registration: None,
                client_id: "murmur-mobile".into(),
                audience: "murmur-api".into(),
                scopes: [
                    "openid",
                    "profile",
                    "offline_access",
                    "murmur:read",
                    "murmur:write",
                ]
                .map(String::from)
                .to_vec(),
            },
            api: api.into(),
        })
    }
}

pub struct Auth {
    client: Client,
    sdk: Arc<NativeClient>,
    api: String,
    callback: String,
    development: bool,
}

impl Auth {
    /// Use one host and one exclusive vault per installation/environment.
    pub async fn connect(
        client: Client,
        settings: Settings,
        vault: Box<dyn DeviceVault>,
    ) -> Result<Self, AuthError> {
        let config = settings.config;
        let callback = config.redirect_uri.to_string();
        let development = config.development && config.issuer != STAGING_ISSUER;
        let sdk = Arc::new(NativeClient::connect_device(config, vault).await?);
        Ok(Self {
            client,
            sdk,
            api: settings.api,
            callback,
            development,
        })
    }

    /// A missing session permits guest capture. Discovery, verification and storage
    /// failures must be surfaced instead of silently assigning a new identity.
    pub async fn restore(&mut self) -> Result<Session, AuthError> {
        match self.sdk.restore_snapshot().await {
            Ok(snapshot) => self.activate(snapshot).await,
            Err(NativeError::SignInRequired)
                if matches!(
                    self.sdk.session_snapshot(),
                    Err(NativeError::SignInRequired)
                ) =>
            {
                Ok(self.client.guest().await?)
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Open the result in the system browser. Do not log authorization URLs.
    pub async fn begin_login(&mut self) -> Result<Url, AuthError> {
        match self.sdk.session_snapshot() {
            Err(NativeError::SignInRequired) => (),
            Err(NativeError::RecoveryRequired) => {
                // A refresh may have been interrupted while an old timeline is still open.
                self.client.guest().await?;
            }
            Ok(_) | Err(NativeError::RefreshRequired) => return Err(NativeError::Changed.into()),
            Err(error) => return Err(error.into()),
        }
        Ok(self.sdk.sign_in()?)
    }

    pub fn cancel_login(&mut self, started: &Url) -> Result<bool, AuthError> {
        Ok(self.sdk.cancel_sign_in_url(started)?)
    }

    pub fn uses_compat(&self) -> bool {
        self.callback == STAGING_COMPAT_CALLBACK
    }

    /// Switching routes must never replace a signed-in account or its refresh operation.
    pub fn abandon_pending_login(&self) -> Result<(), AuthError> {
        if !matches!(
            self.sdk.session_snapshot(),
            Err(NativeError::SignInRequired)
        ) {
            return Err(NativeError::Changed.into());
        }
        self.sdk.cancel_sign_in()?;
        Ok(())
    }

    pub async fn complete_login(&mut self, callback: &str) -> Result<Session, AuthError> {
        if !LoginRoute::matches_callback(&self.callback, callback) {
            return Err(NativeError::InvalidCallback.into());
        }
        let url = Url::parse(callback).map_err(|_| NativeError::InvalidCallback)?;
        let verified = self.sdk.complete_sign_in_snapshot(&url).await?;
        self.activate(verified).await
    }

    async fn activate(&self, snapshot: SessionSnapshot) -> Result<Session, AuthError> {
        let account = AccountId::parse(&snapshot.account_id.to_string())?;
        let tokens = Arc::new(BoundTokens {
            sdk: self.sdk.clone(),
            revision: snapshot.session_revision,
            generation: AtomicU64::new(snapshot.generation),
            account,
        });
        let remote = if self.development {
            HttpRemote::development(&self.api, account, tokens)?
        } else {
            HttpRemote::new(&self.api, account, tokens)?
        };
        let mut session = self.client.sign_in(Arc::new(remote)).await?;
        session.display_name = snapshot
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty() && !name.contains(char::is_control))
            .map(Arc::from);
        // Cached rows are available immediately. The worker publishes page errors to the timeline.
        let refresh = session.request_page(crate::Loading::Refresh)?;
        tokio::spawn(async move {
            let _ = refresh.await;
        });
        Ok(session)
    }

    /// Close the old timeline before revocation. Reports remote failure separately.
    pub async fn logout(&mut self) -> Result<(Session, LogoutOutcome), AuthError> {
        let guest = self.client.guest().await;
        let outcome = self.sdk.sign_out().await?;
        Ok((guest?, outcome))
    }
}

struct BoundTokens {
    sdk: Arc<NativeClient>,
    account: AccountId,
    revision: i64,
    generation: AtomicU64,
}

#[async_trait::async_trait]
impl Credentials for BoundTokens {
    async fn token(&self, account: AccountId, refresh: bool) -> Result<String, UploadError> {
        if account != self.account || self.sdk.session_generation(self.revision).is_err() {
            return Err(UploadError::Unauthorized);
        }
        let snapshot = if refresh {
            self.sdk
                .refresh_generation(self.revision, self.generation.load(Ordering::Acquire))
                .await
        } else {
            self.sdk.restore_snapshot().await
        }
        .map_err(|e| match e {
            // Network/discovery/timeout failures during silent 1h token refresh are transient,
            // never revoke the user's 30-day session on a connectivity blip.
            NativeError::Protocol => UploadError::Transient,
            _ => UploadError::Unauthorized,
        })?;
        if snapshot.session_revision != self.revision
            || snapshot.account_id.to_string() != account.0.to_string()
        {
            return Err(UploadError::Unauthorized);
        }
        self.generation
            .fetch_max(snapshot.generation, Ordering::AcqRel);
        Ok(snapshot.access_token.expose_secret().to_owned())
    }
}

#[cfg(test)]
mod registration_tests {
    use super::*;

    #[test]
    fn online_and_qa_use_the_installed_callback_with_strict_discovery() {
        for (settings, api) in [
            (Settings::online().unwrap(), ONLINE_API),
            (Settings::staging_qa().unwrap(), STAGING_API),
        ] {
            assert_eq!(settings.api, api);
            let config = settings.config;
            assert!(!config.development);
            assert_eq!(config.issuer, ONLINE_ISSUER);
            assert_eq!(config.client_id, "murmur-mobile-qa");
            assert_eq!(
                config.redirect_uri.as_str(),
                "com.murmur.app.qa:/oauth/callback"
            );
            assert_eq!(config.redirect_uri.as_str(), ONLINE_CALLBACK);
            assert_eq!(config.registration, Some(QA_PAIR));
        }
        assert!(Settings::registered_private("http://127.0.0.1:9000", QA_PAIR).is_err());
    }

    #[test]
    fn private_clients_cannot_exchange_registrations() {
        let mut primary = Settings::production(STAGING_ISSUER, STAGING_API, STAGING_CALLBACK)
            .unwrap()
            .config;
        primary.registration = Some(QA_PAIR);
        let mut alternate = Settings::staging_compat().unwrap().config;
        assert!(!alternate.development);
        assert_eq!(alternate.registration, Some(COMPAT_PAIR));
        assert!(LoginRoutes::new(primary.clone(), alternate.clone()).is_err());
        alternate.registration = Some(QA_PAIR);
        assert!(LoginRoutes::new(primary, alternate).is_err());
    }

    #[test]
    fn only_explicit_development_enables_development_mode() {
        for settings in [
            Settings::production(PRODUCTION_ISSUER, PRODUCTION_API, PRODUCTION_CALLBACK),
            Settings::production(STAGING_ISSUER, STAGING_API, STAGING_CALLBACK),
        ] {
            let config = settings.unwrap().config;
            assert!(config.registration.is_none());
            assert!(!config.development);
        }
        let dev = Settings::development("http://localhost:4444", "http://localhost:9000").unwrap();
        assert!(dev.config.development);
        assert!(dev.config.registration.is_none());
    }
}
