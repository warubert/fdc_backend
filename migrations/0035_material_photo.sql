-- Simplificação (ADR-027, ciclo R8): foto opcional do material, guardada no object storage S3
-- como as fotos da variante. O material tem no máximo uma foto, então os metadados ficam no
-- próprio material: chave do objeto, formato reconhecido pela assinatura do arquivo, tamanho e
-- instante do envio. As quatro colunas são preenchidas juntas ou ficam todas nulas.

ALTER TABLE materials
    ADD COLUMN photo_storage_key TEXT,
    ADD COLUMN photo_content_type TEXT CHECK (
        photo_content_type IN ('image/jpeg', 'image/png', 'image/webp')
    ),
    ADD COLUMN photo_size_bytes INTEGER CHECK (
        photo_size_bytes > 0 AND photo_size_bytes <= 5242880
    ),
    ADD COLUMN photo_updated_at TIMESTAMPTZ,
    ADD CONSTRAINT materials_photo_complete CHECK (
        (photo_storage_key IS NULL AND photo_content_type IS NULL
            AND photo_size_bytes IS NULL AND photo_updated_at IS NULL)
        OR (photo_storage_key IS NOT NULL AND photo_content_type IS NOT NULL
            AND photo_size_bytes IS NOT NULL AND photo_updated_at IS NOT NULL)
    ),
    ADD CONSTRAINT materials_photo_storage_key_unique UNIQUE (photo_storage_key);
