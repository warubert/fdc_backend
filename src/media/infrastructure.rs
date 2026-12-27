//! Adapter S3 da porta [`PhotoStorage`](super::PhotoStorage).

use super::{PhotoStorage, PhotoStorageError};
use async_trait::async_trait;
use aws_sdk_s3::{Client as S3Client, primitives::ByteStream};

#[derive(Clone)]
pub struct S3PhotoStorage {
    client: S3Client,
    bucket: String,
}

impl S3PhotoStorage {
    pub fn new(client: S3Client, bucket: String) -> Self {
        Self { client, bucket }
    }
}

#[async_trait]
impl PhotoStorage for S3PhotoStorage {
    async fn put_photo(
        &self,
        key: &str,
        content_type: &'static str,
        bytes: Vec<u8>,
    ) -> Result<(), PhotoStorageError> {
        self.client
            .put_object()
            .bucket(&self.bucket)
            .key(key)
            .content_type(content_type)
            .body(ByteStream::from(bytes))
            .send()
            .await
            .map(|_| ())
            .map_err(|_| PhotoStorageError::Unavailable)
    }

    async fn get_photo(&self, key: &str) -> Result<Vec<u8>, PhotoStorageError> {
        let object = self
            .client
            .get_object()
            .bucket(&self.bucket)
            .key(key)
            .send()
            .await
            .map_err(|_| PhotoStorageError::Unavailable)?;
        object
            .body
            .collect()
            .await
            .map(|body| body.into_bytes().to_vec())
            .map_err(|_| PhotoStorageError::Unavailable)
    }

    async fn delete_photo(&self, key: &str) -> Result<(), PhotoStorageError> {
        self.client
            .delete_object()
            .bucket(&self.bucket)
            .key(key)
            .send()
            .await
            .map(|_| ())
            .map_err(|_| PhotoStorageError::Unavailable)
    }
}
