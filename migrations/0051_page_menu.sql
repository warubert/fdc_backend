-- ADR-041: a página diz se aparece no menu da loja, com rascunho e publicação.
ALTER TABLE content_page_versions ADD COLUMN show_in_menu BOOLEAN NOT NULL DEFAULT FALSE;

-- Até aqui a loja escolhia estes três endereços; o menu atual não muda.
UPDATE content_page_versions v SET show_in_menu = TRUE
FROM content_pages p
WHERE p.id = v.page_id AND p.tenant_id = v.tenant_id
  AND p.slug IN ('sobre', 'contato', 'politicas');
