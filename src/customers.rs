use crate::identity::TenantId;
use thiserror::Error;
use uuid::Uuid;

pub mod application;
pub mod infrastructure;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct CustomerId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct CustomerContactId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct CustomerAddressId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CustomerStatus {
    Active,
    Anonymized,
}

impl CustomerStatus {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Anonymized => "anonymized",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContactKind {
    Email,
    Phone,
}

impl ContactKind {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Email => "email",
            Self::Phone => "phone",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Customer {
    id: CustomerId,
    tenant_id: TenantId,
    name: String,
    status: CustomerStatus,
}

impl Customer {
    pub fn new(id: CustomerId, tenant_id: TenantId, name: &str) -> Result<Self, CustomerError> {
        Ok(Self {
            id,
            tenant_id,
            name: required_text(name, 160)?,
            status: CustomerStatus::Active,
        })
    }

    pub fn id(&self) -> CustomerId {
        self.id
    }

    pub fn tenant_id(&self) -> TenantId {
        self.tenant_id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn status(&self) -> CustomerStatus {
        self.status
    }

    pub fn rename(&mut self, name: &str) -> Result<(), CustomerError> {
        self.name = required_text(name, 160)?;
        Ok(())
    }

    pub fn anonymize(&mut self) {
        self.name = "Cliente anonimizado".to_owned();
        self.status = CustomerStatus::Anonymized;
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CustomerContact {
    pub id: CustomerContactId,
    pub kind: ContactKind,
    pub value: String,
    pub is_primary: bool,
}

impl CustomerContact {
    pub fn new(
        id: CustomerContactId,
        kind: ContactKind,
        value: &str,
        is_primary: bool,
    ) -> Result<Self, CustomerError> {
        let value = required_text(
            value,
            match kind {
                ContactKind::Email => 254,
                ContactKind::Phone => 50,
            },
        )?;
        let value = match kind {
            ContactKind::Email => normalize_email(&value)?,
            ContactKind::Phone => value,
        };
        Ok(Self {
            id,
            kind,
            value,
            is_primary,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CustomerAddress {
    pub id: CustomerAddressId,
    pub label: String,
    pub street: String,
    pub complement: Option<String>,
    pub city: String,
    pub region: String,
    pub postal_code: String,
    pub country_code: String,
}

impl CustomerAddress {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: CustomerAddressId,
        label: &str,
        street: &str,
        complement: Option<&str>,
        city: &str,
        region: &str,
        postal_code: &str,
        country_code: &str,
    ) -> Result<Self, CustomerError> {
        let country_code = required_text(country_code, 2)?.to_ascii_uppercase();
        if country_code.len() != 2 || !country_code.bytes().all(|byte| byte.is_ascii_uppercase()) {
            return Err(CustomerError::Validation);
        }
        Ok(Self {
            id,
            label: required_text(label, 40)?,
            street: required_text(street, 200)?,
            complement: optional_text(complement, 200)?,
            city: required_text(city, 120)?,
            region: required_text(region, 120)?,
            postal_code: required_text(postal_code, 16)?,
            country_code,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum CustomerError {
    #[error("customer input is invalid")]
    Validation,
}

fn required_text(value: &str, max_length: usize) -> Result<String, CustomerError> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > max_length {
        return Err(CustomerError::Validation);
    }
    Ok(value.to_owned())
}

fn optional_text(value: Option<&str>, max_length: usize) -> Result<Option<String>, CustomerError> {
    value
        .map(|value| required_text(value, max_length))
        .transpose()
}

fn normalize_email(value: &str) -> Result<String, CustomerError> {
    let value = value.trim().to_ascii_lowercase();
    let Some((local, domain)) = value.split_once('@') else {
        return Err(CustomerError::Validation);
    };
    if local.is_empty()
        || domain.is_empty()
        || domain.starts_with('.')
        || domain.ends_with('.')
        || domain.contains('@')
    {
        return Err(CustomerError::Validation);
    }
    Ok(value)
}

#[cfg(test)]
#[path = "../tests/unit/customers.rs"]
mod tests;
