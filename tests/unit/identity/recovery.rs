use super::{
    PasswordRecoveryRepository, PasswordRecoveryService, RecoveryEmailError, RecoveryEmailSender,
};
use crate::identity::application::RepositoryError;
use async_trait::async_trait;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct FakeRepository {
    token: Mutex<Option<Vec<u8>>>,
    account_exists: bool,
}

#[async_trait]
impl PasswordRecoveryRepository for FakeRepository {
    async fn create_reset_token(
        &self,
        _email: &str,
        token_hash: &[u8],
        _expires_at_unix: i64,
    ) -> Result<bool, RepositoryError> {
        *self.token.lock().map_err(|_| RepositoryError::Storage)? = Some(token_hash.to_vec());
        Ok(self.account_exists)
    }

    async fn remove_reset_token(&self, token_hash: &[u8]) -> Result<(), RepositoryError> {
        let mut stored = self.token.lock().map_err(|_| RepositoryError::Storage)?;
        if stored.as_deref() == Some(token_hash) {
            *stored = None;
        }
        Ok(())
    }

    async fn complete_password_reset(
        &self,
        token_hash: &[u8],
        _password_hash: &str,
    ) -> Result<bool, RepositoryError> {
        let mut stored = self.token.lock().map_err(|_| RepositoryError::Storage)?;
        if stored.as_deref() == Some(token_hash) {
            *stored = None;
            Ok(true)
        } else {
            Ok(false)
        }
    }
}

#[derive(Default)]
struct FakeEmailSender {
    sent: Mutex<Option<(String, String)>>,
    available: bool,
    fails: bool,
}

#[async_trait]
impl RecoveryEmailSender for FakeEmailSender {
    fn is_available(&self) -> bool {
        self.available
    }

    async fn send_reset_link(&self, email: &str, token: &str) -> Result<(), RecoveryEmailError> {
        if self.fails {
            return Err(RecoveryEmailError::Failed);
        }
        *self.sent.lock().map_err(|_| RecoveryEmailError::Failed)? =
            Some((email.to_owned(), token.to_owned()));
        Ok(())
    }
}

#[tokio::test]
async fn reset_token_is_sent_once_and_only_its_hash_is_persisted() {
    let repository = Arc::new(FakeRepository {
        account_exists: true,
        ..FakeRepository::default()
    });
    let sender = FakeEmailSender {
        available: true,
        ..FakeEmailSender::default()
    };
    let repository_port: Arc<dyn PasswordRecoveryRepository> = repository.clone();
    let service = PasswordRecoveryService::new(repository_port);

    let delivery = service
        .prepare_reset(" ADMIN@example.com ", &sender)
        .await
        .unwrap_or_else(|error| panic!("recovery request must succeed: {error}"))
        .unwrap_or_else(|| panic!("an existing account must produce a delivery"));
    assert_eq!(format!("{delivery:?}"), "ResetDelivery([REDACTED])");
    assert!(
        sender
            .sent
            .lock()
            .unwrap_or_else(|error| panic!("{error}"))
            .is_none(),
        "preparing must not send the email"
    );
    service
        .deliver_reset(delivery, &sender)
        .await
        .unwrap_or_else(|error| panic!("delivery must succeed: {error}"));

    let sent = sender
        .sent
        .lock()
        .unwrap_or_else(|error| panic!("fake email must be readable: {error}"))
        .clone()
        .unwrap_or_else(|| panic!("reset email must be sent"));
    let stored_hash = repository
        .token
        .lock()
        .unwrap_or_else(|error| panic!("fake token storage must be readable: {error}"))
        .clone()
        .unwrap_or_else(|| panic!("reset token hash must be stored"));
    assert_eq!(sent.0, "admin@example.com");
    assert_eq!(sent.1.len(), 64);
    assert_ne!(stored_hash, sent.1.as_bytes());

    service
        .complete_reset(&sent.1, "a-new-long-password")
        .await
        .unwrap_or_else(|error| panic!("sent token must reset password: {error}"));
    assert!(
        repository
            .token
            .lock()
            .unwrap_or_else(|error| panic!("fake token storage must be readable: {error}"))
            .is_none()
    );
}

#[tokio::test]
async fn unavailable_delivery_does_not_create_reset_token() {
    let repository = Arc::new(FakeRepository {
        account_exists: true,
        ..FakeRepository::default()
    });
    let sender = FakeEmailSender::default();
    let repository_port: Arc<dyn PasswordRecoveryRepository> = repository.clone();
    let service = PasswordRecoveryService::new(repository_port);

    assert!(matches!(
        service.prepare_reset("admin@example.com", &sender).await,
        Err(crate::identity::application::IdentityError::Unavailable)
    ));
    assert!(
        repository
            .token
            .lock()
            .unwrap_or_else(|error| panic!("fake token storage must be readable: {error}"))
            .is_none()
    );
}

#[tokio::test]
async fn missing_account_produces_no_delivery() {
    let repository = Arc::new(FakeRepository::default());
    let sender = FakeEmailSender {
        available: true,
        ..FakeEmailSender::default()
    };
    let repository_port: Arc<dyn PasswordRecoveryRepository> = repository;
    let service = PasswordRecoveryService::new(repository_port);

    assert!(matches!(
        service.prepare_reset("nobody@example.com", &sender).await,
        Ok(None)
    ));
}

#[tokio::test]
async fn failed_delivery_removes_the_reset_token() {
    let repository = Arc::new(FakeRepository {
        account_exists: true,
        ..FakeRepository::default()
    });
    let sender = FakeEmailSender {
        available: true,
        fails: true,
        ..FakeEmailSender::default()
    };
    let repository_port: Arc<dyn PasswordRecoveryRepository> = repository.clone();
    let service = PasswordRecoveryService::new(repository_port);
    let delivery = service
        .prepare_reset("admin@example.com", &sender)
        .await
        .unwrap_or_else(|error| panic!("{error}"))
        .unwrap_or_else(|| panic!("an existing account must produce a delivery"));

    assert!(matches!(
        service.deliver_reset(delivery, &sender).await,
        Err(crate::identity::application::IdentityError::Unavailable)
    ));
    assert!(
        repository
            .token
            .lock()
            .unwrap_or_else(|error| panic!("{error}"))
            .is_none()
    );
}
