//! Fotos guardadas no object storage S3 (ADR-027): formatos aceitos, tamanho máximo e a porta do
//! storage. Usado pelas fotos da variante (Catalog, ciclo R6), pela foto do material
//! (Materials, ciclo R8) e pelas imagens de conteúdo (Content, ADR-029); cada contexto guarda os
//! próprios registros e decide a chave do objeto.

use async_trait::async_trait;
use thiserror::Error;

pub mod infrastructure;

/// Tamanho máximo de uma foto, em bytes (5 MiB).
pub const PHOTO_MAX_BYTES: usize = 5 * 1024 * 1024;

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

/// Metadados de uma foto única (foto do material e do produto). O conteúdo fica no storage.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PhotoMetadata {
    pub format: PhotoFormat,
    pub size_bytes: u32,
    /// Instante UTC do envio, em RFC 3339.
    pub updated_at: String,
}

/// Foto única já enviada ao storage, a gravar no lugar da anterior.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewPhoto {
    pub storage_key: String,
    pub format: PhotoFormat,
    pub size_bytes: u32,
}

/// Referência de uma foto única gravada, para ler o conteúdo no storage.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoredPhoto {
    pub storage_key: String,
    pub format: PhotoFormat,
}

/// Conteúdo de uma foto lido do storage.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PhotoContent {
    pub format: PhotoFormat,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum PhotoStorageError {
    #[error("photo storage is unavailable")]
    Unavailable,
}

/// Object storage das fotos (S3). Chamado fora de transações do banco.
#[async_trait]
pub trait PhotoStorage: Send + Sync {
    async fn put_photo(
        &self,
        key: &str,
        content_type: &'static str,
        bytes: Vec<u8>,
    ) -> Result<(), PhotoStorageError>;
    async fn get_photo(&self, key: &str) -> Result<Vec<u8>, PhotoStorageError>;
    async fn delete_photo(&self, key: &str) -> Result<(), PhotoStorageError>;
}

#[cfg(test)]
#[path = "../tests/unit/media.rs"]
mod tests;
