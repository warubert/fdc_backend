use crate::{
    identity::TenantId,
    materials::{MaterialId, UnitOfMeasure},
    procurement::{
        ProcurementError, PurchaseOrder, PurchaseOrderId, PurchaseOrderItem, PurchaseOrderItemId,
        PurchaseOrderReceiptLine, PurchaseOrderStatus, Supplier, SupplierId,
    },
};
use rust_decimal::Decimal;
use uuid::Uuid;

fn draft_order() -> (PurchaseOrder, PurchaseOrderItemId) {
    let item_id = PurchaseOrderItemId(Uuid::new_v4());
    let item = PurchaseOrderItem::new(
        item_id,
        MaterialId(Uuid::new_v4()),
        Decimal::new(10, 0),
        UnitOfMeasure::Unit,
        Decimal::new(1250, 2),
    )
    .expect("valid purchase order item");
    let order = PurchaseOrder::new(
        PurchaseOrderId(Uuid::new_v4()),
        TenantId(Uuid::new_v4()),
        SupplierId(Uuid::new_v4()),
        vec![item],
        Decimal::ZERO,
        Decimal::ZERO,
        Decimal::ZERO,
    )
    .expect("valid purchase order");
    (order, item_id)
}

#[test]
fn purchase_order_supports_partial_receipt_then_completion() {
    let (mut order, item_id) = draft_order();

    order.approve().expect("draft order can be approved");
    order
        .receive(&[PurchaseOrderReceiptLine {
            item_id,
            quantity: Decimal::new(4, 0),
        }])
        .expect("approved order can be partially received");

    assert_eq!(order.status(), PurchaseOrderStatus::PartiallyReceived);
    assert_eq!(
        order.item(item_id).map(|item| item.received_quantity()),
        Some(Decimal::new(4, 0))
    );

    order
        .receive(&[PurchaseOrderReceiptLine {
            item_id,
            quantity: Decimal::new(6, 0),
        }])
        .expect("remaining quantity can be received");

    assert_eq!(order.status(), PurchaseOrderStatus::Received);
    assert_eq!(
        order.item(item_id).map(|item| item.outstanding_quantity()),
        Some(Decimal::ZERO)
    );
}

#[test]
fn cancelling_partial_order_preserves_receipt_and_rejects_more_receipts() {
    let (mut order, item_id) = draft_order();
    order.approve().expect("draft order can be approved");
    order
        .receive(&[PurchaseOrderReceiptLine {
            item_id,
            quantity: Decimal::new(4, 0),
        }])
        .expect("approved order can be partially received");

    order.cancel().expect("open quantities can be cancelled");

    assert_eq!(order.status(), PurchaseOrderStatus::Cancelled);
    assert_eq!(
        order.item(item_id).map(|item| item.received_quantity()),
        Some(Decimal::new(4, 0))
    );
    assert!(
        order
            .receive(&[PurchaseOrderReceiptLine {
                item_id,
                quantity: Decimal::ONE,
            }])
            .is_err()
    );
}

#[test]
fn receipt_rejects_zero_and_over_receipt_quantities_without_mutating_order() {
    let (mut order, item_id) = draft_order();
    order.approve().expect("draft order can be approved");

    for quantity in [Decimal::ZERO, Decimal::new(11, 0)] {
        assert!(
            order
                .receive(&[PurchaseOrderReceiptLine { item_id, quantity }])
                .is_err()
        );
        assert_eq!(order.status(), PurchaseOrderStatus::Approved);
        assert_eq!(
            order.item(item_id).map(|item| item.received_quantity()),
            Some(Decimal::ZERO)
        );
    }
}

#[test]
fn order_totals_preserve_exact_fractional_cents_without_rounding() {
    let item = PurchaseOrderItem::new(
        PurchaseOrderItemId(Uuid::new_v4()),
        MaterialId(Uuid::new_v4()),
        Decimal::new(1, 1),
        UnitOfMeasure::Meter,
        Decimal::new(1235, 2),
    )
    .expect("valid fractional purchase order item");
    let order = PurchaseOrder::new(
        PurchaseOrderId(Uuid::new_v4()),
        TenantId(Uuid::new_v4()),
        SupplierId(Uuid::new_v4()),
        vec![item],
        Decimal::ZERO,
        Decimal::ZERO,
        Decimal::ZERO,
    )
    .expect("valid fractional purchase order");

    assert_eq!(
        order.subtotal().expect("subtotal is representable"),
        Decimal::new(1235, 3)
    );
    assert_eq!(
        order.total().expect("total is representable"),
        Decimal::new(1235, 3)
    );
}

#[test]
fn supplier_contact_fields_are_trimmed_and_invalid_email_is_rejected() {
    let supplier = Supplier::new(
        SupplierId(Uuid::new_v4()),
        TenantId(Uuid::new_v4()),
        "  Supplier name ",
        Some(" Buyer "),
        Some(" buyer@example.test "),
        None,
        Some("  Prefer email "),
    )
    .expect("valid supplier contact");
    assert_eq!(supplier.name(), "Supplier name");
    assert_eq!(supplier.contact_name(), Some("Buyer"));
    assert_eq!(supplier.email(), Some("buyer@example.test"));
    assert_eq!(supplier.notes(), Some("Prefer email"));

    assert!(
        Supplier::new(
            SupplierId(Uuid::new_v4()),
            TenantId(Uuid::new_v4()),
            "Supplier",
            None,
            Some("not-an-email"),
            None,
            None,
        )
        .is_err()
    );
}

#[test]
fn invalid_supplier_update_does_not_partially_mutate_contact_data() {
    let mut supplier = Supplier::new(
        SupplierId(Uuid::new_v4()),
        TenantId(Uuid::new_v4()),
        "Original",
        Some("Original contact"),
        Some("original@example.test"),
        None,
        None,
    )
    .expect("valid supplier");

    assert!(
        supplier
            .update(
                "Changed",
                Some("Changed contact"),
                Some("invalid"),
                None,
                None,
            )
            .is_err()
    );

    assert_eq!(supplier.name(), "Original");
    assert_eq!(supplier.contact_name(), Some("Original contact"));
    assert_eq!(supplier.email(), Some("original@example.test"));
}

fn order_with(
    lines: &[(UnitOfMeasure, &str, &str)],
    freight: &str,
    discount: &str,
    additional_costs: &str,
) -> (PurchaseOrder, Vec<PurchaseOrderItemId>) {
    let decimal = |value: &str| {
        value
            .parse::<Decimal>()
            .unwrap_or_else(|error| panic!("valid decimal {value}: {error}"))
    };
    let mut ids = Vec::new();
    let items = lines
        .iter()
        .map(|(unit, quantity, unit_cost)| {
            let id = PurchaseOrderItemId(Uuid::new_v4());
            ids.push(id);
            PurchaseOrderItem::new(
                id,
                MaterialId(Uuid::new_v4()),
                decimal(quantity),
                *unit,
                decimal(unit_cost),
            )
            .unwrap_or_else(|error| panic!("valid purchase order item: {error}"))
        })
        .collect();
    let order = PurchaseOrder::new(
        PurchaseOrderId(Uuid::new_v4()),
        TenantId(Uuid::new_v4()),
        SupplierId(Uuid::new_v4()),
        items,
        decimal(freight),
        decimal(discount),
        decimal(additional_costs),
    )
    .unwrap_or_else(|error| panic!("valid purchase order: {error}"));
    (order, ids)
}

fn value(order: &PurchaseOrder, item_id: PurchaseOrderItemId, quantity: &str) -> Decimal {
    order
        .receipt_line_value(
            item_id,
            quantity
                .parse()
                .unwrap_or_else(|error| panic!("valid quantity {quantity}: {error}")),
        )
        .unwrap_or_else(|error| panic!("receipt line value should be computed: {error}"))
}

#[test]
fn receipt_line_value_distributes_freight_discount_and_costs_by_line_value() {
    // subtotal 250,00; total 250 + 25 + 0 − 50 = 225,00; fator 0,9.
    let (order, ids) = order_with(
        &[
            (UnitOfMeasure::Meter, "10", "20.00"),
            (UnitOfMeasure::Unit, "5", "10.00"),
        ],
        "25.00",
        "50.00",
        "0.00",
    );
    assert_eq!(value(&order, ids[0], "10"), Decimal::new(18000, 2));
    assert_eq!(value(&order, ids[1], "3"), Decimal::new(2700, 2));

    // subtotal 125,00; total 125 + 2 + 3 = 130,00.
    let (order, ids) = order_with(
        &[(UnitOfMeasure::Unit, "10", "12.50")],
        "2.00",
        "0.00",
        "3.00",
    );
    assert_eq!(value(&order, ids[0], "4"), Decimal::new(5200, 2));
}

#[test]
fn receipt_line_value_rounds_half_to_even_in_cents() {
    // subtotal 0,50; total 0,49; 1 × 0,25 × 0,49 / 0,50 = 0,245 → 0,24.
    let (order, ids) = order_with(
        &[(UnitOfMeasure::Unit, "2", "0.25")],
        "0.00",
        "0.01",
        "0.00",
    );
    assert_eq!(value(&order, ids[0], "1"), Decimal::new(24, 2));
    // total 0,51 → 0,255 → 0,26.
    let (order, ids) = order_with(
        &[(UnitOfMeasure::Unit, "2", "0.25")],
        "0.01",
        "0.00",
        "0.00",
    );
    assert_eq!(value(&order, ids[0], "1"), Decimal::new(26, 2));
}

#[test]
fn receipt_line_value_is_zero_when_subtotal_is_zero() {
    let (order, ids) = order_with(
        &[(UnitOfMeasure::Unit, "5", "0.00")],
        "10.00",
        "0.00",
        "0.00",
    );
    assert_eq!(value(&order, ids[0], "5"), Decimal::ZERO);
}

#[test]
fn receipt_line_value_uses_the_order_unit_quantity() {
    // 150 cm a R$ 0,20/cm, sem ajustes: R$ 30,00, independentemente da unidade-base.
    let (order, ids) = order_with(
        &[(UnitOfMeasure::Centimeter, "300", "0.20")],
        "0.00",
        "0.00",
        "0.00",
    );
    assert_eq!(value(&order, ids[0], "150"), Decimal::new(3000, 2));
}

#[test]
fn receipt_line_value_rejects_unknown_items() {
    let (order, _) = order_with(
        &[(UnitOfMeasure::Unit, "5", "1.00")],
        "0.00",
        "0.00",
        "0.00",
    );
    assert_eq!(
        order.receipt_line_value(PurchaseOrderItemId(Uuid::new_v4()), Decimal::ONE),
        Err(ProcurementError::Validation)
    );
}
