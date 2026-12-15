//! Renovação de sessão administrativa por refresh token opaco e rotativo (ADR-014).
//!
//! O refresh token é aleatório, de uso único e persistido somente como hash SHA-256. Cada
//! renovação o substitui; apresentar um token já substituído indica vazamento e revoga a
//! sessão inteira. A renovação nunca estende a validade absoluta da sessão.

use super::{
    SessionId, UserId,
    application::{
        IdentityError, IdentityService, RepositoryError, SESSION_LIFETIME_SECONDS, unix_timestamp,
    },
};
use async_trait::async_trait;
use rand::{TryRng, rngs::SysRng};
use sha2::{Digest, Sha256};
use std::{fmt, sync::Arc};
use uuid::Uuid;

const REFRESH_TOKEN_BYTES: usize = 32;

/// Resultado da tentativa de trocar um refresh token por outro.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RefreshRotation {
    /// O token era o vigente de uma sessão ativa e foi substituído.
    Rotated {
        session_id: SessionId,
        user_id: UserId,
        session_expires_at_unix: i64,
    },
    /// O token já tinha sido substituído; a sessão foi revogada.
    Reused,
    /// Token desconhecido ou sessão encerrada/expirada.
    Rejected,
}

#[async_trait]
pub trait SessionRefreshRepository: Send + Sync {
    /// Cria a sessão e seu primeiro refresh token na mesma transação: ou os dois existem,
    /// ou nenhum.
    async fn create_session_with_refresh_token(
        &self,
        session_id: SessionId,
        user_id: UserId,
        session_expires_at_unix: i64,
        token_hash: &[u8],
    ) -> Result<(), RepositoryError>;
    /// Troca atomicamente o token apresentado pelo substituto, ou revoga a sessão em caso de
    /// reuso.
    async fn rotate_refresh_token(
        &self,
        presented_hash: &[u8],
        replacement_hash: &[u8],
    ) -> Result<RefreshRotation, RepositoryError>;
    /// Revoga a sessão dona do token; `false` quando o token é desconhecido ou a sessão já
    /// estava encerrada.
    async fn revoke_session_by_refresh_token(
        &self,
        token_hash: &[u8],
    ) -> Result<bool, RepositoryError>;
}

/// Refresh token em claro: só existe na resposta que define o cookie.
pub struct RefreshToken(String);

impl RefreshToken {
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for RefreshToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[REDACTED]")
    }
}

#[derive(Debug)]
pub struct RenewableSession {
    pub access_token: String,
    pub access_expires_at_unix: i64,
    pub refresh_token: RefreshToken,
    pub session_expires_at_unix: i64,
    /// Segundos até a validade absoluta da sessão, no momento da emissão (`Max-Age` do cookie).
    pub session_remaining_seconds: i64,
}

impl RenewableSession {
    fn new(
        access_token: String,
        access_expires_at_unix: i64,
        refresh_token: RefreshToken,
        session_expires_at_unix: i64,
    ) -> Result<Self, IdentityError> {
        let session_remaining_seconds = session_expires_at_unix
            .saturating_sub(unix_timestamp()?)
            .max(0);
        Ok(Self {
            access_token,
            access_expires_at_unix,
            refresh_token,
            session_expires_at_unix,
            session_remaining_seconds,
        })
    }
}

#[derive(Clone)]
pub struct SessionRefreshService {
    identity: IdentityService,
    repository: Arc<dyn SessionRefreshRepository>,
}

impl SessionRefreshService {
    pub fn new(identity: IdentityService, repository: Arc<dyn SessionRefreshRepository>) -> Self {
        Self {
            identity,
            repository,
        }
    }

    /// Autentica e cria, atomicamente, a sessão e seu primeiro refresh token.
    pub async fn login(
        &self,
        email: &str,
        password: &str,
    ) -> Result<RenewableSession, IdentityError> {
        let user_id = self.identity.verify_credentials(email, password).await?;
        let session_expires_at_unix = unix_timestamp()?
            .checked_add(SESSION_LIFETIME_SECONDS)
            .ok_or(IdentityError::Internal)?;
        let session_id = SessionId(Uuid::new_v4());
        let (access_token, access_expires_at_unix) =
            self.identity
                .issue_access_token(session_id, user_id, session_expires_at_unix)?;
        let (refresh_token, token_hash) = new_refresh_token()?;
        self.repository
            .create_session_with_refresh_token(
                session_id,
                user_id,
                session_expires_at_unix,
                &token_hash,
            )
            .await
            .map_err(|_| IdentityError::Internal)?;
        RenewableSession::new(
            access_token,
            access_expires_at_unix,
            refresh_token,
            session_expires_at_unix,
        )
    }

    /// Troca o refresh token por um novo e emite um JWT de acesso para a mesma sessão.
    pub async fn refresh(&self, presented: &str) -> Result<RenewableSession, IdentityError> {
        let presented_hash = hash_presented_token(presented)?;
        let (refresh_token, replacement_hash) = new_refresh_token()?;
        let rotation = self
            .repository
            .rotate_refresh_token(&presented_hash, &replacement_hash)
            .await
            .map_err(|_| IdentityError::Internal)?;
        let RefreshRotation::Rotated {
            session_id,
            user_id,
            session_expires_at_unix,
        } = rotation
        else {
            return Err(IdentityError::Unauthenticated);
        };
        let (access_token, access_expires_at_unix) =
            self.identity
                .issue_access_token(session_id, user_id, session_expires_at_unix)?;
        RenewableSession::new(
            access_token,
            access_expires_at_unix,
            refresh_token,
            session_expires_at_unix,
        )
    }

    /// Encerra a sessão identificada pelo refresh token (logout sem JWT de acesso válido).
    pub async fn revoke(&self, presented: &str) -> Result<(), IdentityError> {
        let token_hash = hash_presented_token(presented)?;
        let revoked = self
            .repository
            .revoke_session_by_refresh_token(&token_hash)
            .await
            .map_err(|_| IdentityError::Internal)?;
        if revoked {
            Ok(())
        } else {
            Err(IdentityError::Unauthenticated)
        }
    }
}

fn new_refresh_token() -> Result<(RefreshToken, Vec<u8>), IdentityError> {
    let mut bytes = [0_u8; REFRESH_TOKEN_BYTES];
    SysRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| IdentityError::Internal)?;
    let token = hex::encode(bytes);
    let hash = Sha256::digest(token.as_bytes()).to_vec();
    Ok((RefreshToken(token), hash))
}

fn hash_presented_token(token: &str) -> Result<Vec<u8>, IdentityError> {
    if token.len() != REFRESH_TOKEN_BYTES * 2 || !token.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(IdentityError::Unauthenticated);
    }
    Ok(Sha256::digest(token.to_ascii_lowercase().as_bytes()).to_vec())
}

#[cfg(test)]
#[path = "../../tests/unit/identity/session_refresh.rs"]
mod tests;
