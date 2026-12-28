# Research — Mídia e leitura pública de conteúdo (Parte 2, Ciclo 2)

Cada item: Decisão, Justificativa, Alternativas.

## R1 — Imagens como registros próprios do Content, referenciados pelas versões

- **Decisão**: tabela `content_images` (id UUID, tenant, chave de storage única, formato, tamanho, instante e autor do envio). As versões referenciam a imagem por FK composta `(tenant_id, image_id)`: `content_banner_versions.image_id` e `content_store_information_versions.logo_image_id`, ambos anuláveis. Publicar copia o `image_id` do rascunho para a versão publicada (o `image_id` faz parte do conteúdo versionado, entra na comparação "rascunho difere do publicado").
- **Justificativa**: a imagem pertence à versão (FR-004); rascunho e publicado podem apontar para imagens diferentes sem duplicar objetos; o ID da imagem é estável e muda a cada envio, servindo de chave de cache pública (R6). FK composta impede referência cross-tenant.
- **Alternativas**: colunas `image_storage_key` direto nas versões (como `catalog_products.photo_*`) — obriga copiar chave e complica saber quando um objeto ficou sem referência; tabela genérica de mídia compartilhada entre contextos — viola ownership (Content é dono das próprias imagens; `media` só valida e armazena).

## R2 — Reuso do módulo `media` sem alterá-lo

- **Decisão**: usar `media::validate_photo`, `PHOTO_MAX_BYTES`, `PhotoFormat` e a porta `PhotoStorage` (adapter `S3PhotoStorage` existente, mesmo bucket). O `ContentService` recebe `Arc<dyn PhotoStorage>` no bootstrap. Chave: `tenants/{tenant_id}/content/images/{image_id}`, com `image_id = Uuid::new_v4()` por envio. Nenhuma mudança no módulo `media` além de, se necessário, documentação (o comentário do módulo passa a citar Content).
- **Justificativa**: P2-06 exige os mesmos formato, tamanho, porta e adapter das fotos de variante/produto/material, sem depender do Catalog.
- **Alternativas**: bucket separado para conteúdo — configuração nova sem necessidade.

## R3 — Ordem storage → banco e limpeza

- **Decisão**: envio = validar bytes → conferir que o item existe no tenant (leitura) → `put_photo` fora de transação → transação curta: `FOR UPDATE` no item, inserir `content_images`, apontar a versão rascunho para a nova imagem, coletar imagens que ficaram sem referência (a anterior do rascunho, se não usada pela publicada) e apagar seus registros → commit → apagar objetos coletados no storage. Se a transação falhar (item sumiu, erro de banco), apagar o objeto recém-enviado. Falha ao apagar objeto antigo: `tracing::warn!` sem expor a chave em resposta; o objeto fica órfão no bucket.
- A mesma coleta de "imagens sem referência" roda, na mesma transação, em: publicar/agendar (a imagem publicada anterior pode ficar órfã), retirar banner (a versão publicada é apagada), excluir banner (rascunho), remover imagem/logo, publicar informações da loja.
- **Justificativa**: padrão já usado em `set_material_photo`; nenhuma referência aponta para objeto inexistente (FR-003); sem chamada de rede dentro de transação.
- **Alternativas**: job de GC assíncrono — efeito fora de escopo; apagar antes de gravar — risco de referência quebrada.

## R4 — Concorrência de envios

- **Decisão**: o `FOR UPDATE` na linha do banner (ou `content_store_information`) serializa as trocas; cada envio concorrente grava sua imagem e a seguinte torna a anterior órfã, que é coletada. Resultado: uma imagem no rascunho, nenhum objeto perdedor referenciado. Teste de integração com envios simultâneos verifica que só uma linha `content_images` permanece referenciada para o item e que a contagem de imagens do tenant é a esperada.
- **Alternativas**: advisory lock — desnecessário com a linha do item.

## R5 — Informações da loja sem registro ainda

- **Decisão**: enviar logo exige que o rascunho das informações já exista (o rascunho tem `display_name` obrigatório); sem rascunho, `409 store_information_draft_missing` (código já existente do Ciclo 1). Publicar informações copia `logo_image_id`.
- **Justificativa**: não cria rascunho parcial inválido.

## R6 — Serviço público das imagens

- **Decisão**: `GET /api/v1/public/stores/{store_slug}/images/{image_id}`. O caso de uso resolve a loja (`StorefrontResolver`), confere que `image_id` é referenciada por (a) versão publicada de banner vigente agora ou (b) versão publicada das informações da loja (logo), lê o objeto e responde com o `Content-Type` do formato, `Cache-Control: public, max-age=31536000, immutable` e `X-Content-Type-Options: nosniff` (já aplicado globalmente pelos security headers, se houver). Imagem não elegível → `404` com `no-store`.
- **Justificativa**: decisão do clarify; o ID muda a cada envio, então cache imutável é seguro. Retirada de banner com cache imutável: o cliente deixa de receber a URL nas respostas de conteúdo (cache ≤ 60 s); a cópia em cache da imagem pode continuar acessível pela URL antiga até expirar no CDN/navegador — limitação documentada no ADR (a imagem já foi pública).
- **Alternativas**: URL assinada, bucket público (rejeitados no clarify).

## R7 — Rotas públicas e resolução da loja

- **Decisão**: prefixo `/api/v1/public/stores/{store_slug}/` com: `store-information`, `pages`, `pages/{page_slug}`, `banners?placement=`, `homepage`, `collections/{collection_slug}`, `images/{image_id}`. Sem autenticação, sem cookie, sem `tenant_id` em nenhuma entrada. A resolução por host (domínio `verified`) continua no `StorefrontResolver`, mas **não ganha rota neste ciclo**: nenhuma operação grava `verified` (ADR-028) e expor resolução por `Host` antes da verificação de posse não tem caso de uso testável. Ver decisão autônoma D1.
- **Justificativa**: gate do ciclo ("leitor público resolve a loja com segurança"); slug é o único caminho resolvível hoje.
- **Alternativas**: rotas por `Host` header — sem domínio verificável, só adicionaria superfície.

## R8 — Respostas indistinguíveis

- **Decisão**: loja inexistente, fechada e (futuramente) domínio pendente → `404` com o corpo de erro padrão `not_found` e `Cache-Control: no-store`. Item não vigente / inexistente dentro de loja resolvida → o mesmo `404` padrão.
- **Justificativa**: FR-011, ADR-028.

## R9 — Elegibilidade de produto e projeção pública

- **Decisão**: elegível = `catalog_products.status = 'active'` no tenant (clarify). Adapter explícito no Catalog: `catalog::infrastructure::active_product_summaries_on_connection(conn, tenant_id, &[ProductId]) -> Vec<PublicProductSummary { id, name, slug }>`, chamado pela infraestrutura do Storefront (mesmo padrão de `product_exists_on_connection`). A ordem é a da coleção/seção; produtos ausentes no resultado são omitidos.
- **Justificativa**: não lê tabela privada do Catalog fora do Catalog; expõe o mínimo (FR-016).
- **Alternativas**: chamar `CatalogService` (exige sessão admin); duplicar status em tabela da vitrine (antecipa P2-15).

## R10 — Banners na homepage (cruzamento Storefront → Content)

- **Decisão**: a infraestrutura do Storefront obtém os banners vigentes de uma posição por adapter explícito do Content: `content::infrastructure::published_banners_on_connection(conn, tenant_id, placement_key) -> Vec<PublishedBannerRow>` (versão publicada + estado de agendamento). A vigência é decidida no domínio (`PublicationState::is_live`) dentro do Content; o Storefront recebe só banners vigentes em ordem, como DTO de leitura (`PublicBanner`: id, título, subtítulo, destino, image_id) definido na aplicação do Content e reexportado pela porta do Storefront. Os domínios `content` e `storefront` continuam sem se importar (teste arquitetural existente).
- **Justificativa**: mesmo padrão de adapters do ADR-028; evita duplicar a regra de vigência.
- **Alternativas**: o handler compor duas chamadas — regra de composição no handler (proibido); homepage devolver só a posição e o cliente buscar banners — contraria FR-015.

## R10a — Resolução da loja nas leituras públicas do Content

- **Decisão**: a aplicação do Content define a porta `PublicStoreResolution` (`async fn resolve(&self, address: PublicStoreAddress) -> Result<Option<TenantId>, …>`; `PublicStoreAddress` pode ser movido para um tipo neutro ou redefinido no Content). A aplicação do Storefront implementa essa porta para `StorefrontResolver` (dependência storefront-aplicação → content-aplicação, permitida; os domínios continuam sem se importar). O bootstrap injeta o resolvedor no `PublicContentService`. As leituras públicas do Storefront (homepage/coleção) usam o `StorefrontResolver` diretamente. Cada handler público chama um único caso de uso.
- **Justificativa**: inversão de dependência sem lógica no handler e sem duplicar a regra de resolução (ADR-028).
- **Alternativas**: handler resolver e depois chamar o serviço (coordenação no handler); Content ler `storefront_settings` (tabela de outro contexto).

## R11 — Cache das respostas de conteúdo

- **Decisão**: os casos de uso públicos devolvem, junto com o conteúdo, `next_change_at: Option<i64>` = menor instante futuro entre inícios e fins de agendamento dos itens **considerados** pela resposta (inclusive itens agendados ainda não vigentes da mesma lista/posição). A apresentação emite `Cache-Control: public, max-age=N` com `N = min(60, next_change_at - now)`; se `N <= 0`, `no-cache`. `404` públicos: `no-store`. Imagens: R6. Função pura `public_max_age(now, next_change_at) -> u32` no domínio do Content/Storefront (ou módulo compartilhado de apresentação) com teste unitário de bordas.
- **Justificativa**: clarify (60 s) e FR-021: nunca antecipar conteúdo agendado.

## R12 — Corpo de texto e SEO

- **Decisão**: corpo de página e de seção `text` são retornados como texto puro, exatamente como armazenados; OpenAPI declara `format: plain text — clients must escape when rendering`. SEO: `seo.title`/`seo.description` anuláveis; OpenAPI descreve o fallback (título → `display_name`/`title`; descrição → `description`/vazio). Nenhum HTML gerado no backend.

## R13 — Limites e paginação pública

- **Decisão**: `pages`: `limit` 1–100 (padrão 50) + `offset` ≥ 0, ordenadas por título (estável por id); `banners`: `placement` opcional (enum), máximo 50 por posição na resposta; homepage ≤ 30 seções (limite já do domínio); coleção ≤ 200 itens (limite do domínio). Parâmetros inválidos → `400` padrão de validação do projeto.
- **Justificativa**: FR-019; mesma convenção `limit`/`offset` das listagens admin.

## R14 — OpenAPI e ADR

- **Decisão**: novo `docs/openapi-public-storefront.yaml` (registrado no `scripts/validate-openapi.py` se este listar arquivos explicitamente); `docs/openapi-admin-storefront.yaml` ganha rotas de imagem do banner e do logo, campos `image`/`logo` (rascunho e publicado) e remove a nota "banner nunca publicável". Atualização do ADR-028 com seção "Ciclo 2: mídia, leitura pública e cache" (ou ADR-029; escolhido: **ADR-029** novo, referenciado no ADR-028, para não reescrever decisão aceita).

## R15 — Permissões e auditoria

- **Decisão**: escrita de imagem exige `storefront.content.manage`; leitura administrativa do binário exige `storefront.content.read`. Envio/remoção de imagem **não** gera evento de auditoria (como fotos do catálogo/material); publicação continua auditada. Rotas públicas não exigem permissão.
