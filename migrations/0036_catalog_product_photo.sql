-- Simplificação (ADR-027, ciclo R8): foto opcional do produto, com as mesmas regras da foto do
-- material. O produto tem no máximo uma foto, então os metadados ficam no próprio produto: chave
-- do objeto no S3, formato reconhecido pela assinatura do arquivo, tamanho e instante do envio.
-- As quatro colunas são preenchidas juntas ou ficam todas nulas.

ALTER TABLE catalog_products
    ADD COLUMN photo_storage_key TEXT,
    ADD COLUMN photo_content_type TEXT CHECK (
        photo_content_type IN ('image/jpeg', 'image/png', 'image/webp')
    ),
    ADD COLUMN photo_size_bytes INTEGER CHECK (
        photo_size_bytes > 0 AND photo_size_bytes <= 5242880
    ),
    ADD COLUMN photo_updated_at TIMESTAMPTZ,
    ADD CONSTRAINT catalog_products_photo_complete CHECK (
        (photo_storage_key IS NULL AND photo_content_type IS NULL
            AND photo_size_bytes IS NULL AND photo_updated_at IS NULL)
        OR (photo_storage_key IS NOT NULL AND photo_content_type IS NOT NULL
            AND photo_size_bytes IS NOT NULL AND photo_updated_at IS NOT NULL)
    ),
    ADD CONSTRAINT catalog_products_photo_storage_key_unique UNIQUE (photo_storage_key);
