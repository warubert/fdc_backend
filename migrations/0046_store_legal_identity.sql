-- Identificação legal da loja (ADR-037): razão social e CNPJ, opcionais, em rascunho e publicado.
-- O CNPJ é guardado sem pontuação e aceita o formato alfanumérico; os dígitos verificadores são
-- conferidos no domínio.

ALTER TABLE content_store_information_versions
    ADD COLUMN legal_name TEXT CHECK (char_length(legal_name) BETWEEN 1 AND 200),
    ADD COLUMN cnpj TEXT CHECK (cnpj ~ '^[0-9A-Z]{12}[0-9]{2}$');
