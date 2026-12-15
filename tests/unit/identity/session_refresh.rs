use super::{RefreshRotation, SessionRefreshRepository, SessionRefreshService};
use crate::identity::{
    SessionId, User, UserId,
    application::{
        ACCESS_TOKEN_LIFETIME_SECONDS, AuditEventFilter, AuditEventSummary, IdentityError,
        IdentityRepository, IdentityService, IdentitySnapshot, RepositoryError,
        SESSION_LIFETIME_SECONDS, UserRecord, hash_password, unix_timestamp,
    },
};
use crate::identity::{Tenant, TenantId};
use async_trait::async_trait;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};
use uuid::Uuid;

const JWT_SECRET: &[u8] = b"test-jwt-signing-secret-that-is-long-enough";
const PASSWORD: &str = "correct-horse-battery-staple";

struct StoredToken {
    session_id: SessionId,
    used: bool,
}

/// Fake que reproduz a semântica do repositório real: sessões ativas, tokens de refresh
/// guardados por hash, rotação de uso único e revogação da sessão quando há reuso.
#[derive(Default)]
struct FakeStore {
    user: Mutex<Option<UserRecord>>,
    sessions: Mutex<HashMap<SessionId, (UserId, i64)>>,
    revoked: Mutex<HashSet<SessionId>>,
    tokens: Mutex<HashMap<Vec<u8>, StoredToken>>,
    fail_token_storage: bool,
}

fn poisoned<T>(_: T) -> RepositoryError {
    RepositoryError::Storage
}

impl FakeStore {
    fn with_user() -> (Self, UserId) {
        let user_id = UserId(Uuid::new_v4());
        let store = Self {
            user: Mutex::new(Some(UserRecord {
                user: User {
                    id: user_id,
                    email: "admin@example.com".to_owned(),
                },
                password_hash: hash_password(PASSWORD)
                    .unwrap_or_else(|error| panic!("password hash must succeed: {error}")),
            })),
            ..Self::default()
        };
        (store, user_id)
    }

    fn seed_refresh_token(
        &self,
        session_id: SessionId,
        token_hash: &[u8],
    ) -> Result<(), RepositoryError> {
        self.tokens.lock().map_err(poisoned)?.insert(
            token_hash.to_vec(),
            StoredToken {
                session_id,
                used: false,
            },
        );
        Ok(())
    }

    fn is_active(&self, session_id: SessionId) -> Result<bool, RepositoryError> {
        let revoked = self.revoked.lock().map_err(poisoned)?.contains(&session_id);
        let exists = self
            .sessions
            .lock()
            .map_err(poisoned)?
            .contains_key(&session_id);
        Ok(exists && !revoked)
    }
}

#[async_trait]
impl IdentityRepository for FakeStore {
    async fn user_by_email(&self, email: &str) -> Result<Option<UserRecord>, RepositoryError> {
        Ok(self
            .user
            .lock()
            .map_err(poisoned)?
            .as_ref()
            .filter(|record| record.user.email == email)
            .cloned())
    }

    async fn create_session(
        &self,
        session_id: SessionId,
        user_id: UserId,
        expires_at_unix: i64,
    ) -> Result<(), RepositoryError> {
        self.sessions
            .lock()
            .map_err(poisoned)?
            .insert(session_id, (user_id, expires_at_unix));
        Ok(())
    }

    async fn session_is_active(
        &self,
        session_id: SessionId,
        _user_id: UserId,
    ) -> Result<bool, RepositoryError> {
        self.is_active(session_id)
    }

    async fn revoke_session(
        &self,
        session_id: SessionId,
        _user_id: UserId,
    ) -> Result<(), RepositoryError> {
        self.revoked.lock().map_err(poisoned)?.insert(session_id);
        Ok(())
    }

    async fn identity_snapshot(
        &self,
        _session_id: SessionId,
        _user_id: UserId,
    ) -> Result<Option<IdentitySnapshot>, RepositoryError> {
        Ok(None)
    }

    async fn select_tenant(
        &self,
        _session_id: SessionId,
        _user_id: UserId,
        _tenant_id: TenantId,
    ) -> Result<bool, RepositoryError> {
        Ok(false)
    }

    async fn bootstrap_owner(
        &self,
        _user: &User,
        _password_hash: &str,
        _tenant: &Tenant,
    ) -> Result<(), RepositoryError> {
        Ok(())
    }

    async fn list_audit_events(
        &self,
        _tenant_id: TenantId,
        _filter: AuditEventFilter,
    ) -> Result<Vec<AuditEventSummary>, RepositoryError> {
        Ok(Vec::new())
    }
}

#[async_trait]
impl SessionRefreshRepository for FakeStore {
    async fn create_session_with_refresh_token(
        &self,
        session_id: SessionId,
        user_id: UserId,
        session_expires_at_unix: i64,
        token_hash: &[u8],
    ) -> Result<(), RepositoryError> {
        // Atômico como a transação real: em falha, nem a sessão nem o token existem.
        if self.fail_token_storage {
            return Err(RepositoryError::Storage);
        }
        self.sessions
            .lock()
            .map_err(poisoned)?
            .insert(session_id, (user_id, session_expires_at_unix));
        self.seed_refresh_token(session_id, token_hash)
    }

    async fn rotate_refresh_token(
        &self,
        presented_hash: &[u8],
        replacement_hash: &[u8],
    ) -> Result<RefreshRotation, RepositoryError> {
        let mut tokens = self.tokens.lock().map_err(poisoned)?;
        let Some(stored) = tokens.get_mut(presented_hash) else {
            return Ok(RefreshRotation::Rejected);
        };
        let session_id = stored.session_id;
        if stored.used {
            self.revoked.lock().map_err(poisoned)?.insert(session_id);
            return Ok(RefreshRotation::Reused);
        }
        if !self.is_active(session_id)? {
            return Ok(RefreshRotation::Rejected);
        }
        stored.used = true;
        tokens.insert(
            replacement_hash.to_vec(),
            StoredToken {
                session_id,
                used: false,
            },
        );
        let (user_id, session_expires_at_unix) = *self
            .sessions
            .lock()
            .map_err(poisoned)?
            .get(&session_id)
            .ok_or(RepositoryError::Storage)?;
        Ok(RefreshRotation::Rotated {
            session_id,
            user_id,
            session_expires_at_unix,
        })
    }

    async fn revoke_session_by_refresh_token(
        &self,
        token_hash: &[u8],
    ) -> Result<bool, RepositoryError> {
        let session_id = self
            .tokens
            .lock()
            .map_err(poisoned)?
            .get(token_hash)
            .map(|stored| stored.session_id);
        let Some(session_id) = session_id else {
            return Ok(false);
        };
        Ok(self.revoked.lock().map_err(poisoned)?.insert(session_id))
    }
}

fn services(store: FakeStore) -> (Arc<FakeStore>, IdentityService, SessionRefreshService) {
    let store = Arc::new(store);
    let identity = IdentityService::new(store.clone(), JWT_SECRET)
        .unwrap_or_else(|error| panic!("test JWT secret must be valid: {error}"));
    let refresh = SessionRefreshService::new(identity.clone(), store.clone());
    (store, identity, refresh)
}

fn now() -> i64 {
    unix_timestamp().unwrap_or_else(|error| panic!("system time must be valid: {error}"))
}

#[tokio::test]
async fn login_issues_a_short_access_token_and_an_opaque_refresh_token_stored_as_hash() {
    let (store, user_id) = FakeStore::with_user();
    let (store, identity, refresh) = services(store);
    let before = now();

    let session = refresh
        .login("admin@example.com", PASSWORD)
        .await
        .unwrap_or_else(|error| panic!("valid credentials must log in: {error}"));

    let after = now();
    assert!(
        (before + ACCESS_TOKEN_LIFETIME_SECONDS..=after + ACCESS_TOKEN_LIFETIME_SECONDS)
            .contains(&session.access_expires_at_unix)
    );
    assert!(
        (before + SESSION_LIFETIME_SECONDS..=after + SESSION_LIFETIME_SECONDS)
            .contains(&session.session_expires_at_unix)
    );
    assert!(
        (SESSION_LIFETIME_SECONDS - (after - before)..=SESSION_LIFETIME_SECONDS)
            .contains(&session.session_remaining_seconds)
    );
    let token = session.refresh_token.expose();
    assert_eq!(token.len(), 64);
    assert!(token.bytes().all(|byte| byte.is_ascii_hexdigit()));
    let (stores_hash, stores_plaintext) = {
        let tokens = store
            .tokens
            .lock()
            .unwrap_or_else(|error| panic!("lock: {error}"));
        (
            tokens.contains_key(Sha256::digest(token.as_bytes()).as_slice()),
            tokens.contains_key(token.as_bytes()),
        )
    };
    assert!(stores_hash);
    assert!(!stores_plaintext);
    let authenticated = identity
        .authenticate(&session.access_token)
        .await
        .unwrap_or_else(|error| panic!("access token must authenticate: {error}"));
    assert_eq!(authenticated.user_id, user_id);
}

#[tokio::test]
async fn refresh_rotates_the_token_and_keeps_the_same_session() {
    let (store, _) = FakeStore::with_user();
    let (_, identity, refresh) = services(store);
    let first = refresh
        .login("admin@example.com", PASSWORD)
        .await
        .unwrap_or_else(|error| panic!("login: {error}"));
    let original = identity
        .authenticate(&first.access_token)
        .await
        .unwrap_or_else(|error| panic!("authenticate: {error}"));

    let renewed = refresh
        .refresh(first.refresh_token.expose())
        .await
        .unwrap_or_else(|error| panic!("valid refresh token must renew: {error}"));

    assert_ne!(renewed.refresh_token.expose(), first.refresh_token.expose());
    assert_eq!(
        renewed.session_expires_at_unix,
        first.session_expires_at_unix
    );
    let session = identity
        .authenticate(&renewed.access_token)
        .await
        .unwrap_or_else(|error| panic!("renewed access token must authenticate: {error}"));
    assert_eq!(session.session_id, original.session_id);
    assert!(
        refresh
            .refresh(renewed.refresh_token.expose())
            .await
            .is_ok(),
        "the replacement token must be usable once"
    );
}

#[tokio::test]
async fn reusing_a_rotated_refresh_token_revokes_the_session() {
    let (store, _) = FakeStore::with_user();
    let (_, identity, refresh) = services(store);
    let first = refresh
        .login("admin@example.com", PASSWORD)
        .await
        .unwrap_or_else(|error| panic!("login: {error}"));
    let renewed = refresh
        .refresh(first.refresh_token.expose())
        .await
        .unwrap_or_else(|error| panic!("refresh: {error}"));

    assert!(matches!(
        refresh.refresh(first.refresh_token.expose()).await,
        Err(IdentityError::Unauthenticated)
    ));
    assert!(matches!(
        identity.authenticate(&renewed.access_token).await,
        Err(IdentityError::Unauthenticated)
    ));
    assert!(matches!(
        refresh.refresh(renewed.refresh_token.expose()).await,
        Err(IdentityError::Unauthenticated)
    ));
}

#[tokio::test]
async fn malformed_or_unknown_refresh_tokens_are_unauthenticated() {
    let (store, _) = FakeStore::with_user();
    let (_, _, refresh) = services(store);

    for token in [
        "",
        "not-hex",
        &"a".repeat(63),
        &"g".repeat(64),
        &"a".repeat(64),
    ] {
        assert!(
            matches!(
                refresh.refresh(token).await,
                Err(IdentityError::Unauthenticated)
            ),
            "token of length {} must be rejected",
            token.len()
        );
    }
}

#[tokio::test]
async fn refresh_after_logout_is_rejected() {
    let (store, _) = FakeStore::with_user();
    let (_, identity, refresh) = services(store);
    let first = refresh
        .login("admin@example.com", PASSWORD)
        .await
        .unwrap_or_else(|error| panic!("login: {error}"));
    let session = identity
        .authenticate(&first.access_token)
        .await
        .unwrap_or_else(|error| panic!("authenticate: {error}"));
    identity
        .logout(&session)
        .await
        .unwrap_or_else(|error| panic!("logout: {error}"));

    assert!(matches!(
        refresh.refresh(first.refresh_token.expose()).await,
        Err(IdentityError::Unauthenticated)
    ));
}

#[tokio::test]
async fn revoking_by_refresh_token_ends_the_session() {
    let (store, _) = FakeStore::with_user();
    let (_, identity, refresh) = services(store);
    let first = refresh
        .login("admin@example.com", PASSWORD)
        .await
        .unwrap_or_else(|error| panic!("login: {error}"));

    refresh
        .revoke(first.refresh_token.expose())
        .await
        .unwrap_or_else(|error| panic!("known refresh token must revoke: {error}"));

    assert!(matches!(
        identity.authenticate(&first.access_token).await,
        Err(IdentityError::Unauthenticated)
    ));
    assert!(matches!(
        refresh.revoke(&"b".repeat(64)).await,
        Err(IdentityError::Unauthenticated)
    ));
    assert!(matches!(
        refresh.revoke("short").await,
        Err(IdentityError::Unauthenticated)
    ));
}

#[tokio::test]
async fn access_token_never_outlives_the_session() {
    let (store, user_id) = FakeStore::with_user();
    let (store, _, refresh) = services(store);
    let session_id = SessionId(Uuid::new_v4());
    let session_expires_at = now() + 60;
    store
        .sessions
        .lock()
        .unwrap_or_else(|error| panic!("lock: {error}"))
        .insert(session_id, (user_id, session_expires_at));
    let token = "c".repeat(64);
    store
        .seed_refresh_token(session_id, Sha256::digest(token.as_bytes()).as_slice())
        .unwrap_or_else(|error| panic!("store token: {error}"));

    let renewed = refresh
        .refresh(&token)
        .await
        .unwrap_or_else(|error| panic!("refresh: {error}"));

    assert_eq!(renewed.access_expires_at_unix, session_expires_at);
    assert!((1..=60).contains(&renewed.session_remaining_seconds));
}

#[tokio::test]
async fn login_fails_closed_without_leaving_a_session_when_the_refresh_token_cannot_be_stored() {
    let (store, _) = FakeStore::with_user();
    let store = FakeStore {
        fail_token_storage: true,
        ..store
    };
    let (store, _, refresh) = services(store);

    assert!(matches!(
        refresh.login("admin@example.com", PASSWORD).await,
        Err(IdentityError::Internal)
    ));
    let sessions = store
        .sessions
        .lock()
        .unwrap_or_else(|error| panic!("lock: {error}"))
        .len();
    let tokens = store
        .tokens
        .lock()
        .unwrap_or_else(|error| panic!("lock: {error}"))
        .len();
    assert_eq!((sessions, tokens), (0, 0));
}

#[tokio::test]
async fn login_rejects_invalid_credentials_without_creating_a_session() {
    let (store, _) = FakeStore::with_user();
    let (store, _, refresh) = services(store);

    for (email, password) in [
        ("admin@example.com", "wrong-password"),
        ("missing@example.com", PASSWORD),
        ("admin@example.com", ""),
    ] {
        assert!(matches!(
            refresh.login(email, password).await,
            Err(IdentityError::Unauthenticated)
        ));
    }
    assert!(
        store
            .sessions
            .lock()
            .unwrap_or_else(|error| panic!("lock: {error}"))
            .is_empty()
    );
}
