use crate::{
    customers::{
        ContactKind, Customer, CustomerAddress, CustomerAddressId, CustomerContact,
        CustomerContactId, CustomerError, CustomerId, CustomerStatus, DeliveryAddress,
    },
    identity::TenantId,
};
use uuid::Uuid;

#[test]
fn customer_requires_a_name_and_starts_active() {
    let tenant_id = TenantId(Uuid::new_v4());

    assert_eq!(
        Customer::new(CustomerId(Uuid::new_v4()), tenant_id, "  "),
        Err(CustomerError::Validation)
    );

    let customer = Customer::new(CustomerId(Uuid::new_v4()), tenant_id, " Ada Lovelace ")
        .expect("valid customer name");
    assert_eq!(customer.name(), "Ada Lovelace");
    assert_eq!(customer.status(), CustomerStatus::Active);
}

#[test]
fn email_contacts_are_normalized_and_validated() {
    let contact = CustomerContact::new(
        CustomerContactId(Uuid::new_v4()),
        ContactKind::Email,
        " Ada@Example.Test ",
        true,
    )
    .expect("valid email contact");
    assert_eq!(contact.value, "ada@example.test");
    assert_eq!(
        CustomerContact::new(
            CustomerContactId(Uuid::new_v4()),
            ContactKind::Email,
            "not-an-email",
            false,
        ),
        Err(CustomerError::Validation)
    );
}

#[test]
fn address_country_code_is_normalized_and_validated() {
    let address = CustomerAddress::new(
        CustomerAddressId(Uuid::new_v4()),
        "Home",
        "12 Main Street",
        None,
        "London",
        "London",
        "SW1Y 4LB",
        "gb",
    )
    .expect("valid postal address");
    assert_eq!(address.country_code, "GB");
    assert_eq!(
        CustomerAddress::new(
            CustomerAddressId(Uuid::new_v4()),
            "Home",
            "12 Main Street",
            None,
            "London",
            "London",
            "SW1Y 4LB",
            "U1",
        ),
        Err(CustomerError::Validation)
    );
}

fn delivery() -> DeliveryAddress {
    DeliveryAddress {
        label: "Casa".to_owned(),
        recipient_name: "Ana Souza".to_owned(),
        postal_code: "01310-100".to_owned(),
        street: "Av. Paulista".to_owned(),
        number: "1000".to_owned(),
        complement: None,
        district: "Bela Vista".to_owned(),
        city: "São Paulo".to_owned(),
        state: "sp".to_owned(),
    }
}

fn build(input: DeliveryAddress) -> Result<CustomerAddress, CustomerError> {
    CustomerAddress::delivery(CustomerAddressId(Uuid::new_v4()), input)
}

#[test]
fn delivery_address_is_normalized_and_always_brazilian() -> Result<(), CustomerError> {
    let address = build(delivery())?;

    assert_eq!(address.postal_code, "01310100");
    assert_eq!(address.region, "SP");
    assert_eq!(address.country_code, "BR");
    assert_eq!(address.recipient_name.as_deref(), Some("Ana Souza"));
    assert_eq!(address.number.as_deref(), Some("1000"));
    assert_eq!(address.district.as_deref(), Some("Bela Vista"));
    assert!(!address.is_default);
    assert_eq!(
        build(DeliveryAddress {
            postal_code: "01310100".to_owned(),
            ..delivery()
        })?
        .postal_code,
        "01310100"
    );
    Ok(())
}

#[test]
fn delivery_address_rejects_invalid_postal_codes_and_states() {
    for postal_code in [
        "0131010",
        "013101000",
        "0131010a",
        "0131-0100",
        "01310--100",
        "",
    ] {
        let result = build(DeliveryAddress {
            postal_code: postal_code.to_owned(),
            ..delivery()
        });
        assert_eq!(result, Err(CustomerError::Validation), "{postal_code}");
    }
    for state in ["XX", "S", "SPA", ""] {
        let result = build(DeliveryAddress {
            state: state.to_owned(),
            ..delivery()
        });
        assert_eq!(result, Err(CustomerError::Validation), "{state}");
    }
    for state in [
        "AC", "AL", "AM", "AP", "BA", "CE", "DF", "ES", "GO", "MA", "MG", "MS", "MT", "PA", "PB",
        "PE", "PI", "PR", "RJ", "RN", "RO", "RR", "RS", "SC", "SE", "SP", "TO",
    ] {
        let result = build(DeliveryAddress {
            state: state.to_owned(),
            ..delivery()
        });
        assert!(result.is_ok(), "{state}");
    }
}

#[test]
fn delivery_address_bounds_every_text_field() {
    type Field = fn(&mut DeliveryAddress, String);
    let fields: [(&str, usize, Field); 6] = [
        ("label", 40, |a, v| a.label = v),
        ("recipient_name", 120, |a, v| a.recipient_name = v),
        ("street", 200, |a, v| a.street = v),
        ("number", 20, |a, v| a.number = v),
        ("district", 120, |a, v| a.district = v),
        ("city", 120, |a, v| a.city = v),
    ];
    for (name, limit, set) in fields {
        for (value, accepted) in [
            ("  ".to_owned(), false),
            ("a".repeat(limit), true),
            ("a".repeat(limit + 1), false),
        ] {
            let mut input = delivery();
            set(&mut input, value);
            assert_eq!(build(input).is_ok(), accepted, "{name}");
        }
    }
    let complement = |value: String| {
        build(DeliveryAddress {
            complement: Some(value),
            ..delivery()
        })
        .is_ok()
    };
    assert!(complement("a".repeat(200)));
    assert!(!complement("a".repeat(201)));
}

#[test]
fn merchant_address_keeps_the_delivery_fields_optional() -> Result<(), CustomerError> {
    let address = CustomerAddress::new(
        CustomerAddressId(Uuid::new_v4()),
        "Home",
        "12 Main Street",
        None,
        "London",
        "London",
        "SW1Y 4LB",
        "GB",
    )?;
    assert_eq!(address.recipient_name, None);
    assert_eq!(address.number, None);
    assert_eq!(address.district, None);
    assert!(!address.is_default);

    let extended = address.with_delivery_fields(Some(" Ana "), None, Some("Centro"), true)?;
    assert_eq!(extended.recipient_name.as_deref(), Some("Ana"));
    assert_eq!(extended.district.as_deref(), Some("Centro"));
    assert!(extended.is_default);
    assert_eq!(
        extended.with_delivery_fields(Some(" "), None, None, false),
        Err(CustomerError::Validation)
    );
    Ok(())
}
