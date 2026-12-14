#[test]
fn infrastructure_uses_explicit_cross_context_adapters() {
    let inventory = include_str!("../../src/inventory/infrastructure.rs");
    let procurement = include_str!("../../src/procurement/infrastructure.rs");
    let notifications = include_str!("../../src/notifications/infrastructure.rs");
    let promotions = include_str!("../../src/promotions/infrastructure.rs");

    assert!(inventory.contains("variant_exists_on_connection"));
    assert!(inventory.contains("lock_material_active_on_connection"));
    assert!(inventory.contains("record_audit_event_on_connection"));
    assert!(!inventory.contains("catalog_variants"));
    assert!(!inventory.contains("FROM materials"));
    assert!(!inventory.contains("audit_events"));

    assert!(procurement.contains("lock_material_active_on_connection"));
    assert!(!procurement.contains("FROM materials"));
    assert!(!procurement.contains("JOIN materials"));

    assert!(notifications.contains("tenant_member_ids_on_connection"));
    assert!(!notifications.contains("FROM memberships"));

    assert!(promotions.contains("record_audit_event_on_connection"));
    assert!(!promotions.contains("audit_events"));
}
