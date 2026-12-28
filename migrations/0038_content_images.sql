-- Imagens de conteúdo da vitrine (Parte 2, Ciclo 2; ADR-029).
-- FKs que não são de cascata usam NO ACTION para que a remoção do tenant em cascata continue
-- funcionando (migration 0024).

CREATE TABLE content_images (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    storage_key TEXT NOT NULL UNIQUE,
    content_type TEXT NOT NULL CHECK (content_type IN ('image/jpeg', 'image/png', 'image/webp')),
    size_bytes INTEGER NOT NULL CHECK (size_bytes BETWEEN 1 AND 5242880),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by_user_id UUID NOT NULL REFERENCES users (id) ON DELETE RESTRICT,
    UNIQUE (tenant_id, id)
);

CREATE INDEX content_images_tenant_created_index ON content_images (tenant_id, created_at);

ALTER TABLE content_banner_versions
    ADD COLUMN image_id UUID,
    ADD CONSTRAINT content_banner_versions_image_fkey
        FOREIGN KEY (tenant_id, image_id)
        REFERENCES content_images (tenant_id, id) ON DELETE NO ACTION,
    ADD CONSTRAINT content_banner_versions_published_image_check
        CHECK (version_kind <> 'published' OR image_id IS NOT NULL);

ALTER TABLE content_store_information_versions
    ADD COLUMN logo_image_id UUID,
    ADD CONSTRAINT content_store_information_versions_logo_fkey
        FOREIGN KEY (tenant_id, logo_image_id)
        REFERENCES content_images (tenant_id, id) ON DELETE NO ACTION;

CREATE INDEX content_banner_versions_image_index
    ON content_banner_versions (tenant_id, image_id);
CREATE INDEX content_store_information_versions_logo_index
    ON content_store_information_versions (tenant_id, logo_image_id);
