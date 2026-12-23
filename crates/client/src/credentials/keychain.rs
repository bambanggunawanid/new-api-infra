use std::sync::mpsc;
use std::time::Duration;

use blance_common::Secret;

/// The name of our service in the keychain.
const SERVICE: &str = "blance";
/// The system may ask the customer for a password. After this time we go on without the keychain.
const PATIENCE: Duration = Duration::from_secs(90);

/// The keychain could not do it: there is none, it is locked, or the customer said no.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the keychain does not work")]
pub struct KeychainError;

/// A place for secrets that the system looks after.
pub trait Keychain: Send + Sync {
    /// `Ok(None)`: it works and has no such entry.
    ///
    /// # Errors
    /// [`KeychainError`]
    fn get(&self, account: &str) -> Result<Option<Secret<String>>, KeychainError>;

    /// # Errors
    /// [`KeychainError`]
    fn set(&self, account: &str, secret: &Secret<String>) -> Result<(), KeychainError>;

    /// Deleting what is not there is fine.
    ///
    /// # Errors
    /// [`KeychainError`]
    fn delete(&self, account: &str) -> Result<(), KeychainError>;
}

/// Keychain on macOS, Credential Manager on Windows, Secret Service on Linux.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemKeychain;

impl SystemKeychain {
    /// Runs on a thread of its own: the library waits for D-Bus in a way that an async thread does not allow, and a
    /// system that never answers must not stop us.
    fn run<T: Send + 'static>(
        account: &str,
        work: impl FnOnce(keyring::v1::Entry) -> keyring::v1::Result<T> + Send + 'static,
    ) -> Result<Option<T>, KeychainError> {
        let (tell, hear) = mpsc::sync_channel(1);
        let account = account.to_owned();
        std::thread::Builder::new()
            .name("keychain".to_owned())
            .spawn(move || {
                let _ = tell.send(keyring::v1::Entry::new(SERVICE, &account).and_then(work));
            })
            .map_err(|_| KeychainError)?;
        match hear.recv_timeout(PATIENCE) {
            Ok(Ok(value)) => Ok(Some(value)),
            Ok(Err(keyring::v1::Error::NoEntry)) => Ok(None),
            Ok(Err(_)) | Err(_) => Err(KeychainError),
        }
    }
}

impl Keychain for SystemKeychain {
    fn get(&self, account: &str) -> Result<Option<Secret<String>>, KeychainError> {
        Self::run(account, |entry| entry.get_password().map(Secret::new))
    }

    fn set(&self, account: &str, secret: &Secret<String>) -> Result<(), KeychainError> {
        let secret = secret.clone();
        Self::run(account, move |entry| entry.set_password(secret.expose()))?.ok_or(KeychainError)
    }

    fn delete(&self, account: &str) -> Result<(), KeychainError> {
        Self::run(account, |entry| entry.delete_credential()).map(|_| ())
    }
}
