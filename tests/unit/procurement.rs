use crate::{
    identity::TenantId,
    materials::{MaterialId, UnitOfMeasure},
    procurement::{
        PurchaseOrder, PurchaseOrderId, PurchaseOrderItem, PurchaseOrderItemId,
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
