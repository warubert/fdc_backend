# Research — Conteúdo e edição da vitrine (Parte 2, Ciclo 1)

Cada item: decisão, justificativa e alternativas. As decisões tomadas sem consulta ao usuário também estão em [decisoes-autonomas.md](decisoes-autonomas.md).

## R1 — Módulos e ownership

- **Decisão**: dois módulos novos no monólito, seguindo o padrão dos contextos existentes (`<ctx>.rs` = domínio, `<ctx>/application.rs` = casos de uso e portas, `<ctx>/infrastructure.rs` = PostgreSQL, `presentation/<ctx>.rs` = HTTP):
  - `content` (Content Management): `StoreInformation`, `ContentPage`, `Banner` e a máquina de estados de publicação/agendamento de páginas e banners.
  - `storefront` (Storefront): `StorefrontSettings`, `StoreDomain`, `StoreCollection`, `HomepageSection` e publicação da homepage e das coleções, além da resolução pública da loja.
- **Justificativa**: a arquitetura (§5.3 e §5.4) separa Content Management de Storefront; manter um módulo por contexto preserva fronteiras e os testes arquiteturais existentes.
- **Alternativas**: um único módulo `storefront` para tudo (rejeitado: mistura donos de dados distintos); crates separados (rejeitado: o projeto é um único crate).

## R2 — Rascunho × publicado

- **Decisão**: conteúdo com versão publicada separada guarda as duas versões em **linhas tipadas com `version_kind IN ('draft','published')`** na mesma tabela de versões:
  - `content_store_information_versions` (PK `tenant_id, version_kind`);
  - `content_page_versions` e `content_banner_versions` (PK `page_id/banner_id, version_kind`);
  - `storefront_homepage_sections` (`version_kind` + `position`).
  Publicar copia a linha `draft` para `published` na mesma transação; editar altera só `draft`.
- **Justificativa**: atende FR-013 sem duplicar dezenas de colunas `published_*`, mantém campos tipados (sem JSON genérico) e torna a leitura pública do Ciclo 2 uma consulta simples por `version_kind = 'published'`.
- **Alternativas**: colunas `published_*` duplicadas (verboso e propenso a esquecer campos); tabela de histórico com todas as versões (fora do escopo; não há requisito de histórico); JSONB (proibido para conceitos centrais).

## R3 — Estados, transições e vigência de páginas e banners

- **Decisão**: `status IN ('draft','published','scheduled')` na entidade (`content_pages`, `content_banners`), com `scheduled_start_at`/`scheduled_end_at` (`timestamptz`, UTC), `published_at`/`published_by_user_id` (última publicação ou agendamento) e `unpublished_at`/`unpublished_by_user_id`. Transições (FR-010): `publish` (`draft|scheduled → published`, limpa o período), `schedule` (`draft|published → scheduled`, início obrigatório, fim opcional, `fim > início`, `fim > agora`) e `unpublish` (`published|scheduled → draft`, apaga a versão `published`). Publicar de novo um item `published` sem diferença entre rascunho e publicado é no-op (sem nova auditoria); com diferença, republica (`published → published`) e audita. Agendar de novo um item `scheduled` com o mesmo período e sem diferença também é no-op; com período diferente, reagenda (`scheduled → scheduled`).
- **Vigência** (FR-014): função pura de domínio `is_live(status, start, end, now)`: `published` → sempre; `scheduled` → `start <= now < end` (fim opcional = sem fim); `draft` → nunca. Não há job.
- **Justificativa**: estados exigidos pelo plano; regras puras testáveis sem banco.
- **Alternativas**: job que muda o status no início/fim (rejeitado: efeito assíncrono, sem necessidade).

## R4 — Banner exige imagem para publicar (clarificação)

- **Decisão**: `Banner::publish`/`schedule` recebem a informação "tem imagem" do próprio agregado. Neste ciclo o agregado não tem campo de imagem, então `has_image()` é sempre `false` e o domínio devolve `ContentError::BannerImageRequired`, mapeado para `409` com código `banner_image_required` (`ApiError::refined`, ADR-016). O Ciclo 2 adiciona a referência de mídia e passa a retornar `true` quando houver imagem.
- **Justificativa**: clarificação de 2026-12-27; contrato estável desde já; nenhum campo de mídia é antecipado.
- **Alternativas**: coluna de imagem nula já agora (rejeitada pelo usuário); não expor as rotas (rejeitada pelo usuário).

## R5 — Slug de página e de coleção

- **Decisão**: slug na entidade (`content_pages.slug`, `storefront_collections.slug`), normalizado com a mesma regra de slug do catálogo (minúsculas, `[a-z0-9-]`, até 80), único por `(tenant_id, slug)`. O slug de página **só pode mudar enquanto a página está em `draft`**; em `published`/`scheduled` a mudança é recusada com `409` código `page_slug_locked`. O slug de coleção pode mudar enquanto a coleção está em `draft`; publicada, também `409` (`collection_slug_locked`).
- **Justificativa**: evita que uma edição de rascunho mude a URL pública imediatamente (coerência com FR-013) sem precisar de slug versionado.
- **Alternativas**: slug na versão (exigiria unicidade separada para rascunho e publicado); slug livre (quebra links publicados sem republicação).

## R6 — Coleções: publicação própria e edição direta

- **Decisão**: coleção tem `status IN ('draft','published')` com `publish`/`unpublish` auditados; nome, descrição e itens são editados diretamente (sem versão `published` separada). Itens: `storefront_collection_products (tenant_id, collection_id, product_id, position)` com unicidade de produto por coleção e de posição por coleção (deferrable). Operações: adicionar (ao fim), remover e reordenar por permutação exata (FR-017). Limite 200 itens.
- **Justificativa**: o Ciclo 2 (P2-09) precisa saber se uma coleção é pública; coleções são listas operacionais de merchandising, e duplicar versão para itens ordenados não traz valor no MVP. A homepage, que é a composição editorial, continua com rascunho/publicado.
- **Alternativas**: coleção sem estado, visível só via homepage (Ciclo 2 não saberia se pode servir a página da coleção); versão draft/published dos itens (complexidade sem requisito).

## R7 — Referência ao Catalog

- **Decisão**: FK composta `(tenant_id, product_id) → catalog_products (tenant_id, id)` com `ON DELETE NO ACTION` em itens de coleção e em produtos de seções da homepage, como o Inventory já faz com `catalog_variants` (migration 0008). A validação no caso de uso usa um adapter explícito do Catalog, `product_exists_on_connection(tenant_id, product_id)` em `src/catalog/infrastructure.rs` (mesmo padrão de `variant_exists_on_connection`); o Storefront não escreve SQL sobre `catalog_products`. Produto inexistente ou de outro tenant → `404` igual.
- **Justificativa**: integridade no banco + fronteira explícita no código; produtos nunca são excluídos fisicamente (só arquivados), então a FK não bloqueia fluxos existentes; `NO ACTION` (e não `RESTRICT`) mantém a remoção do tenant em cascata funcionando, como a migration 0024 estabeleceu. Arquivo de produto não remove referência (edge case do spec).
- **Alternativas**: sem FK (risco de referência órfã); porta assíncrona de aplicação para o Catalog (o padrão do projeto para validação dentro da transação é o adapter `*_on_connection`).

## R8 — Homepage

- **Decisão**: `storefront_homepages (tenant_id PK, status IN ('draft','published'), published_at, published_by_user_id, unpublished_at, unpublished_by_user_id)` e `storefront_homepage_sections (id, tenant_id, version_kind, position, kind, collection_id, title, body, banner_placement)` com CHECK por tipo:
  - `hero_banners` (`banner_placement` obrigatório; exibirá banners vigentes daquela posição no Ciclo 2);
  - `featured_collection` (`collection_id` obrigatório, FK composta para `storefront_collections` com `ON DELETE NO ACTION`);
  - `featured_products` (`title` opcional; produtos em `storefront_homepage_section_products (section_id, product_id, position)`, 1 a 24);
  - `text` (`title` opcional, `body` obrigatório até 20.000).
  Seções de rascunho são editadas por ID (criar, alterar, excluir) e reordenadas por permutação exata; publicar substitui as seções `published` por cópias das de rascunho (novos IDs) em uma transação. Retirar apaga as `published` e põe `status = 'draft'`. Limite 30 seções.
- **Exclusão de coleção referenciada**: bloqueada por qualquer seção (rascunho ou publicada) pela FK `NO ACTION`, respondendo `409` código `collection_in_use`. É mais conservador que o spec (que cita só seção publicada) e evita publicar homepage com referência quebrada.
- **Justificativa**: tipos fechados, sem JSON; ordem pertence ao Storefront.

## R9 — Posições de banner

- **Decisão**: `content_banners.placement IN ('home_hero','home_secondary')`; a seção `hero_banners` referencia uma dessas posições. O enum de posição é definido no domínio `content` e o Storefront guarda o valor validado por uma lista própria igual (duplicação deliberada de duas constantes) para não criar dependência de domínio entre contextos; um teste arquitetural/unitário garante que as listas são iguais.
- **Alternativas**: Storefront importar o enum de `content` (acoplamento de domínio).

## R10 — Configurações, slug público e domínios

- **Decisão**:
  - `storefront_settings (tenant_id PK, is_open BOOLEAN DEFAULT FALSE, currency TEXT CHECK (currency = 'BRL'), timezone TEXT, updated_at, updated_by_user_id)`; a ausência da linha equivale a vitrine fechada, BRL e `America/Sao_Paulo`.
  - Fuso validado contra uma lista fechada de fusos IANA brasileiros no domínio (sem nova dependência).
  - Slug público = `tenants.slug` (clarificação); lido por adapter explícito da Identity (`tenant_slug_on_connection` / `tenant_id_by_slug_on_connection` em `src/identity/infrastructure.rs`).
  - `storefront_domains (id, tenant_id, hostname, status IN ('pending','verified') DEFAULT 'pending', created_at, created_by_user_id)`, índice único global em `hostname` (já normalizado em minúsculas). Nenhuma operação deste ciclo grava `verified`. Hostname: 4–253 caracteres, ao menos um ponto, rótulos `[a-z0-9-]` de 1–63 sem hífen nas pontas, TLD não numérico; recusa esquema, caminho, porta, IP, curinga e `localhost`. Conflito → `409` código `domain_taken`, sem revelar o dono. Máximo de 5 domínios por loja, com `pg_advisory_xact_lock` por tenant na transação de registro.
- **Justificativa**: clarificações de 2026-12-27; vitrine fechada por padrão é a opção conservadora (nada público até o lojista abrir).

## R11 — Resolução pública

- **Decisão**: `StorefrontResolver::resolve(PublicStoreAddress)` na aplicação do Storefront, com `PublicStoreAddress::Slug(String)` ou `::Host(String)`. Ordem: host → domínio `verified` (neste ciclo nunca há); senão slug → tenant pelo slug. Em ambos os casos exige vitrine aberta. Retorna `Option<TenantId>`; ausente/fechada/pendente são indistinguíveis. Não há rota pública neste ciclo; o caso de uso é testado por teste de aplicação com fakes e por teste de integração PostgreSQL.
- **Justificativa**: FR-005/P2-02 pedem regras explícitas; a rota pública é P2-08.

## R12 — Permissões e papéis (clarificação)

- **Decisão**: novas permissões em `src/identity.rs`: `storefront.content.read`, `storefront.content.manage`, `storefront.settings.manage`. Matriz: `owner` e `administrator` → as três; `catalog_manager` → `storefront.content.read` e `storefront.content.manage`; `auditor` → `storefront.content.read`; demais papéis → nenhuma. Leitura de configurações/domínios exige `storefront.content.read`; escrita exige `storefront.settings.manage`. ADR-003 recebe nota de alteração apontando para o ADR-028.

## R13 — Auditoria

- **Decisão**: reutilizar `audit_events` via `record_audit_event_on_connection` (Identity) com novas ações e entidades na migration (CHECK) e em `AUDIT_ACTIONS`/`AUDIT_ENTITY_TYPES` (`src/identity/application.rs`) e na OpenAPI de identidade:
  - ações: `content.store_information.published`, `content.page.published`, `content.page.scheduled`, `content.page.unpublished`, `content.banner.published`, `content.banner.scheduled`, `content.banner.unpublished`, `storefront.collection.published`, `storefront.collection.unpublished`, `storefront.homepage.published`, `storefront.homepage.unpublished`, `storefront.settings.updated`, `storefront.domain.registered`, `storefront.domain.removed`;
  - entidades: `store_information`, `content_page`, `banner`, `collection`, `homepage`, `storefront_settings`, `store_domain` (para `store_information`, `homepage` e `storefront_settings`, `entity_id = tenant_id`).
  O evento é gravado na mesma transação da transição. Além do evento, a entidade guarda `published_at`/`published_by_user_id`.
- **Justificativa**: FR-012/SC-003 e padrão de cupons/limiares.

## R14 — Instantes no contrato HTTP

- **Decisão**: instantes de entrada e saída do contrato de conteúdo usam **segundos Unix (inteiro, UTC)**, como os cupons (`starts_at`/`expires_at`, ADR-010); limites aceitos iguais aos dos cupons. No banco ficam em `timestamptz`.
- **Justificativa**: o crate não tem biblioteca de data; o projeto já aceita segundos Unix como entrada de instante; evita nova dependência.
- **Alternativas**: RFC 3339 (exigiria parser novo ou dependência); misto (entrada Unix, saída texto) seria inconsistente dentro do mesmo contrato.

## R15 — Concorrência e idempotência

- **Decisão**:
  - Transições e edições bloqueiam a linha da entidade (`SELECT … FOR UPDATE`) na transação; publicações simultâneas resultam em um único estado final consistente, e a repetição sem mudança é no-op sem auditoria (idempotência natural pelo estado-alvo; sem `Idempotency-Key`).
  - Reordenação e inclusão de itens bloqueiam a linha da coleção/homepage; posições têm unicidade deferrable.
  - Criação de página/coleção: a unicidade do slug faz a repetição responder `409`; registro de domínio: unicidade global (`409`, inclusive sob registros simultâneos). Criação de banner e de seção não é idempotente: um retry pode criar um segundo item; isso fica documentado na OpenAPI e no ADR, e o item extra pode ser excluído (enquanto não publicado). Esta escolha mantém o padrão dos cadastros administrativos (cupons, produtos) que não usam `Idempotency-Key` em criação.
- **Justificativa**: constituição IV exige escopo e comportamento definidos; nenhum efeito externo ou financeiro envolvido.

## R16 — Limites de texto e validação de URL

- **Decisão**: limites do spec (Assumptions) no domínio, contados em caracteres Unicode. URL de destino do banner e links de redes sociais: `https://` com host válido, até 2.048 caracteres, ou (só no banner) caminho relativo iniciado por `/` sem `//` no início e sem caracteres de controle. E-mail de contato com a mesma validação básica da Identity; telefone: 8–20 caracteres `[0-9 +()-]`. Endereço: logradouro, número, complemento, bairro, cidade, UF (lista de 27 siglas), CEP (`NNNNN-NNN` ou 8 dígitos, normalizado) — todos opcionais, mas cidade e UF exigidas juntas. Redes sociais tipadas: `instagram_url`, `facebook_url`, `tiktok_url`, `whatsapp_url`, `youtube_url`.
- **Justificativa**: campos centrais tipados (FR-001); validação no backend.

## R17 — Testes

- **Decisão**: unitários de domínio em `tests/unit/content.rs` e `tests/unit/storefront.rs` (máquina de estados, vigência, validações, hostname, fuso, permutação); unitários de aplicação com fakes em `tests/unit/content/application.rs` e `tests/unit/storefront/application.rs` (permissões, `banner_image_required`, resolução, no-op idempotente); unitários de permissões em `tests/unit/identity.rs`; integração HTTP+PostgreSQL em `tests/integration/storefront_admin_api.rs` (novo alvo em `Cargo.toml`); constraints e isolamento em `tests/integration/migrations.rs`; fronteiras em `tests/integration/architecture_boundaries.rs`; OpenAPI em `docs/openapi-admin-storefront.yaml` validada por `scripts/validate-openapi.py`. Sem serviços externos: só PostgreSQL.
