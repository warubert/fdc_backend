//! Primitivas de credencial compartilhadas pelas identidades administrativa e do consumidor
//! (ADR-031): os parâmetros de hash e a geração de token ficam num só lugar. Não há tipos de
//! domínio aqui.

use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use rand::{TryRng, rngs::SysRng};
use sha2::{Digest, Sha256};
use std::sync::OnceLock;
use thiserror::Error;

pub const MIN_PASSWORD_BYTES: usize = 12;
pub const MAX_PASSWORD_BYTES: usize = 1024;
/// Bytes aleatórios de um token opaco (256 bits).
const TOKEN_BYTES: usize = 32;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum CredentialError {
    #[error("password does not satisfy the policy")]
    PasswordPolicy,
    #[error("password hashing failed")]
    Hashing,
    #[error("secure randomness is unavailable")]
    Randomness,
}

pub fn validate_password(password: &str) -> Result<(), CredentialError> {
    if password.len() < MIN_PASSWORD_BYTES || password.len() > MAX_PASSWORD_BYTES {
        return Err(CredentialError::PasswordPolicy);
    }
    Ok(())
}

/// Hash Argon2id no formato PHC.
pub fn hash_password(password: &str) -> Result<String, CredentialError> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|hash| hash.to_string())
        .map_err(|_| CredentialError::Hashing)
}

pub fn verify_password(password: &str, password_hash: &str) -> bool {
    PasswordHash::new(password_hash).is_ok_and(|hash| {
        Argon2::default()
            .verify_password(password.as_bytes(), &hash)
            .is_ok()
    })
}

/// Hash de referência verificado quando a conta não existe, para o tempo ficar comparável.
pub fn dummy_password_hash() -> Result<&'static str, CredentialError> {
    static DUMMY_HASH: OnceLock<Option<String>> = OnceLock::new();
    DUMMY_HASH
        .get_or_init(|| hash_password("not-a-real-password").ok())
        .as_deref()
        .ok_or(CredentialError::Hashing)
}

/// Token de 256 bits em 64 caracteres hexadecimais.
pub fn random_token_hex() -> Result<String, CredentialError> {
    let mut bytes = [0_u8; TOKEN_BYTES];
    SysRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| CredentialError::Randomness)?;
    Ok(hex::encode(bytes))
}

/// SHA-256 do token: a única forma persistida.
pub fn token_hash(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

#[cfg(test)]
#[path = "../tests/unit/credentials.rs"]
mod tests;
