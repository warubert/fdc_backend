use super::{LossPercent, MaterialQuantity, VariantCostSheet, VariantMaterial};
use crate::{
    catalog::{CatalogError, Price},
    materials::MaterialId,
};
use rust_decimal::Decimal;
use std::collections::HashMap;
use uuid::Uuid;

fn dec(value: &str) -> Decimal {
    value
        .parse()
        .unwrap_or_else(|error| panic!("valid decimal {value}: {error}"))
}

fn price(value: &str) -> Price {
    Price::new(dec(value)).unwrap_or_else(|error| panic!("valid amount {value}: {error}"))
}

fn material(id: MaterialId, quantity: &str) -> VariantMaterial {
    VariantMaterial {
        material_id: id,
        quantity: MaterialQuantity::new(dec(quantity))
            .unwrap_or_else(|error| panic!("valid quantity {quantity}: {error}")),
    }
}

fn sheet(
    materials: Vec<VariantMaterial>,
    labor: &str,
    machine: &str,
    loss: &str,
) -> VariantCostSheet {
    VariantCostSheet::new(
        materials,
        price(labor),
        price(machine),
        LossPercent::new(dec(loss)).unwrap_or_else(|error| panic!("valid loss {loss}: {error}")),
    )
    .unwrap_or_else(|error| panic!("valid cost sheet: {error}"))
}

#[test]
fn quantities_and_loss_percent_are_validated() {
    for invalid in ["0", "-1", "1.0000001", "1000000001"] {
        assert_eq!(
            MaterialQuantity::new(dec(invalid)),
            Err(CatalogError::Validation),
            "{invalid}"
        );
    }
    assert_eq!(
        MaterialQuantity::new(dec("1.500000")).map(MaterialQuantity::amount),
        Ok(dec("1.5"))
    );
    for invalid in ["-0.01", "100.01", "1.001"] {
        assert_eq!(
            LossPercent::new(dec(invalid)),
            Err(CatalogError::Validation),
            "{invalid}"
        );
    }
    assert_eq!(
        LossPercent::new(dec("100")).map(LossPercent::amount),
        Ok(dec("100.00"))
    );
}

#[test]
fn a_material_appears_at_most_once_in_the_sheet() {
    let linen = MaterialId(Uuid::new_v4());
    assert_eq!(
        VariantCostSheet::new(
            vec![material(linen, "1"), material(linen, "2")],
            price("0"),
            price("0"),
            LossPercent::new(Decimal::ZERO).unwrap_or_else(|error| panic!("{error}")),
        ),
        Err(CatalogError::Validation)
    );
}

/// Exemplo calculado à mão:
/// linho 1,5 m × R$ 20,00 = 30,00; botão 2 un × R$ 0,35 = 0,70 → materiais 30,70;
/// perda 10% dos materiais = 3,07; mão de obra 12,00; máquina 3,50 → total 49,27;
/// preço 89,90 → margem 40,63 (45,19% do preço).
#[test]
fn breakdown_matches_the_hand_calculated_example() {
    let (linen, button) = (MaterialId(Uuid::new_v4()), MaterialId(Uuid::new_v4()));
    let sheet = sheet(
        vec![material(linen, "1.5"), material(button, "2")],
        "12",
        "3.5",
        "10",
    );
    let unit_costs = HashMap::from([
        (linen, Some(dec("20.000000"))),
        (button, Some(dec("0.350000"))),
    ]);

    let breakdown = sheet.breakdown(&unit_costs, Some(price("89.90")));

    assert_eq!(
        breakdown
            .lines
            .iter()
            .map(|line| line.cost)
            .collect::<Vec<_>>(),
        vec![Some(dec("30.00")), Some(dec("0.70"))]
    );
    assert_eq!(breakdown.materials_cost, Some(dec("30.70")));
    assert_eq!(breakdown.loss_cost, Some(dec("3.07")));
    assert_eq!(breakdown.labor_cost, dec("12.00"));
    assert_eq!(breakdown.machine_cost, dec("3.50"));
    assert_eq!(breakdown.total_cost, Some(dec("49.27")));
    assert_eq!(breakdown.margin, Some(dec("40.63")));
    assert_eq!(breakdown.margin_percent, Some(dec("45.19")));
    assert!(breakdown.materials_without_cost.is_empty());
}

#[test]
fn materials_cost_uses_the_exact_sum_rounded_half_away_from_zero() {
    let (thread, label) = (MaterialId(Uuid::new_v4()), MaterialId(Uuid::new_v4()));
    // Cada linha custa 0,4 × 0,01 = 0,004 (exibida 0,00), mas a soma exata 0,008 vira 0,01.
    let sheet = sheet(
        vec![material(thread, "0.4"), material(label, "0.4")],
        "0",
        "0",
        "0",
    );
    let unit_costs = HashMap::from([(thread, Some(dec("0.01"))), (label, Some(dec("0.01")))]);

    let breakdown = sheet.breakdown(&unit_costs, None);

    assert_eq!(
        breakdown
            .lines
            .iter()
            .map(|line| line.cost)
            .collect::<Vec<_>>(),
        vec![Some(dec("0.00")), Some(dec("0.00"))]
    );
    assert_eq!(breakdown.materials_cost, Some(dec("0.01")));
    assert_eq!(breakdown.total_cost, Some(dec("0.01")));
    assert_eq!(breakdown.margin, None);
    assert_eq!(breakdown.margin_percent, None);
}

#[test]
fn midpoints_round_away_from_zero() {
    let thread = MaterialId(Uuid::new_v4());
    // Materiais 0,5 × 0,01 = 0,005 → 0,01; perda 10% de 0,05 (5 × 0,01) = 0,005 → 0,01.
    let midpoint = sheet(vec![material(thread, "0.5")], "0", "0", "0")
        .breakdown(&HashMap::from([(thread, Some(dec("0.01")))]), None);
    assert_eq!(midpoint.materials_cost, Some(dec("0.01")));
    let loss = sheet(vec![material(thread, "5")], "0", "0", "10")
        .breakdown(&HashMap::from([(thread, Some(dec("0.01")))]), None);
    assert_eq!(loss.materials_cost, Some(dec("0.05")));
    assert_eq!(loss.loss_cost, Some(dec("0.01")));
}

#[test]
fn a_material_without_cost_leaves_the_totals_pending() {
    let (linen, lining) = (MaterialId(Uuid::new_v4()), MaterialId(Uuid::new_v4()));
    let sheet = sheet(
        vec![material(linen, "1"), material(lining, "0.5")],
        "10",
        "2",
        "5",
    );
    // `lining` não tem custo e `linen` nem aparece no mapa: os dois ficam pendentes.
    let unit_costs = HashMap::from([(lining, None)]);

    let breakdown = sheet.breakdown(&unit_costs, Some(price("50")));

    assert_eq!(breakdown.materials_without_cost, vec![linen, lining]);
    assert_eq!(breakdown.materials_cost, None);
    assert_eq!(breakdown.loss_cost, None);
    assert_eq!(breakdown.total_cost, None);
    assert_eq!(breakdown.margin, None);
    assert_eq!(breakdown.labor_cost, dec("10.00"));
}

#[test]
fn an_empty_sheet_costs_labor_and_machine_and_a_free_product_has_no_margin_percent() {
    let breakdown =
        sheet(Vec::new(), "5", "1.25", "10").breakdown(&HashMap::new(), Some(price("0")));

    assert_eq!(breakdown.materials_cost, Some(dec("0.00")));
    assert_eq!(breakdown.loss_cost, Some(dec("0.00")));
    assert_eq!(breakdown.total_cost, Some(dec("6.25")));
    assert_eq!(breakdown.margin, Some(dec("-6.25")));
    assert_eq!(breakdown.margin_percent, None);
}
