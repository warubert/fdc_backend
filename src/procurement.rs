use crate::{
    identity::TenantId,
    materials::{MaterialId, UnitOfMeasure},
};
use rust_decimal::Decimal;
use thiserror::Error;
use uuid::Uuid;

pub mod application;
pub mod infrastructure;

#[cfg(test)]
#[path = "../tests/unit/procurement.rs"]
mod tests;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SupplierId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct PurchaseOrderId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct PurchaseOrderItemId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SupplierStatus {
    Active,
    Inactive,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Supplier {
    id: SupplierId,
    tenant_id: TenantId,
    name: String,
    contact_name: Option<String>,
    email: Option<String>,
    phone: Option<String>,
    notes: Option<String>,
    status: SupplierStatus,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum ProcurementError {
    #[error("procurement input is invalid")]
    Validation,
    #[error("purchase order transition is invalid")]
    InvalidTransition,
    #[error("receipt exceeds the outstanding purchase quantity")]
    QuantityExceeded,
}

impl Supplier {
    pub fn new(
        id: SupplierId,
        tenant_id: TenantId,
        name: &str,
        contact_name: Option<&str>,
        email: Option<&str>,
        phone: Option<&str>,
        notes: Option<&str>,
    ) -> Result<Self, ProcurementError> {
        Ok(Self {
            id,
            tenant_id,
            name: required_text(name, 200)?,
            contact_name: optional_text(contact_name, 200)?,
            email: optional_email(email)?,
            phone: optional_text(phone, 50)?,
            notes: optional_text(notes, 1000)?,
            status: SupplierStatus::Active,
        })
    }

    pub fn id(&self) -> SupplierId {
        self.id
    }

    pub fn tenant_id(&self) -> TenantId {
        self.tenant_id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn contact_name(&self) -> Option<&str> {
        self.contact_name.as_deref()
    }

    pub fn email(&self) -> Option<&str> {
        self.email.as_deref()
    }

    pub fn phone(&self) -> Option<&str> {
        self.phone.as_deref()
    }

    pub fn notes(&self) -> Option<&str> {
        self.notes.as_deref()
    }

    pub fn status(&self) -> SupplierStatus {
        self.status
    }

    pub fn update(
        &mut self,
        name: &str,
        contact_name: Option<&str>,
        email: Option<&str>,
        phone: Option<&str>,
        notes: Option<&str>,
    ) -> Result<(), ProcurementError> {
        let name = required_text(name, 200)?;
        let contact_name = optional_text(contact_name, 200)?;
        let email = optional_email(email)?;
        let phone = optional_text(phone, 50)?;
        let notes = optional_text(notes, 1000)?;

        self.name = name;
        self.contact_name = contact_name;
        self.email = email;
        self.phone = phone;
        self.notes = notes;
        Ok(())
    }

    pub fn set_status(&mut self, status: SupplierStatus) {
        self.status = status;
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PurchaseOrderStatus {
    Draft,
    Approved,
    PartiallyReceived,
    Received,
    Cancelled,
}

impl PurchaseOrderStatus {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Approved => "approved",
            Self::PartiallyReceived => "partially_received",
            Self::Received => "received",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PurchaseOrderItem {
    id: PurchaseOrderItemId,
    material_id: MaterialId,
    ordered_quantity: Decimal,
    received_quantity: Decimal,
    unit: UnitOfMeasure,
    unit_cost: Decimal,
}

impl PurchaseOrderItem {
    pub fn new(
        id: PurchaseOrderItemId,
        material_id: MaterialId,
        ordered_quantity: Decimal,
        unit: UnitOfMeasure,
        unit_cost: Decimal,
    ) -> Result<Self, ProcurementError> {
        if ordered_quantity <= Decimal::ZERO
            || ordered_quantity.normalize().scale() > 6
            || unit_cost < Decimal::ZERO
            || unit_cost.normalize().scale() > 2
        {
            return Err(ProcurementError::Validation);
        }
        Ok(Self {
            id,
            material_id,
            ordered_quantity: ordered_quantity.normalize(),
            received_quantity: Decimal::ZERO,
            unit,
            unit_cost: unit_cost.normalize(),
        })
    }

    pub(crate) fn restore(
        id: PurchaseOrderItemId,
        material_id: MaterialId,
        ordered_quantity: Decimal,
        received_quantity: Decimal,
        unit: UnitOfMeasure,
        unit_cost: Decimal,
    ) -> Result<Self, ProcurementError> {
        let mut item = Self::new(id, material_id, ordered_quantity, unit, unit_cost)?;
        if received_quantity < Decimal::ZERO
            || received_quantity > item.ordered_quantity
            || received_quantity.normalize().scale() > 6
        {
            return Err(ProcurementError::Validation);
        }
        item.received_quantity = received_quantity.normalize();
        Ok(item)
    }

    pub fn id(&self) -> PurchaseOrderItemId {
        self.id
    }

    pub fn material_id(&self) -> MaterialId {
        self.material_id
    }

    pub fn ordered_quantity(&self) -> Decimal {
        self.ordered_quantity
    }

    pub fn received_quantity(&self) -> Decimal {
        self.received_quantity
    }

    pub fn outstanding_quantity(&self) -> Decimal {
        self.ordered_quantity - self.received_quantity
    }

    pub fn unit(&self) -> UnitOfMeasure {
        self.unit
    }

    pub fn unit_cost(&self) -> Decimal {
        self.unit_cost
    }

    fn line_total(&self) -> Result<Decimal, ProcurementError> {
        self.ordered_quantity
            .checked_mul(self.unit_cost)
            .ok_or(ProcurementError::Validation)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PurchaseOrderReceiptLine {
    pub item_id: PurchaseOrderItemId,
    pub quantity: Decimal,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PurchaseOrderAdjustments {
    pub freight: Decimal,
    pub discount: Decimal,
    pub additional_costs: Decimal,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PurchaseOrder {
    id: PurchaseOrderId,
    tenant_id: TenantId,
    supplier_id: SupplierId,
    items: Vec<PurchaseOrderItem>,
    freight: Decimal,
    discount: Decimal,
    additional_costs: Decimal,
    status: PurchaseOrderStatus,
}

impl PurchaseOrder {
    pub fn new(
        id: PurchaseOrderId,
        tenant_id: TenantId,
        supplier_id: SupplierId,
        items: Vec<PurchaseOrderItem>,
        freight: Decimal,
        discount: Decimal,
        additional_costs: Decimal,
    ) -> Result<Self, ProcurementError> {
        if items.is_empty()
            || items.len() > 100
            || !valid_cost(freight)
            || !valid_cost(discount)
            || !valid_cost(additional_costs)
        {
            return Err(ProcurementError::Validation);
        }
        for (index, item) in items.iter().enumerate() {
            if items[..index]
                .iter()
                .any(|existing| existing.id == item.id || existing.material_id == item.material_id)
            {
                return Err(ProcurementError::Validation);
            }
        }

        let subtotal = items.iter().try_fold(Decimal::ZERO, |total, item| {
            total
                .checked_add(item.line_total()?)
                .ok_or(ProcurementError::Validation)
        })?;
        let amount_before_discount = subtotal
            .checked_add(freight)
            .and_then(|amount| amount.checked_add(additional_costs))
            .ok_or(ProcurementError::Validation)?;
        if discount > amount_before_discount {
            return Err(ProcurementError::Validation);
        }

        Ok(Self {
            id,
            tenant_id,
            supplier_id,
            items,
            freight: freight.normalize(),
            discount: discount.normalize(),
            additional_costs: additional_costs.normalize(),
            status: PurchaseOrderStatus::Draft,
        })
    }

    pub(crate) fn restore(
        id: PurchaseOrderId,
        tenant_id: TenantId,
        supplier_id: SupplierId,
        items: Vec<PurchaseOrderItem>,
        adjustments: PurchaseOrderAdjustments,
        status: PurchaseOrderStatus,
    ) -> Result<Self, ProcurementError> {
        let order = Self::new(
            id,
            tenant_id,
            supplier_id,
            items,
            adjustments.freight,
            adjustments.discount,
            adjustments.additional_costs,
        )?;
        let received_items = order
            .items
            .iter()
            .filter(|item| item.received_quantity > Decimal::ZERO)
            .count();
        let all_received = order
            .items
            .iter()
            .all(|item| item.received_quantity == item.ordered_quantity);
        let valid_status = match status {
            PurchaseOrderStatus::Draft | PurchaseOrderStatus::Approved => received_items == 0,
            PurchaseOrderStatus::PartiallyReceived => received_items > 0 && !all_received,
            PurchaseOrderStatus::Received => all_received,
            PurchaseOrderStatus::Cancelled => !all_received,
        };
        if !valid_status {
            return Err(ProcurementError::Validation);
        }
        Ok(Self { status, ..order })
    }

    pub fn id(&self) -> PurchaseOrderId {
        self.id
    }

    pub fn tenant_id(&self) -> TenantId {
        self.tenant_id
    }

    pub fn supplier_id(&self) -> SupplierId {
        self.supplier_id
    }

    pub fn items(&self) -> &[PurchaseOrderItem] {
        &self.items
    }

    pub fn item(&self, item_id: PurchaseOrderItemId) -> Option<&PurchaseOrderItem> {
        self.items.iter().find(|item| item.id == item_id)
    }

    pub fn status(&self) -> PurchaseOrderStatus {
        self.status
    }

    pub fn freight(&self) -> Decimal {
        self.freight
    }

    pub fn discount(&self) -> Decimal {
        self.discount
    }

    pub fn additional_costs(&self) -> Decimal {
        self.additional_costs
    }

    pub fn subtotal(&self) -> Result<Decimal, ProcurementError> {
        self.items.iter().try_fold(Decimal::ZERO, |total, item| {
            total
                .checked_add(item.line_total()?)
                .ok_or(ProcurementError::Validation)
        })
    }

    pub fn total(&self) -> Result<Decimal, ProcurementError> {
        self.subtotal()?
            .checked_add(self.freight)
            .and_then(|amount| amount.checked_add(self.additional_costs))
            .and_then(|amount| amount.checked_sub(self.discount))
            .ok_or(ProcurementError::Validation)
    }

    /// Custo de aquisição de uma quantidade recebida da linha, com frete, outros custos e
    /// desconto rateados proporcionalmente ao valor da linha (ADR-018):
    /// `round2(quantidade × custo_unitário × total / subtotal)`, metade para o par.
    /// Subtotal zero resulta em custo zero.
    pub fn receipt_line_value(
        &self,
        item_id: PurchaseOrderItemId,
        quantity: Decimal,
    ) -> Result<Decimal, ProcurementError> {
        let item = self.item(item_id).ok_or(ProcurementError::Validation)?;
        let subtotal = self.subtotal()?;
        if subtotal.is_zero() {
            return Ok(Decimal::ZERO);
        }
        quantity
            .checked_mul(item.unit_cost)
            .and_then(|line_value| line_value.checked_mul(self.total().ok()?))
            .and_then(|amount| amount.checked_div(subtotal))
            .map(|value| {
                value.round_dp_with_strategy(2, rust_decimal::RoundingStrategy::MidpointNearestEven)
            })
            .ok_or(ProcurementError::Validation)
    }

    pub fn approve(&mut self) -> Result<(), ProcurementError> {
        if self.status != PurchaseOrderStatus::Draft {
            return Err(ProcurementError::InvalidTransition);
        }
        self.status = PurchaseOrderStatus::Approved;
        Ok(())
    }

    pub fn receive(
        &mut self,
        receipt_lines: &[PurchaseOrderReceiptLine],
    ) -> Result<(), ProcurementError> {
        if !matches!(
            self.status,
            PurchaseOrderStatus::Approved | PurchaseOrderStatus::PartiallyReceived
        ) || receipt_lines.is_empty()
        {
            return Err(ProcurementError::InvalidTransition);
        }

        for (index, receipt_line) in receipt_lines.iter().enumerate() {
            if receipt_lines[..index]
                .iter()
                .any(|existing| existing.item_id == receipt_line.item_id)
            {
                return Err(ProcurementError::Validation);
            }
            if receipt_line.quantity <= Decimal::ZERO
                || receipt_line.quantity.normalize().scale() > 6
            {
                return Err(ProcurementError::Validation);
            }
            let item = self
                .item(receipt_line.item_id)
                .ok_or(ProcurementError::Validation)?;
            if receipt_line.quantity > item.outstanding_quantity() {
                return Err(ProcurementError::QuantityExceeded);
            }
        }

        for receipt_line in receipt_lines {
            if let Some(item) = self
                .items
                .iter_mut()
                .find(|item| item.id == receipt_line.item_id)
            {
                item.received_quantity += receipt_line.quantity.normalize();
            }
        }
        self.status = if self
            .items
            .iter()
            .all(|item| item.received_quantity == item.ordered_quantity)
        {
            PurchaseOrderStatus::Received
        } else {
            PurchaseOrderStatus::PartiallyReceived
        };
        Ok(())
    }

    pub fn cancel(&mut self) -> Result<(), ProcurementError> {
        if !matches!(
            self.status,
            PurchaseOrderStatus::Draft
                | PurchaseOrderStatus::Approved
                | PurchaseOrderStatus::PartiallyReceived
        ) {
            return Err(ProcurementError::InvalidTransition);
        }
        self.status = PurchaseOrderStatus::Cancelled;
        Ok(())
    }
}

fn valid_cost(value: Decimal) -> bool {
    value >= Decimal::ZERO && value.normalize().scale() <= 2
}

fn required_text(value: &str, max_length: usize) -> Result<String, ProcurementError> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > max_length {
        return Err(ProcurementError::Validation);
    }
    Ok(value.to_owned())
}

fn optional_text(
    value: Option<&str>,
    max_length: usize,
) -> Result<Option<String>, ProcurementError> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| {
            if value.chars().count() > max_length {
                Err(ProcurementError::Validation)
            } else {
                Ok(value.to_owned())
            }
        })
        .transpose()
}

fn optional_email(value: Option<&str>) -> Result<Option<String>, ProcurementError> {
    let value = optional_text(value, 254)?;
    if value.as_ref().is_some_and(|email| {
        email.split_once('@').is_none_or(|(local, domain)| {
            local.is_empty()
                || domain.is_empty()
                || domain.contains('@')
                || email.chars().any(char::is_whitespace)
        })
    }) {
        return Err(ProcurementError::Validation);
    }
    Ok(value)
}
