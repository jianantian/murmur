//! Trusted host boundary. The SDK verifies callbacks. No token is handed to the UI.
#[cfg(any(target_vendor = "apple", target_os = "android", test))]
use murmur_core::auth::ONLINE_API;
use murmur_core::auth::{DEVELOPMENT_CALLBACK, ONLINE_CALLBACK, ONLINE_ISSUER};
use murmur_core::{
    Client, Remote, Session,
    auth::{Auth, AuthError, NativeError},
};
use std::{path::PathBuf, sync::Arc};
use tokio::sync::Mutex;

pub type SharedHost = Arc<Mutex<Host>>;

pub struct Host {
    client: Client,
    local_only: bool,
    /// The account a headless run restores into, when a test supplied one.
    account: Option<Arc<dyn Remote>>,
    auth: Option<Auth>,
    started: Option<url::Url>,
}

pub enum Command {
    Restore,
    Login,
    Callback(String),
    Cancel,
    Logout,
}

pub enum Outcome {
    Active(Session),
    SignedOut(Session, bool),
    Browser { url: url::Url },
    Ignored,
    Cancelled,
}

fn issuer() -> &'static str {
    option_env!("MURMUR_EMBLEM_ISSUER").unwrap_or(ONLINE_ISSUER)
}

#[cfg(any(target_vendor = "apple", target_os = "android"))]
fn api_origin() -> &'static str {
    option_env!("MURMUR_API_ORIGIN").unwrap_or(ONLINE_API)
}

fn accepts_callback(issuer: &str, url: &str) -> bool {
    let expected = if issuer == ONLINE_ISSUER {
        ONLINE_CALLBACK
    } else {
        DEVELOPMENT_CALLBACK
    };
    murmur_core::auth::LoginRoute::matches_callback(expected, url)
}

pub fn is_login_callback(url: &str) -> bool {
    accepts_callback(issuer(), url)
}

#[cfg(any(target_vendor = "apple", target_os = "android", test))]
fn settings_for(issuer: &str, api: &str) -> Result<murmur_core::auth::Settings, AuthError> {
    use murmur_core::auth::Settings;
    // Never send an online grant to a local or mismatched resource server.
    if issuer == ONLINE_ISSUER && api == ONLINE_API {
        Settings::online()
    } else if issuer == ONLINE_ISSUER || api == ONLINE_API {
        Err(NativeError::Configuration.into())
    } else {
        Settings::development(issuer, api)
    }
}

#[cfg(any(target_vendor = "apple", target_os = "android"))]
fn settings() -> Result<murmur_core::auth::Settings, AuthError> {
    settings_for(issuer(), api_origin())
}

#[cfg(any(target_vendor = "apple", target_os = "android"))]
fn device_vault(settings: &murmur_core::auth::Settings) -> Box<dyn murmur_core::auth::DeviceVault> {
    #[cfg(target_vendor = "apple")]
    {
        Box::new(murmur_core::auth::AppleVault::new(settings))
    }
    #[cfg(target_os = "android")]
    {
        Box::new(murmur_core::auth::AndroidVault::new(settings))
    }
}

impl Host {
    pub async fn open(
        dir: PathBuf,
        local_only: bool,
        account: Option<Arc<dyn Remote>>,
    ) -> Result<SharedHost, murmur_core::Error> {
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(|_| murmur_core::Error::Storage)?;
        let client = Client::open(dir.join("murmur.sqlite3")).await?;
        Ok(Arc::new(Mutex::new(Self {
            client,
            local_only,
            account,
            auth: None,
            started: None,
        })))
    }

    pub async fn cached_entries(&self) -> Vec<murmur_core::Entry> {
        if self.local_only {
            return Vec::new();
        }
        self.client.cached_entries().await.unwrap_or_default()
    }

    pub fn set_telemetry(&self, telemetry: murmur_core::telemetry::TelemetryClient) {
        self.client.set_telemetry(telemetry);
    }

    async fn connect(&mut self, command: &Command) -> Result<(), AuthError> {
        #[cfg(any(target_vendor = "apple", target_os = "android"))]
        {
            let login = matches!(command, Command::Login);
            if self.auth.is_some() && !login {
                return Ok(());
            }
            let primary = settings()?;
            if matches!(command, Command::Restore) && device_vault(&primary).read()?.is_none() {
                return Ok(());
            }
            let vault = device_vault(&primary);
            let connected = match Auth::connect(self.client.clone(), primary, vault).await {
                Ok(auth) => Ok(auth),
                Err(AuthError::Sdk(NativeError::Protocol)) if login => {
                    let retry = settings()?;
                    let retry_vault = device_vault(&retry);
                    Auth::connect(self.client.clone(), retry, retry_vault).await
                }
                Err(err) => Err(err),
            };
            self.auth = Some(connected?);
        }
        #[cfg(not(any(target_vendor = "apple", target_os = "android")))]
        if !matches!(command, Command::Restore) {
            return Err(NativeError::Configuration.into());
        }
        Ok(())
    }

    pub async fn run(&mut self, command: Command) -> Result<Outcome, AuthError> {
        if self.local_only {
            return match command {
                Command::Restore => Ok(Outcome::Active(match self.account.clone() {
                    Some(remote) => self.client.sign_in(remote).await?,
                    None => self.client.guest().await?,
                })),
                Command::Logout if self.account.is_some() => {
                    Ok(Outcome::SignedOut(self.client.guest().await?, false))
                }
                Command::Login => Err(NativeError::Configuration.into()),
                _ => Ok(Outcome::Cancelled),
            };
        }
        if let Command::Callback(_) = &command
            && self.auth.is_none()
        {
            return Ok(Outcome::Ignored);
        }
        #[cfg(any(target_vendor = "apple", target_os = "android"))]
        if matches!(command, Command::Logout) && self.auth.is_none() {
            let vault = device_vault(&settings()?);
            vault.replace(None)?;
            return Ok(Outcome::SignedOut(self.client.guest().await?, true));
        }
        if matches!(command, Command::Cancel) && self.auth.is_none() {
            return Ok(Outcome::Cancelled);
        }
        self.connect(&command).await?;
        let Some(auth) = self.auth.as_mut() else {
            return Ok(Outcome::Active(self.client.guest().await?));
        };
        match command {
            Command::Restore => Ok(Outcome::Active(auth.restore().await?)),
            Command::Login => {
                let url = auth.begin_login().await?;
                self.started = Some(url.clone());
                Ok(Outcome::Browser { url })
            }
            Command::Cancel => {
                if let Some(url) = self.started.take() {
                    auth.cancel_login(&url)?;
                }
                Ok(Outcome::Cancelled)
            }
            Command::Callback(url) => {
                let session = auth.complete_login(&url).await?;
                self.started = None;
                Ok(Outcome::Active(session))
            }
            Command::Logout => {
                self.started = None;
                let (guest, outcome) = auth.logout().await?;
                Ok(Outcome::SignedOut(guest, outcome.remote_logout_failed))
            }
        }
    }
}

pub fn error_reason(error: &AuthError) -> &'static str {
    match error {
        AuthError::Sdk(NativeError::Storage) => "keychain_storage",
        AuthError::Sdk(NativeError::InvalidCallback) => "invalid_callback",
        AuthError::Sdk(NativeError::Cancelled) => "cancelled",
        AuthError::Sdk(NativeError::Configuration) => "config_mismatch",
        AuthError::Sdk(
            NativeError::RecoveryRequired | NativeError::InvalidGrant | NativeError::SignInRequired,
        ) => "token_expired",
        AuthError::Core(_) => "core_storage",
        _ => "network_or_emblem",
    }
}

pub fn message(error: AuthError) -> &'static str {
    match error {
        AuthError::Sdk(NativeError::Storage) => {
            if cfg!(target_os = "android") {
                "error.auth.secure_storage"
            } else {
                "error.auth.keychain"
            }
        }
        AuthError::Sdk(NativeError::InvalidCallback) => "error.auth.invalid_callback",
        AuthError::Sdk(NativeError::Cancelled) => "error.auth.cancelled",
        AuthError::Sdk(NativeError::Configuration) => "error.auth.configuration",
        AuthError::Sdk(
            NativeError::RecoveryRequired | NativeError::InvalidGrant | NativeError::SignInRequired,
        ) => "error.auth.expired",
        AuthError::Core(_) => "error.auth.local_switch",
        _ => "error.auth.generic",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn online_and_local_development_auth_stay_strictly_isolated() {
        let local = "http://127.0.0.1:4444";
        let online_cb = format!("{ONLINE_CALLBACK}?code=test");
        let dev_cb = format!("{DEVELOPMENT_CALLBACK}?code=test");

        assert!(settings_for(ONLINE_ISSUER, ONLINE_API).is_ok());
        assert!(settings_for(local, "http://127.0.0.1:9000").is_ok());
        assert!(settings_for(ONLINE_ISSUER, "http://127.0.0.1:9000").is_err());
        assert!(settings_for(local, ONLINE_API).is_err());

        assert!(accepts_callback(ONLINE_ISSUER, &online_cb));
        assert!(!accepts_callback(ONLINE_ISSUER, &dev_cb));
        for suffix in ["?", "?code=test#extra", "?code=test\n", "/?code=test"] {
            assert!(!accepts_callback(
                ONLINE_ISSUER,
                &format!("{ONLINE_CALLBACK}{suffix}")
            ));
        }
        assert!(accepts_callback(local, &dev_cb));
        assert!(!accepts_callback(local, &online_cb));
        assert!(!accepts_callback(
            ONLINE_ISSUER,
            "murmur://oauth/callback?code=test"
        ));
    }
}
