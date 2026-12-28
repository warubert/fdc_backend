use super::{
    ConsumerAccountNotifier, ConsumerPasswordRecoveryService, ConsumerRecoveryRepository,
    NewResetToken, NotificationError, RESET_TOKEN_LIFETIME_SECONDS, ResetDelivery,
};
use crate::{
    application::Clock,
    consumers::{
        ConsumerEmail,
        application::{ConsumerApplicationError, ConsumerRepositoryError, StoreResolver},
    },
    credentials,
    identity::TenantId,
};
use async_trait::async_trait;
use std::sync::{Arc, Mutex, MutexGuard};
use uuid::Uuid;

type TestResult = Result<(), ConsumerApplicationError>;

const NOW: i64 = 1_800_000_000;
const EMAIL: &str = "ana@example.test";

struct FixedClock;

impl Clock for FixedClock {
    fn now_unix(&self) -> i64 {
        NOW
    }
}

struct OneStore(TenantId);

#[async_trait]
impl StoreResolver for OneStore {
    async fn resolve_store(&self, slug: &str) -> Result<Option<TenantId>, ConsumerRepositoryError> {
        Ok((slug.trim().eq_ignore_ascii_case("loja")).then_some(self.0))
    }
}

#[derive(Default)]
struct State {
    calls: usize,
    /// (loja, hash, expiração)
    pending: Vec<(TenantId, Vec<u8>, i64)>,
    completed_with: Vec<String>,
}

#[derive(Default)]
struct Repository(Mutex<State>);

impl Repository {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|_| panic!("fake state lock"))
    }
}

#[async_trait]
impl ConsumerRecoveryRepository for Repository {
    async fn create_reset_token(
        &self,
        tenant_id: TenantId,
        email: &ConsumerEmail,
        token: NewResetToken,
    ) -> Result<bool, ConsumerRepositoryError> {
        let mut state = self.state();
        state.calls += 1;
        if email.as_str() != EMAIL {
            return Ok(false);
        }
        state.pending.clear();
        state
            .pending
            .push((tenant_id, token.token_hash, token.expires_at_unix));
        Ok(true)
    }

    async fn remove_reset_token(
        &self,
        tenant_id: TenantId,
        token_hash: &[u8],
    ) -> Result<(), ConsumerRepositoryError> {
        self.state()
            .pending
            .retain(|token| !(token.0 == tenant_id && token.1 == token_hash));
        Ok(())
    }

    async fn complete_password_reset(
        &self,
        tenant_id: TenantId,
        token_hash: &[u8],
        password_hash: &str,
    ) -> Result<bool, ConsumerRepositoryError> {
        let mut state = self.state();
        state.calls += 1;
        let position = state
            .pending
            .iter()
            .position(|token| token.0 == tenant_id && token.1 == token_hash && token.2 > NOW);
        let Some(position) = position else {
            return Ok(false);
        };
        state.pending.remove(position);
        state.completed_with.push(password_hash.to_owned());
        Ok(true)
    }
}

#[derive(Default)]
struct Notifier {
    failing: bool,
    unavailable: bool,
    sent: Mutex<Vec<(String, String, String)>>,
}

#[async_trait]
impl ConsumerAccountNotifier for Notifier {
    fn is_available(&self) -> bool {
        !self.unavailable
    }

    async fn send_password_reset(
        &self,
        email: &str,
        store_slug: &str,
        token: &str,
    ) -> Result<(), NotificationError> {
        if self.failing {
            return Err(NotificationError);
        }
        self.sent.lock().map_err(|_| NotificationError)?.push((
            email.to_owned(),
            store_slug.to_owned(),
            token.to_owned(),
        ));
        Ok(())
    }
}

fn setup() -> (ConsumerPasswordRecoveryService, Arc<Repository>) {
    let repository = Arc::new(Repository::default());
    let service = ConsumerPasswordRecoveryService::new(
        Arc::new(OneStore(TenantId(Uuid::new_v4()))),
        repository.clone(),
        Arc::new(FixedClock),
    );
    (service, repository)
}

async fn delivery(
    service: &ConsumerPasswordRecoveryService,
    notifier: &Notifier,
) -> Result<ResetDelivery, ConsumerApplicationError> {
    service
        .prepare_reset("loja", EMAIL, Some(notifier))
        .await?
        .ok_or(ConsumerApplicationError::Internal)
}

async fn delivered_token(
    service: &ConsumerPasswordRecoveryService,
    notifier: &Notifier,
) -> Result<String, ConsumerApplicationError> {
    let delivery = delivery(service, notifier).await?;
    service.deliver_reset(delivery, notifier).await?;
    notifier
        .sent
        .lock()
        .map_err(|_| ConsumerApplicationError::Internal)?
        .last()
        .map(|sent| sent.2.clone())
        .ok_or(ConsumerApplicationError::Internal)
}

#[tokio::test]
async fn without_a_notifier_nothing_is_looked_up() {
    let (service, repository) = setup();
    let unavailable = Notifier {
        unavailable: true,
        ..Notifier::default()
    };

    for notifier in [None, Some(&unavailable as &dyn ConsumerAccountNotifier)] {
        for email in [EMAIL, "ghost@example.test"] {
            assert_eq!(
                service.prepare_reset("loja", email, notifier).await.err(),
                Some(ConsumerApplicationError::Unavailable)
            );
        }
    }
    assert_eq!(repository.state().calls, 0);
    assert_eq!(
        service.prepare_reset("outra", EMAIL, None).await.err(),
        Some(ConsumerApplicationError::NotFound)
    );
}

#[tokio::test]
async fn existing_and_unknown_accounts_get_the_same_public_result() -> TestResult {
    let (service, repository) = setup();
    let notifier = Notifier::default();

    let unknown = service
        .prepare_reset("loja", "ghost@example.test", Some(&notifier))
        .await?;
    assert!(unknown.is_none());
    assert!(repository.state().pending.is_empty());

    let existing = service
        .prepare_reset(" LOJA ", " Ana@Example.test ", Some(&notifier))
        .await?;
    assert!(existing.is_some());
    // Nada é enviado no caminho da resposta.
    assert!(
        notifier
            .sent
            .lock()
            .map_err(|_| ConsumerApplicationError::Internal)?
            .is_empty()
    );
    assert_eq!(
        service
            .prepare_reset("loja", "invalido", Some(&notifier))
            .await
            .err(),
        Some(ConsumerApplicationError::Validation)
    );
    Ok(())
}

#[tokio::test]
async fn token_is_random_hashed_expires_in_one_hour_and_replaces_the_pending_one() -> TestResult {
    let (service, repository) = setup();
    let notifier = Notifier::default();

    let first = delivered_token(&service, &notifier).await?;
    assert_eq!(first.len(), 64);
    assert!(first.bytes().all(|byte| byte.is_ascii_hexdigit()));
    {
        let state = repository.state();
        assert_eq!(state.pending[0].1.len(), 32);
        assert_eq!(state.pending[0].1, credentials::token_hash(&first));
        assert_eq!(state.pending[0].2, NOW + RESET_TOKEN_LIFETIME_SECONDS);
        assert_eq!(RESET_TOKEN_LIFETIME_SECONDS, 3600);
    }
    let sent = notifier
        .sent
        .lock()
        .map(|sent| sent[0].clone())
        .map_err(|_| ConsumerApplicationError::Internal)?;
    assert_eq!((sent.0.as_str(), sent.1.as_str()), (EMAIL, "loja"));

    let second = delivered_token(&service, &notifier).await?;
    assert_ne!(first, second);
    assert_eq!(repository.state().pending.len(), 1);
    assert_eq!(
        service
            .complete_reset("loja", &first, "nova-senha-bem-longa")
            .await,
        Err(ConsumerApplicationError::Unauthenticated)
    );
    Ok(())
}

#[tokio::test]
async fn failed_delivery_removes_the_token_and_debug_is_redacted() -> TestResult {
    let (service, repository) = setup();
    let notifier = Notifier {
        failing: true,
        ..Notifier::default()
    };

    let pending = delivery(&service, &notifier).await?;
    let printed = format!("{pending:?}");
    assert_eq!(printed, "ResetDelivery([REDACTED])");
    assert_eq!(
        service.deliver_reset(pending, &notifier).await,
        Err(ConsumerApplicationError::Unavailable)
    );
    assert!(repository.state().pending.is_empty());
    Ok(())
}

#[tokio::test]
async fn confirmation_validates_the_password_and_accepts_a_token_only_once() -> TestResult {
    let (service, repository) = setup();
    let notifier = Notifier::default();
    let token = delivered_token(&service, &notifier).await?;

    assert_eq!(
        service.complete_reset("loja", &token, "curta").await,
        Err(ConsumerApplicationError::Validation)
    );
    for invalid in ["", "abc", &"0".repeat(64)] {
        assert_eq!(
            service
                .complete_reset("loja", invalid, "nova-senha-bem-longa")
                .await,
            Err(ConsumerApplicationError::Unauthenticated)
        );
    }
    assert_eq!(
        service
            .complete_reset("outra", &token, "nova-senha-bem-longa")
            .await,
        Err(ConsumerApplicationError::NotFound)
    );

    service
        .complete_reset("loja", &token, "nova-senha-bem-longa")
        .await?;
    let hash = repository.state().completed_with[0].clone();
    assert!(credentials::verify_password("nova-senha-bem-longa", &hash));
    assert_eq!(
        service
            .complete_reset("loja", &token, "nova-senha-bem-longa")
            .await,
        Err(ConsumerApplicationError::Unauthenticated)
    );

    let expired = delivered_token(&service, &notifier).await?;
    repository.state().pending[0].2 = NOW;
    assert_eq!(
        service
            .complete_reset("loja", &expired, "nova-senha-bem-longa")
            .await,
        Err(ConsumerApplicationError::Unauthenticated)
    );
    Ok(())
}
