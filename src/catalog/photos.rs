//! Fotos da variante (ADR-027, ciclo R6): formatos aceitos, tamanho máximo e regra de ordenação.

use std::collections::HashSet;
use uuid::Uuid;

/// Tamanho máximo de uma foto, em bytes (5 MiB).
pub const PHOTO_MAX_BYTES: usize = 5 * 1024 * 1024;
/// Quantidade máxima de fotos por variante.
pub const PHOTOS_PER_VARIANT_MAX: usize = 20;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct VariantPhotoId(pub Uuid);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhotoFormat {
    Jpeg,
    Png,
    Webp,
}

impl PhotoFormat {
    pub fn content_type(self) -> &'static str {
        match self {
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
            Self::Webp => "image/webp",
        }
    }

    pub fn from_content_type(content_type: &str) -> Option<Self> {
        [Self::Jpeg, Self::Png, Self::Webp]
            .into_iter()
            .find(|format| format.content_type() == content_type)
    }

    /// Reconhece o formato pela assinatura do arquivo; o tipo declarado pelo cliente não conta.
    fn detect(bytes: &[u8]) -> Option<Self> {
        const PNG_SIGNATURE: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            Some(Self::Jpeg)
        } else if bytes.starts_with(PNG_SIGNATURE) {
            Some(Self::Png)
        } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
            Some(Self::Webp)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhotoError {
    Empty,
    TooLarge,
    UnsupportedType,
    InvalidOrder,
}

/// Aceita JPEG, PNG ou WebP não vazio com até [`PHOTO_MAX_BYTES`].
pub fn validate_photo(bytes: &[u8]) -> Result<PhotoFormat, PhotoError> {
    if bytes.is_empty() {
        return Err(PhotoError::Empty);
    }
    if bytes.len() > PHOTO_MAX_BYTES {
        return Err(PhotoError::TooLarge);
    }
    PhotoFormat::detect(bytes).ok_or(PhotoError::UnsupportedType)
}

/// A nova ordem lista cada foto atual exatamente uma vez.
pub fn validate_photo_order(
    current: &[VariantPhotoId],
    requested: &[VariantPhotoId],
) -> Result<(), PhotoError> {
    let current = current.iter().collect::<HashSet<_>>();
    let mut seen = HashSet::with_capacity(requested.len());
    let complete = requested.len() == current.len()
        && requested
            .iter()
            .all(|id| current.contains(id) && seen.insert(id));
    if complete {
        Ok(())
    } else {
        Err(PhotoError::InvalidOrder)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/catalog/photos.rs"]
mod tests;
