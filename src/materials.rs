use crate::identity::TenantId;
use rust_decimal::Decimal;
use thiserror::Error;
use uuid::Uuid;

pub mod application;
pub mod infrastructure;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct MaterialId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct MaterialCategoryId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UnitDimension {
    Count,
    Mass,
    Length,
    Volume,
}

impl UnitDimension {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Count => "count",
            Self::Mass => "mass",
            Self::Length => "length",
            Self::Volume => "volume",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum UnitOfMeasure {
    Unit,
    Gram,
    Kilogram,
    Centimeter,
    Meter,
    Milliliter,
    Liter,
}

impl UnitOfMeasure {
    pub const ALL: [Self; 7] = [
        Self::Unit,
        Self::Gram,
        Self::Kilogram,
        Self::Centimeter,
        Self::Meter,
        Self::Milliliter,
        Self::Liter,
    ];

    pub const fn code(self) -> &'static str {
        match self {
            Self::Unit => "unit",
            Self::Gram => "g",
            Self::Kilogram => "kg",
            Self::Centimeter => "cm",
            Self::Meter => "m",
            Self::Milliliter => "ml",
            Self::Liter => "l",
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Unit => "unidade",
            Self::Gram => "grama",
            Self::Kilogram => "quilograma",
            Self::Centimeter => "centímetro",
            Self::Meter => "metro",
            Self::Milliliter => "mililitro",
            Self::Liter => "litro",
        }
    }

    pub const fn dimension(self) -> UnitDimension {
        match self {
            Self::Unit => UnitDimension::Count,
            Self::Gram | Self::Kilogram => UnitDimension::Mass,
            Self::Centimeter | Self::Meter => UnitDimension::Length,
            Self::Milliliter | Self::Liter => UnitDimension::Volume,
        }
    }

    pub const fn factor_to_reference(self) -> Decimal {
        match self {
            Self::Unit | Self::Gram | Self::Centimeter | Self::Milliliter => Decimal::ONE,
            Self::Kilogram | Self::Liter => Decimal::from_parts(1000, 0, 0, false, 0),
            Self::Meter => Decimal::from_parts(100, 0, 0, false, 0),
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|unit| unit.code() == code)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MaterialStatus {
    Active,
    Inactive,
}

#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum MaterialsError {
    #[error("materials input is invalid")]
    Validation,
    #[error("material references must belong to the same tenant")]
    CrossTenantReference,
    #[error("unit dimensions are incompatible")]
    IncompatibleUnits,
    #[error("unit conversion is not configured for this material")]
    ConversionNotAllowed,
    #[error("unit conversion already exists")]
    DuplicateConversion,
    #[error("quantity exceeds the supported decimal precision")]
    Precision,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MaterialCategory {
    id: MaterialCategoryId,
    tenant_id: TenantId,
    name: String,
}

impl MaterialCategory {
    pub fn new(
        id: MaterialCategoryId,
        tenant_id: TenantId,
        name: &str,
    ) -> Result<Self, MaterialsError> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 100 {
            return Err(MaterialsError::Validation);
        }
        Ok(Self {
            id,
            tenant_id,
            name: name.to_owned(),
        })
    }

    pub fn id(&self) -> MaterialCategoryId {
        self.id
    }

    pub fn tenant_id(&self) -> TenantId {
        self.tenant_id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn rename(&mut self, name: &str) -> Result<(), MaterialsError> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 100 {
            return Err(MaterialsError::Validation);
        }
        self.name = name.to_owned();
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Material {
    id: MaterialId,
    tenant_id: TenantId,
    name: String,
    category_id: MaterialCategoryId,
    base_unit: UnitOfMeasure,
    status: MaterialStatus,
    conversions: Vec<UnitConversion>,
}

impl Material {
    pub fn new(
        id: MaterialId,
        tenant_id: TenantId,
        name: String,
        category: &MaterialCategory,
        base_unit: UnitOfMeasure,
    ) -> Result<Self, MaterialsError> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 200 {
            return Err(MaterialsError::Validation);
        }
        if category.tenant_id != tenant_id {
            return Err(MaterialsError::CrossTenantReference);
        }
        Ok(Self {
            id,
            tenant_id,
            name: name.to_owned(),
            category_id: category.id,
            base_unit,
            status: MaterialStatus::Active,
            conversions: Vec::new(),
        })
    }

    pub fn id(&self) -> MaterialId {
        self.id
    }

    pub fn tenant_id(&self) -> TenantId {
        self.tenant_id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn category_id(&self) -> MaterialCategoryId {
        self.category_id
    }

    pub fn base_unit(&self) -> UnitOfMeasure {
        self.base_unit
    }

    pub fn status(&self) -> MaterialStatus {
        self.status
    }

    pub fn conversions(&self) -> &[UnitConversion] {
        &self.conversions
    }

    pub fn update(
        &mut self,
        name: &str,
        category: &MaterialCategory,
    ) -> Result<(), MaterialsError> {
        if category.tenant_id != self.tenant_id {
            return Err(MaterialsError::CrossTenantReference);
        }
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 200 {
            return Err(MaterialsError::Validation);
        }
        self.name = name.to_owned();
        self.category_id = category.id;
        Ok(())
    }

    pub fn activate(&mut self) {
        self.status = MaterialStatus::Active;
    }

    pub fn deactivate(&mut self) {
        self.status = MaterialStatus::Inactive;
    }

    pub fn allow_conversion(
        &mut self,
        unit: UnitOfMeasure,
    ) -> Result<UnitConversion, MaterialsError> {
        if unit.dimension() != self.base_unit.dimension() {
            return Err(MaterialsError::IncompatibleUnits);
        }
        if unit == self.base_unit
            || self
                .conversions
                .iter()
                .any(|conversion| conversion.unit == unit)
        {
            return Err(MaterialsError::DuplicateConversion);
        }
        let factor = unit.factor_to_reference() / self.base_unit.factor_to_reference();
        let conversion = UnitConversion {
            material_id: self.id,
            unit,
            base_unit: self.base_unit,
            factor,
        };
        self.conversions.push(conversion.clone());
        Ok(conversion)
    }

    pub fn remove_conversion(&mut self, unit: UnitOfMeasure) -> Result<(), MaterialsError> {
        let index = self
            .conversions
            .iter()
            .position(|conversion| conversion.unit == unit)
            .ok_or(MaterialsError::ConversionNotAllowed)?;
        self.conversions.remove(index);
        Ok(())
    }

    pub fn conversion(&self, unit: UnitOfMeasure) -> Option<&UnitConversion> {
        self.conversions
            .iter()
            .find(|conversion| conversion.unit == unit)
    }

    pub fn convert_to_base(
        &self,
        quantity: Decimal,
        unit: UnitOfMeasure,
    ) -> Result<Decimal, MaterialsError> {
        if quantity.scale() > 6 {
            return Err(MaterialsError::Precision);
        }
        let quantity = quantity.normalize();
        if unit == self.base_unit {
            return Ok(quantity);
        }
        self.conversion(unit)
            .ok_or(MaterialsError::ConversionNotAllowed)?
            .convert(quantity)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnitConversion {
    material_id: MaterialId,
    unit: UnitOfMeasure,
    base_unit: UnitOfMeasure,
    factor: Decimal,
}

impl UnitConversion {
    pub fn material_id(&self) -> MaterialId {
        self.material_id
    }

    pub fn unit(&self) -> UnitOfMeasure {
        self.unit
    }

    pub fn base_unit(&self) -> UnitOfMeasure {
        self.base_unit
    }

    pub fn factor(&self) -> Decimal {
        self.factor
    }

    pub fn convert(&self, quantity: Decimal) -> Result<Decimal, MaterialsError> {
        if quantity.scale() > 6 {
            return Err(MaterialsError::Precision);
        }
        let quantity = quantity.normalize();
        let converted = quantity
            .checked_mul(self.factor)
            .ok_or(MaterialsError::Precision)?;
        let converted = converted.normalize();
        if converted.scale() > 6 {
            return Err(MaterialsError::Precision);
        }
        Ok(converted)
    }
}

/// Custo unitário de um material em BRL por unidade-base (ADR-027): não negativo e com até 6
/// casas decimais, sem arredondamento quando informado à mão.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MaterialUnitCost(Decimal);

impl MaterialUnitCost {
    pub const SCALE: u32 = 6;

    pub fn new(amount: Decimal) -> Result<Self, MaterialsError> {
        let amount = amount.normalize();
        if amount.is_sign_negative() || amount.scale() > Self::SCALE {
            return Err(MaterialsError::Validation);
        }
        Ok(Self(amount))
    }

    /// Custo de um recebimento de compra: valor de aquisição da linha (preço com frete, outros
    /// custos e desconto rateados) dividido pela quantidade na unidade-base, arredondado a 6
    /// casas, metade para o par.
    pub fn from_acquisition(
        value: Decimal,
        base_quantity: Decimal,
    ) -> Result<Self, MaterialsError> {
        if value.is_sign_negative() || base_quantity <= Decimal::ZERO {
            return Err(MaterialsError::Validation);
        }
        let amount = value
            .checked_div(base_quantity)
            .ok_or(MaterialsError::Validation)?
            .round_dp_with_strategy(
                Self::SCALE,
                rust_decimal::RoundingStrategy::MidpointNearestEven,
            );
        Self::new(amount)
    }

    pub const fn amount(self) -> Decimal {
        self.0
    }
}

#[cfg(test)]
#[path = "../tests/unit/materials.rs"]
mod tests;
