use super::TokenCipher;
use crate::{identity::TenantId, shipping::carrier_service::CarrierToken};
use uuid::Uuid;

fn cipher(key: &str) -> TokenCipher {
    TokenCipher::from_hex(key).unwrap_or_else(|| panic!("valid key"))
}

#[test]
fn a_token_is_only_readable_with_the_key_and_for_the_store_it_belongs_to() {
    let tenant = TenantId(Uuid::new_v4());
    let token = CarrierToken::new("store-token".to_owned());
    let key = "0a".repeat(32);
    let sealed = cipher(&key)
        .seal(tenant, &token)
        .unwrap_or_else(|error| panic!("seal: {error}"));
    assert!(
        !sealed
            .ciphertext
            .windows(11)
            .any(|window| window == b"store-token")
    );
    assert_eq!(cipher(&key).open(tenant, &sealed), Some(token.clone()));
    // Nonce novo a cada gravação.
    let again = cipher(&key)
        .seal(tenant, &token)
        .unwrap_or_else(|error| panic!("seal: {error}"));
    assert_ne!(sealed.nonce, again.nonce);

    assert_eq!(
        cipher(&key).open(TenantId(Uuid::new_v4()), &sealed),
        None,
        "another store"
    );
    assert_eq!(cipher(&"0b".repeat(32)).open(tenant, &sealed), None);
    let mut changed = sealed;
    changed.ciphertext[0] ^= 1;
    assert_eq!(cipher(&key).open(tenant, &changed), None);
}

#[test]
fn the_key_must_have_thirty_two_bytes() {
    for key in ["", "0a", "zz", &"0a".repeat(31), &"0a".repeat(33)] {
        assert!(TokenCipher::from_hex(key).is_none(), "{key}");
    }
}
