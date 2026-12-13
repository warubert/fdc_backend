use crate::{
    customers::{
        ContactKind, Customer, CustomerAddress, CustomerAddressId, CustomerContact,
        CustomerContactId, CustomerError, CustomerId, CustomerStatus,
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
