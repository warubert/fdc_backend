# Decisões autônomas — 004-storefront-public-catalog

Decisões tomadas sem consulta ao usuário depois do clarify (fase, contexto, opções, escolha, justificativa).

## D0 — Fase 1 (pré-clarify, informada ao usuário): branch do ciclo
- Contexto: AGENTS.md exige uma branch por ciclo a partir de `origin/main`; o Spec Kit não tem hook de branch.
- Escolha: `feat/parte-2-ciclo-3-catalogo-publico` criada de `origin/main` (628f0f5, contém o Ciclo 2), sem upstream configurado.

## D1 — Plan: dono e forma da publicação
- Opções: coluna no Catalog; linha permanente com status; linha só enquanto publicado.
- Escolha: tabela do Storefront `storefront_product_publications`, linha só enquanto publicado; histórico na auditoria.
- Justificativa: arquitetura §5.3/§6 (Storefront dono da publicação); menos estado redundante.

## D2 — Plan: regra de publicabilidade = produto `active`
- Opções: revalidar variantes/preços no Storefront; confiar na invariante de ativação do Catalog.
- Escolha: exigir `active` (com `FOR SHARE` na linha do produto); `409 product_not_publishable` para `draft`/`archived`.
- Justificativa: ADR-027 já garante variante ativa com preço efetivo em produto `active`; evita duplicar regra.

## D3 — Plan: permissões sem novidade
- Escolha: publicar/retirar com `storefront.content.manage`; consultar com `storefront.content.read`.
- Justificativa: ADR-028 já cobre a vitrine; evita alterar a matriz do ADR-003.

## D4 — Plan: rotas admin `POST …/publish` e `…/unpublish`, `GET /products` (só publicados) e `GET /products/{id}`
- Justificativa: mesma convenção das coleções/páginas; o Catalog não passa a conhecer publicação.

## D5 — Plan: filtragem/ordenação/paginação em memória sobre candidatos
- Opções: SQL único cruzando Storefront, Catalog e Inventory; view materializada; memória.
- Escolha: busca e categoria no SQL do Catalog; disponibilidade, preço, ordenação e paginação na aplicação.
- Justificativa: o filtro "somente compráveis" depende do Inventory antes de paginar; respeita fronteiras; escala do MVP (centenas/milhares por loja). Revisão de escala registrada no ADR-030.

## D6 — Plan: parâmetros e limites da lista pública
- Escolha: `limit` 1–48 (padrão 24), `offset` 0–10 000, `q` 2–100, preço ≤ 99999999.99 com ≤ 2 casas, `category` `^[a-z0-9-]{1,80}$`; parâmetros desconhecidos ignorados (como as rotas públicas do Ciclo 2).
- Justificativa: limites explícitos (aceite P2-14) e coerentes com páginas de vitrine.

## D7 — Plan: semântica das ordenações
- Escolha: `newest` = publicação mais recente na vitrine (`published_at DESC`); `price_asc`/`price_desc` pelo preço mínimo ("a partir de"); `name_asc` por nome em minúsculas; desempate `product_id ASC`.
- Justificativa: "novidades" na loja é o que foi publicado por último; preço mínimo é o exibido na lista.

## D8 — Plan: disponibilidade com timeout de 2 s
- Escolha: porta `VariantAvailabilityReader` (Storefront) implementada pelo Inventory, fora do snapshot, com `tokio::time::timeout(2s)`; degradação → todas `unavailable`, `no-store`, `available_only` → lista vazia.
- Justificativa: clarify Q3; impede que a falha do Inventory derrube a leitura do catálogo.

## D9 — Plan: busca sem acento com `unaccent`
- Opções: crate de normalização Unicode (dependência nova); full-text; `unaccent`.
- Escolha: extensão `unaccent` criada na migration 0039; `LIKE` com `%`, `_`, `\` escapados.
- Justificativa: sem dependência Rust nova; extensão trusted presente na imagem oficial do PostgreSQL usada no Compose/CI.

## D10 — Plan: foto da lista e ordem das variantes
- Escolha: foto da lista = foto do produto ou, sem ela, foto principal da variante ativa mais antiga com foto; variantes no detalhe por `created_at ASC, id ASC`; categorias por `lower(name), id`.
- Justificativa: ordem estável e previsível sem campo novo de ordenação no Catalog.

## D11 — Plan: formato do dinheiro
- Escolha: `{"amount": "59.90", "currency": "BRL"}`, string com duas casas; lista com `price_range {min, max}`.
- Justificativa: constituição IV; mesmo formato textual do contrato admin.

## D12 — Plan: slug público de produto
- Escolha: `^[a-z0-9-]{1,255}$` após trim/lowercase; fora → 404 sem banco.
- Justificativa: o Catalog gera slugs com `slugify` (`[a-z0-9-]`); padrão de validação do ADR-029.

## D13 — Analyze (3 rodadas)
- Rodada 1: 1 HIGH (citações de campos do data-model só em tarefas de teste) e 5 MEDIUM (FR-001 falava em "ator da última mudança" mas o desenho apaga a linha ao retirar; regra da foto da lista divergente; curingas "literal ou rejeitado"; T029 com local ambíguo; T008 com asserção vaga) + 3 LOW. Escolha: spec passa a dizer que a retirada remove o registro e o histórico fica na auditoria; foto da lista = foto principal da variante ativa mais antiga com foto; curingas sempre literais e caractere de controle rejeitado; T029 em `storefront_public_api.rs`; T008 com dois estados finais aceitáveis.
- Rodada 2: 1 MEDIUM — estado de compra antes da US4 indefinido. Escolha: `unavailable` (conservador) até a US4.
- Rodada 3: zero CRITICAL/HIGH/MEDIUM; nenhum LOW pendente.

## D14 — Implement: restrições de auditoria na migration 0039
- Contexto: `audit_events` limita ações e tipos de entidade por CHECK, e a API de auditoria também (`src/identity/application.rs`, OpenAPI de identidade); o plano não citava.
- Escolha: acrescentar `storefront.product.published`/`unpublished` e o tipo `product` na migration, no código e no OpenAPI.

## D15 — Implement: `unaccent` em `public` e busca por `strpos`
- Opções: `LIKE … ESCAPE` com escape no Rust (R8); `strpos` de texto literal.
- Escolha: `CREATE EXTENSION … WITH SCHEMA public`, chamada `public.unaccent`, e `strpos`.
- Justificativa: a extensão precisa valer em qualquer `search_path` (testes com schema isolado); `unaccent` pode gerar `%`/`_` a partir de outros caracteres depois do escape, e `strpos` não tem curingas. O teste unitário de T032 verifica que o termo passa literal.

## D16 — Implement: instante da publicação é o do banco
- Contexto: o relógio do serviço tem precisão de segundos; `newest` ficaria empatado (desempate por ID) em publicações do mesmo segundo.
- Escolha: `published_at DEFAULT now()` (data-model); o contrato continua em segundos Unix. Altera a frase de R3 sobre o relógio do serviço.

## D17 — Implement: ordenação por nome sem acentos
- Contexto: D7 previa `lower(name)`; em ordem de bytes, "Água" viria depois de "Zebra".
- Escolha: ordenar por `unaccent(lower(name))`, a mesma normalização da busca.

## D18 — Implement: padrão de `limit` da lista admin
- Contexto: o contrato diz "padrão 25", mas as outras listas da vitrine usam 50.
- Escolha: seguir o contrato (25, como Catalog), mantendo máximo 100 e `offset` até 10000.

## D19 — Implement: cenários de teste ajustados ao schema
- `inventory_stock_balances` proíbe saldo negativo e há um só local por loja: T028/T029 cobrem saldo positivo, zero e ausente (negativo não é representável; a porta devolve só o conjunto com soma > 0).
- O tempo limite é configurável no serviço (`with_availability_timeout`) em vez de `tokio::time::pause`, que exigiria a feature `test-util`.
- A ordem `created_at, id` das variantes é do SQL do adapter; o teste HTTP a verifica e o unitário confirma que o serviço a preserva.

## D20 — Implement: republicar produto publicado que deixou de ser `active`
- Escolha: `409 product_not_publishable` (o status é conferido antes do no-op), coerente com FR-002.

## D21 — Implement: SeaweedFS local sem volumes livres
- Contexto: o SeaweedFS do Compose estava com 11/11 volumes ocupados (`_meta` e `fdc-local`), e uploads para bucket novo respondiam 503. Os buckets de teste órfãos encontrados não ocupavam volumes.
- Escolha: não alterar o SeaweedFS do Compose nem seus dados; rodar os testes `--ignored` com S3 em um contêiner temporário próprio (`fdc-verify-seaweedfs`, mesma imagem, porta 8334), removido ao final.

## D22 — Revisão: preço e "somente compráveis" na mesma variante
- Contexto: `/code-review` mostrou que, com `available_only` e faixa de preço, um produto aparecia quando a variante na faixa estava esgotada e a comprável estava fora dela. FR-020 não decidia.
- Opções: manter os filtros independentes e documentar; exigir uma variante na faixa e comprável.
- Escolha: exigir a mesma variante, que é o que o comprador espera do filtro. Teste unitário em `candidates_are_filtered_and_sorted_before_pagination`; ADR-030 e OpenAPI atualizados.

## D23 — Revisão: sem limite de tamanho para slugs públicos (substitui parte de D6 e R13)
- Contexto: o Catalog não limita nome nem slug; os limites de 80 bytes (categoria, `422`) e 255 bytes (produto, `404`) escondiam itens listados publicamente.
- Opções: limitar no Catalog (fora do escopo, Parte 1); retirar os limites públicos.
- Escolha: validar só o formato `[a-z0-9-]`, sem limite próprio; o tamanho fica limitado pela URL do servidor HTTP e a consulta é por índice.

## D24 — Revisão: `unaccent` fora de `public` faz a migration falhar
- Contexto: com a extensão já instalada em outro schema, `CREATE EXTENSION IF NOT EXISTS` não fazia nada e `public.unaccent` falhava em toda listagem (503).
- Opções: mover a extensão na migration; recusar com mensagem clara.
- Escolha: recusar (bloco `DO` com `RAISE EXCEPTION` e dica de `ALTER EXTENSION … SET SCHEMA public`), sem mover algo que outro uso pode depender. Teste de migration em transação desfeita. Como a 0039 ainda não foi commitada, o checksum registrado na base local `fdc_backend_test` foi atualizado; a base `fdc_backend` não tinha a 0039.

## D25 — Revisão: leituras públicas conferem só as publicações pedidas
- Contexto: detalhe, fotos, homepage e coleções liam todas as publicações da loja a cada requisição.
- Escolha: novos adapters do Catalog (`active_product_id_by_slug_on_connection`, `variant_photo_product_id_on_connection`) e `published_among` no Storefront, com `product_id = ANY($2)`. Lista e categorias continuam lendo todas, como o ADR-030 já justifica. Coberto pelos testes de integração existentes (refatoração sem mudança de contrato).

## D26 — Revisão: publicar e retirar o mesmo produto se serializam
- Contexto: com `FOR SHARE`, uma publicação que caía no `ON CONFLICT` podia reler a linha depois de uma retirada concorrente e responder `200` com `published: false`.
- Escolha: o adapter `product_status_on_connection` passa a usar `FOR NO KEY UPDATE` (exclusivo entre publicar/retirar, compatível com FKs). O teste de estresse `publishing_while_unpublishing_never_reports_an_unpublished_success` não reproduziu a corrida antes da correção (janela de microssegundos); fica como proteção de regressão.
