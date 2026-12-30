-- Topo da loja e faixa de aviso (ADR-038).
-- `store_header` é a imagem de fundo do cabeçalho, fora da homepage: a posição entra só nos
-- banners, e as seções da homepage continuam restritas às duas posições anteriores.

ALTER TABLE content_banners
    DROP CONSTRAINT content_banners_placement_check,
    ADD CONSTRAINT content_banners_placement_check CHECK (
        placement IN ('home_hero', 'home_secondary', 'store_header')
    );

ALTER TABLE content_store_information_versions
    ADD COLUMN announcement_text TEXT CHECK (char_length(announcement_text) BETWEEN 1 AND 120),
    ADD COLUMN announcement_target_url TEXT CHECK (char_length(announcement_target_url) <= 2048),
    ADD CONSTRAINT content_store_information_versions_announcement_check CHECK (
        announcement_target_url IS NULL OR announcement_text IS NOT NULL
    );
