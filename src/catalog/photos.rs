//! Fotos da variante (ADR-027, ciclo R6): quantidade máxima e regra de ordenação. Formato e
//! tamanho das fotos ficam em [`crate::media`].

use std::collections::HashSet;
use uuid::Uuid;

/// Quantidade máxima de fotos por variante.
pub const PHOTOS_PER_VARIANT_MAX: usize = 20;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct VariantPhotoId(pub Uuid);

/// A nova ordem não lista cada foto atual exatamente uma vez.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidPhotoOrder;

/// A nova ordem lista cada foto atual exatamente uma vez.
pub fn validate_photo_order(
    current: &[VariantPhotoId],
    requested: &[VariantPhotoId],
) -> Result<(), InvalidPhotoOrder> {
    let current = current.iter().collect::<HashSet<_>>();
    let mut seen = HashSet::with_capacity(requested.len());
    let complete = requested.len() == current.len()
        && requested
            .iter()
            .all(|id| current.contains(id) && seen.insert(id));
    if complete {
        Ok(())
    } else {
        Err(InvalidPhotoOrder)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/catalog/photos.rs"]
mod tests;
