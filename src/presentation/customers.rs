use crate::{
    application::ApplicationError,
    bootstrap::AppState,
    customers::{
        ContactKind, CustomerAddress, CustomerContact, CustomerId, CustomerStatus,
        application::{
            CustomerDetails, CustomerSummary, CustomersApplicationError,
            CustomersApplicationError as CustomerError, NewAddress, NewContact,
        },
    },
    presentation::{api_error::ApiError, identity::authenticated_session},
};
use axum::{
    Json, Router,
    extract::{
        Path, Query, State,
        rejection::{JsonRejection, QueryRejection},
    },
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/admin/customers",
            get(list_customers).post(create_customer),
        )
        .route(
            "/api/v1/admin/customers/{customer_id}",
            get(get_customer).put(update_customer),
        )
        .route(
            "/api/v1/admin/customers/{customer_id}/anonymize",
            post(anonymize_customer),
        )
}

#[derive(Deserialize)]
struct CustomerQuery {
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
    query: Option<String>,
    status: Option<CustomerStatusQuery>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum CustomerStatusQuery {
    Active,
    Anonymized,
}

impl From<CustomerStatusQuery> for CustomerStatus {
    fn from(value: CustomerStatusQuery) -> Self {
        match value {
            CustomerStatusQuery::Active => Self::Active,
            CustomerStatusQuery::Anonymized => Self::Anonymized,
        }
    }
}

#[derive(Deserialize)]
struct CustomerRequest {
    name: String,
    #[serde(default)]
    contacts: Vec<CustomerContactRequest>,
    #[serde(default)]
    addresses: Vec<CustomerAddressRequest>,
}

#[derive(Deserialize)]
struct CustomerContactRequest {
    kind: ContactKindRequest,
    value: String,
    #[serde(default)]
    is_primary: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ContactKindRequest {
    Email,
    Phone,
}

impl From<ContactKindRequest> for ContactKind {
    fn from(value: ContactKindRequest) -> Self {
        match value {
            ContactKindRequest::Email => Self::Email,
            ContactKindRequest::Phone => Self::Phone,
        }
    }
}

#[derive(Deserialize)]
struct CustomerAddressRequest {
    label: String,
    street: String,
    complement: Option<String>,
    city: String,
    region: String,
    postal_code: String,
    country_code: String,
    recipient_name: Option<String>,
    number: Option<String>,
    district: Option<String>,
    #[serde(default)]
    is_default: bool,
}

#[derive(Serialize)]
struct CustomerSummaryResponse {
    id: Uuid,
    name: String,
    status: &'static str,
}

#[derive(Serialize)]
struct CustomerDetailsResponse {
    id: Uuid,
    name: String,
    status: &'static str,
    contacts: Vec<CustomerContactResponse>,
    addresses: Vec<CustomerAddressResponse>,
}

#[derive(Serialize)]
struct CustomerContactResponse {
    id: Uuid,
    kind: &'static str,
    value: String,
    is_primary: bool,
}

#[derive(Serialize)]
struct CustomerAddressResponse {
    id: Uuid,
    label: String,
    street: String,
    complement: Option<String>,
    city: String,
    region: String,
    postal_code: String,
    country_code: String,
    recipient_name: Option<String>,
    number: Option<String>,
    district: Option<String>,
    is_default: bool,
}

async fn list_customers(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<CustomerQuery>, QueryRejection>,
) -> Result<Json<Vec<CustomerSummaryResponse>>, ApiError> {
    let Query(query) = query.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let customers = state
        .customers
        .list_customers(
            &actor,
            query.query.as_deref(),
            query.status.map(CustomerStatus::from),
            query.limit,
            query.offset,
        )
        .await
        .map_err(map_customer_error)?;
    Ok(Json(
        customers
            .into_iter()
            .map(customer_summary_response)
            .collect(),
    ))
}

async fn get_customer(
    State(state): State<AppState>,
    Path(customer_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<CustomerDetailsResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let customer = state
        .customers
        .get_customer(&actor, CustomerId(customer_id))
        .await
        .map_err(map_customer_error)?;
    Ok(Json(customer_details_response(customer)))
}

async fn create_customer(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<CustomerRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<CustomerDetailsResponse>), ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let customer = state
        .customers
        .create_customer(
            &actor,
            &payload.name,
            new_contacts(payload.contacts),
            new_addresses(payload.addresses),
        )
        .await
        .map_err(map_customer_error)?;
    Ok((
        StatusCode::CREATED,
        Json(customer_details_response(customer)),
    ))
}

async fn update_customer(
    State(state): State<AppState>,
    Path(customer_id): Path<Uuid>,
    headers: HeaderMap,
    payload: Result<Json<CustomerRequest>, JsonRejection>,
) -> Result<Json<CustomerDetailsResponse>, ApiError> {
    let Json(payload) = payload.map_err(|_| ApplicationError::Validation)?;
    let actor = authenticated_session(&state, &headers).await?;
    let customer = state
        .customers
        .update_customer(
            &actor,
            CustomerId(customer_id),
            &payload.name,
            new_contacts(payload.contacts),
            new_addresses(payload.addresses),
        )
        .await
        .map_err(map_customer_error)?;
    Ok(Json(customer_details_response(customer)))
}

async fn anonymize_customer(
    State(state): State<AppState>,
    Path(customer_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<CustomerDetailsResponse>, ApiError> {
    let actor = authenticated_session(&state, &headers).await?;
    let customer = state
        .customers
        .anonymize_customer(&actor, CustomerId(customer_id))
        .await
        .map_err(map_customer_error)?;
    Ok(Json(customer_details_response(customer)))
}

fn new_contacts(contacts: Vec<CustomerContactRequest>) -> Vec<NewContact> {
    contacts
        .into_iter()
        .map(|contact| NewContact {
            kind: ContactKind::from(contact.kind),
            value: contact.value,
            is_primary: contact.is_primary,
        })
        .collect()
}

fn new_addresses(addresses: Vec<CustomerAddressRequest>) -> Vec<NewAddress> {
    addresses
        .into_iter()
        .map(|address| NewAddress {
            label: address.label,
            street: address.street,
            complement: address.complement,
            city: address.city,
            region: address.region,
            postal_code: address.postal_code,
            country_code: address.country_code,
            recipient_name: address.recipient_name,
            number: address.number,
            district: address.district,
            is_default: address.is_default,
        })
        .collect()
}

fn customer_summary_response(customer: CustomerSummary) -> CustomerSummaryResponse {
    CustomerSummaryResponse {
        id: customer.id.0,
        name: customer.name,
        status: customer.status.key(),
    }
}

fn customer_details_response(customer: CustomerDetails) -> CustomerDetailsResponse {
    CustomerDetailsResponse {
        id: customer.id.0,
        name: customer.name,
        status: customer.status.key(),
        contacts: customer
            .contacts
            .into_iter()
            .map(customer_contact_response)
            .collect(),
        addresses: customer
            .addresses
            .into_iter()
            .map(customer_address_response)
            .collect(),
    }
}

fn customer_contact_response(contact: CustomerContact) -> CustomerContactResponse {
    CustomerContactResponse {
        id: contact.id.0,
        kind: contact.kind.key(),
        value: contact.value,
        is_primary: contact.is_primary,
    }
}

fn customer_address_response(address: CustomerAddress) -> CustomerAddressResponse {
    CustomerAddressResponse {
        id: address.id.0,
        label: address.label,
        street: address.street,
        complement: address.complement,
        city: address.city,
        region: address.region,
        postal_code: address.postal_code,
        country_code: address.country_code,
        recipient_name: address.recipient_name,
        number: address.number,
        district: address.district,
        is_default: address.is_default,
    }
}

fn default_limit() -> u32 {
    25
}

fn map_customer_error(error: CustomersApplicationError) -> ApiError {
    let error = match error {
        CustomerError::Validation => ApplicationError::Validation,
        CustomerError::Unauthenticated => ApplicationError::Unauthenticated,
        CustomerError::Forbidden => ApplicationError::Forbidden,
        CustomerError::NotFound => ApplicationError::NotFound,
        CustomerError::Conflict => ApplicationError::Conflict,
        CustomerError::Storage => ApplicationError::Unavailable,
    };
    error.into()
}
