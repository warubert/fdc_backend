-- Simplificação (ADR-027, ciclo R6): fotos da variante guardadas no object storage S3. A tabela
-- registra a chave do objeto, o formato reconhecido pela assinatura do arquivo, o tamanho e a
-- ordem; a posição 0 é a foto principal. A unicidade da posição é verificada no fim da transação
-- para permitir reordenar todas as fotos em um único comando.

CREATE TABLE catalog_variant_photos (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    variant_id UUID NOT NULL,
    storage_key TEXT NOT NULL,
    content_type TEXT NOT NULL CHECK (
        content_type IN ('image/jpeg', 'image/png', 'image/webp')
    ),
    size_bytes INTEGER NOT NULL CHECK (size_bytes > 0 AND size_bytes <= 5242880),
    position INTEGER NOT NULL CHECK (position >= 0 AND position < 20),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, id),
    CONSTRAINT catalog_variant_photos_storage_key_unique UNIQUE (storage_key),
    CONSTRAINT catalog_variant_photos_position_unique
        UNIQUE (tenant_id, variant_id, position) DEFERRABLE INITIALLY DEFERRED,
    FOREIGN KEY (tenant_id, variant_id)
        REFERENCES catalog_variants (tenant_id, id) ON DELETE CASCADE
);
