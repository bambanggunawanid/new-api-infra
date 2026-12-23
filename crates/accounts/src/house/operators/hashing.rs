//! Operators' passwords: Argon2id with OWASP's second setting, the whole result sealed in the database. They have a permit
//! of their own, so that a flood of customers' sign-ins never keeps an operator out (35-security.md 6).

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher as _, PasswordVerifier as _};
use argon2::{Algorithm, Argon2, Params, Version};
use blance_common::Secret;
use tokio::sync::Semaphore;

use crate::house::OpsError;

/// One runs, four wait.
const PLACES: usize = 5;
const PATIENCE: Duration = Duration::from_secs(5);

pub(crate) struct Hashing {
    places: Arc<Semaphore>,
    running: Arc<Semaphore>,
}

impl Default for Hashing {
    fn default() -> Self {
        Self { places: Arc::new(Semaphore::new(PLACES)), running: Arc::new(Semaphore::new(1)) }
    }
}

impl Hashing {
    async fn run<T: Send + 'static>(&self, work: impl FnOnce() -> T + Send + 'static) -> Result<T, OpsError> {
        let busy = || OpsError::refused("Sign-in is busy. Try again in a moment.");
        let place = self.places.clone().try_acquire_owned().map_err(|_| busy())?;
        let turn = tokio::time::timeout(PATIENCE, self.running.clone().acquire_owned()).await;
        let turn = turn.map_err(|_| busy())?.map_err(|_| busy())?;
        // The permits go with the work: when the caller leaves, the processor is still in use until it is done.
        let work = move || {
            let done = work();
            drop((place, turn));
            done
        };
        tokio::task::spawn_blocking(work).await.map_err(|_| busy())
    }

    pub(super) async fn hash(&self, password: Secret<String>) -> Result<Secret<String>, OpsError> {
        self.run(move || hash(&password))
            .await?
            .ok_or_else(|| OpsError::refused("This password cannot be used. Choose another one."))
    }

    /// `stored` is `None` for an unknown name. The same work is done then, so the time tells nothing.
    pub(super) async fn is_right(
        &self,
        password: Secret<String>,
        stored: Option<Secret<String>>,
    ) -> Result<bool, OpsError> {
        static NOBODY: LazyLock<Option<Secret<String>>> =
            LazyLock::new(|| hash(&Secret::new("nobody has this password".to_owned())));
        self.run(move || match stored {
            Some(stored) => is_right(&password, &stored),
            None => {
                let _same_work = NOBODY.as_ref().is_some_and(|stored| is_right(&password, stored));
                false
            }
        })
        .await
    }
}

fn argon2() -> Option<Argon2<'static>> {
    let params = Params::new(19_456, 2, 1, None).ok()?;
    Some(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
}

fn hash(password: &Secret<String>) -> Option<Secret<String>> {
    let hashed = argon2()?.hash_password(password.expose().as_bytes()).ok()?;
    Some(Secret::new(hashed.to_string()))
}

fn is_right(password: &Secret<String>, stored: &Secret<String>) -> bool {
    let (Some(argon2), Ok(stored)) = (argon2(), PasswordHash::new(stored.expose())) else { return false };
    argon2.verify_password(password.expose().as_bytes(), &stored).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secret(text: &str) -> Secret<String> {
        Secret::new(text.to_owned())
    }

    #[tokio::test]
    async fn a_password_is_recognised_and_an_unknown_name_is_only_wrong() {
        let hashing = Hashing::default();
        let stored = hashing.hash(secret("a long password")).await.unwrap();
        assert!(stored.expose().starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
        assert!(hashing.is_right(secret("a long password"), Some(stored.clone())).await.unwrap());
        assert!(!hashing.is_right(secret("a long Password"), Some(stored)).await.unwrap());
        assert!(!hashing.is_right(secret("nobody has this password"), None).await.unwrap());
        assert!(!hashing.is_right(secret("x"), Some(secret("not a hash"))).await.unwrap());
    }

    #[tokio::test]
    async fn security_6_one_runs_four_wait_and_the_next_one_is_told() {
        let hashing = Hashing::default();
        let all = hashing.places.clone().try_acquire_many_owned(5).unwrap();
        let refused = hashing.run(|| ()).await.unwrap_err();
        assert_eq!(refused.to_string(), "Sign-in is busy. Try again in a moment.");
        drop(all);
        assert!(hashing.run(|| ()).await.is_ok());
        assert_eq!((hashing.places.available_permits(), hashing.running.available_permits()), (5, 1));
    }
}
