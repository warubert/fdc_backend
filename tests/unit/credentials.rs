use super::{
    MAX_PASSWORD_BYTES, MIN_PASSWORD_BYTES, dummy_password_hash, hash_password, random_token_hex,
    token_hash, validate_password, verify_password,
};

#[test]
fn password_hash_is_argon2id_and_verifies_only_the_same_password()
-> Result<(), super::CredentialError> {
    let hash = hash_password("uma-senha-bem-longa")?;

    assert!(hash.starts_with("$argon2id$"));
    assert!(verify_password("uma-senha-bem-longa", &hash));
    assert!(!verify_password("outra-senha-bem-longa", &hash));
    assert!(!verify_password("uma-senha-bem-longa", "nao-e-um-hash"));
    Ok(())
}

#[test]
fn password_policy_bounds_the_length_in_bytes() {
    assert!(validate_password(&"a".repeat(MIN_PASSWORD_BYTES - 1)).is_err());
    assert!(validate_password(&"a".repeat(MIN_PASSWORD_BYTES)).is_ok());
    assert!(validate_password(&"a".repeat(MAX_PASSWORD_BYTES)).is_ok());
    assert!(validate_password(&"a".repeat(MAX_PASSWORD_BYTES + 1)).is_err());
    assert_eq!((MIN_PASSWORD_BYTES, MAX_PASSWORD_BYTES), (12, 1024));
}

#[test]
fn dummy_hash_is_a_valid_argon2id_hash_that_matches_no_user_password()
-> Result<(), super::CredentialError> {
    let dummy = dummy_password_hash()?;

    assert!(dummy.starts_with("$argon2id$"));
    assert!(argon2::PasswordHash::new(dummy).is_ok());
    assert!(!verify_password("uma-senha-bem-longa", dummy));
    Ok(())
}

#[test]
fn random_tokens_are_64_hexadecimal_characters_and_differ() -> Result<(), super::CredentialError> {
    let first = random_token_hex()?;
    let second = random_token_hex()?;

    assert_eq!(first.len(), 64);
    assert!(first.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_ne!(first, second);
    Ok(())
}

#[test]
fn token_hash_is_a_deterministic_sha256_digest() {
    assert_eq!(token_hash("token").len(), 32);
    assert_eq!(token_hash("token"), token_hash("token"));
    assert_ne!(token_hash("token"), token_hash("Token"));
}
