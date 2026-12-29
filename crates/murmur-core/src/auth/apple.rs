use super::{DeviceVault, NativeError};
use security_framework::{
    access_control::{ProtectionMode, SecAccessControl},
    passwords::*,
};
use zeroize::Zeroizing;

const NOT_FOUND: i32 = -25300;
#[cfg(target_os = "macos")]
const MISSING_ENTITLEMENT: i32 = -34018;
const SERVICE: &str = "com.murmur.app.emblem.native.v1";

/// Dedicated item, separate from the Expo refresh-token key.
pub struct AppleVault {
    account: &'static str,
}
impl AppleVault {
    pub fn new(settings: &super::Settings) -> Self {
        Self {
            account: if settings.config.client_id == super::STAGING_COMPAT_CLIENT {
                "staging-compat"
            } else if settings.config.client_id == super::STAGING_QA_CLIENT {
                "staging-qa"
            } else if settings.config.development {
                "development"
            } else if settings.config.issuer == super::STAGING_ISSUER {
                "staging"
            } else {
                "production"
            },
        }
    }
    // Standalone Mac builds (without a provisioning profile) lack the data-protection
    // Keychain entitlement: reads return errSecItemNotFound while writes return
    // errSecMissingEntitlement. Use the login Keychain consistently on macOS.
    #[cfg(target_os = "macos")]
    fn uses_login_keychain(&self) -> bool {
        matches!(self.account, "staging-qa" | "production" | "development")
    }

    fn with_keychain<T>(
        &self,
        perform: impl Fn(PasswordOptions, bool) -> security_framework::base::Result<T>,
    ) -> security_framework::base::Result<T> {
        let options = || PasswordOptions::new_generic_password(SERVICE, self.account);
        #[cfg(target_os = "macos")]
        {
            if self.uses_login_keychain() {
                return perform(options(), false);
            }
            let mut protected = options();
            protected.use_protected_keychain();
            match perform(protected, true) {
                Err(e) if e.code() == MISSING_ENTITLEMENT => perform(options(), false),
                result => result,
            }
        }
        #[cfg(not(target_os = "macos"))]
        perform(options(), true)
    }
}

impl DeviceVault for AppleVault {
    fn read(&self) -> Result<Option<Zeroizing<Vec<u8>>>, NativeError> {
        match self.with_keychain(|options, _| generic_password(options)) {
            Ok(bytes) => Ok(Some(Zeroizing::new(bytes))),
            Err(e) if e.code() == NOT_FOUND => Ok(None),
            Err(_) => Err(NativeError::Storage),
        }
    }

    fn replace(&self, record: Option<&[u8]>) -> Result<(), NativeError> {
        let result = self.with_keychain(|mut options, protected| {
            let Some(bytes) = record else {
                return delete_generic_password_options(options);
            };
            if protected {
                let protection = SecAccessControl::create_with_protection(
                    Some(ProtectionMode::AccessibleAfterFirstUnlockThisDeviceOnly),
                    0,
                )?;
                options.set_access_control(protection);
            }
            set_generic_password_options(bytes, options)
        });
        match result {
            Ok(()) => Ok(()),
            Err(e) if record.is_none() && e.code() == NOT_FOUND => Ok(()),
            Err(_) => Err(NativeError::Storage),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::AppleVault;
    use crate::auth::{STAGING_API, STAGING_CALLBACK, STAGING_ISSUER, Settings};

    #[test]
    fn staging_has_its_own_keychain_account() {
        let staging = Settings::production(STAGING_ISSUER, STAGING_API, STAGING_CALLBACK).unwrap();
        let other = Settings::production(
            "https://issuer.example",
            "https://api.example",
            "https://api.example/oauth/callback",
        )
        .unwrap();
        let dev = Settings::development("http://localhost:4444", "http://localhost:9000").unwrap();
        let qa = Settings::staging_qa().unwrap();
        assert_eq!(
            AppleVault::new(&Settings::online().unwrap()).account,
            "staging-qa"
        );
        let compat = Settings::staging_compat().unwrap();
        assert_eq!(AppleVault::new(&compat).account, "staging-compat");
        assert_eq!(AppleVault::new(&qa).account, "staging-qa");
        #[cfg(target_os = "macos")]
        {
            assert!(AppleVault::new(&qa).uses_login_keychain());
            assert!(!AppleVault::new(&staging).uses_login_keychain());
            assert!(AppleVault::new(&other).uses_login_keychain());
            assert!(AppleVault::new(&dev).uses_login_keychain());
            assert!(!AppleVault::new(&compat).uses_login_keychain());
        }
        assert_eq!(AppleVault::new(&staging).account, "staging");
        assert_eq!(AppleVault::new(&other).account, "production");
        assert_eq!(AppleVault::new(&dev).account, "development");
    }
}
