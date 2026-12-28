# Decisões autônomas — Parte 2, Ciclo 1 (conteúdo e edição da vitrine)

Decisões tomadas sem consulta ao usuário depois da etapa de clarificação. Formato: fase, contexto, opções, escolha, justificativa.

## D1 — Plan: modelo rascunho/publicado em linhas de versão

- **Contexto**: FR-013 exige separar rascunho e publicado sem JSON genérico.
- **Opções**: colunas `published_*` duplicadas; tabela de versões com `version_kind`; histórico completo.
- **Escolha**: linhas tipadas `version_kind IN ('draft','published')` (research R2).
- **Justificativa**: menos duplicação, consulta pública simples, sem histórico fora do escopo.

## D2 — Plan: slug de página e de coleção travado fora de `draft`

- **Contexto**: slug é a URL pública; editar rascunho não pode mudar o publicado (FR-013).
- **Opções**: slug versionado; slug livre; slug editável só em `draft`.
- **Escolha**: só em `draft`; senão `409 page_slug_locked`/`collection_slug_locked` (R5). Spec FR-008/FR-015 atualizados.
- **Justificativa**: evita quebra silenciosa de links com o modelo mais simples.

## D3 — Plan: coleções com estado `draft`/`published` e edição direta

- **Contexto**: o Ciclo 2 (P2-09) precisa saber se uma coleção é pública; o spec não definia estado de coleção.
- **Opções**: sem estado (visível via homepage); estado com versão separada; estado com edição direta.
- **Escolha**: estado `draft`/`published` com publicação/retirada auditadas e edição direta dos itens (R6). Spec FR-015 e US3 atualizados.
- **Justificativa**: menor modelo que permite ao Ciclo 2 decidir visibilidade sem antecipar versões de itens.

## D4 — Plan: exclusão de coleção bloqueada por qualquer seção

- **Contexto**: o spec citava só seção publicada.
- **Escolha**: FK `NO ACTION` de qualquer seção (rascunho ou publicada) → `409 collection_in_use` (R8). Spec US3.7 atualizado.
- **Justificativa**: mais conservador; impede publicar homepage com referência quebrada.

## D5 — Plan: referência ao Catalog por FK composta + adapter explícito

- **Escolha**: FK `(tenant_id, product_id) → catalog_products` com `ON DELETE NO ACTION` e validação por `product_exists_on_connection` no Catalog (R7).
- **Justificativa**: mesmo padrão do Inventory com `catalog_variants`; integridade no banco sem SQL do Storefront em tabela do Catalog.

## D6 — Plan: instantes do contrato em segundos Unix

- **Opções**: RFC 3339 (parser/dependência nova); segundos Unix (precedente dos cupons).
- **Escolha**: segundos Unix na entrada e na saída do contrato de conteúdo (R14).
- **Justificativa**: sem dependência nova, consistente com o contrato de cupons.

## D7 — Plan: vitrine fechada por padrão, fusos brasileiros e limite de 5 domínios

- **Escolha**: sem configuração = vitrine fechada, BRL, `America/Sao_Paulo`; fuso validado por lista fechada de fusos IANA brasileiros; até 5 domínios por loja (R10). Spec FR-003 e Edge Cases atualizados.
- **Justificativa**: nada público até o lojista abrir; sem dependência de base de fusos; limite evita abuso.

## D8 — Plan: idempotência por estado-alvo; criação de banner/seção não idempotente

- **Escolha**: publicar/agendar/retirar repetidos sem mudança são no-op sem auditoria; páginas/coleções/domínios protegidos pela unicidade; criação de banner e de seção sem `Idempotency-Key`, documentado (R15). Spec Edge Cases atualizado.
- **Justificativa**: segue o padrão dos cadastros administrativos (cupons, produtos); sem efeito financeiro ou externo.

## D9 — Plan: posições de banner e seções tipadas

- **Escolha**: `placement IN ('home_hero','home_secondary')`; seções `hero_banners`, `featured_collection`, `featured_products`, `text`; lista de posições duplicada no Storefront com teste de igualdade, sem dependência de domínio entre contextos (R8, R9).
- **Justificativa**: tipos fechados exigidos por P2-01; fronteira entre Content e Storefront preservada.

## D10 — Plan: autoria por FK para `users`

- **Escolha**: colunas `*_by_user_id` referenciam `users(id) ON DELETE RESTRICT`, como `audit_events`.
- **Justificativa**: preserva autoria após remoção de membership (Ciclo 14).

## D11 — Analyze: FKs cross-context com `NO ACTION`, não `RESTRICT`

- **Contexto**: rodada 1; FKs `RESTRICT` para `catalog_products` e entre coleção e seção fariam falhar a remoção do tenant em cascata (problema já corrigido pela migration 0024).
- **Escolha**: `ON DELETE NO ACTION` (verificação no fim do comando) e teste de remoção do tenant em T004.
- **Justificativa**: mantém a recusa de exclusões isoladas e o padrão da migration 0024.

## D12 — Analyze: limite de 5 domínios serializado por advisory lock

- **Contexto**: rodada 1; estratégia de bloqueio ambígua (linha de configurações pode não existir).
- **Escolha**: `pg_advisory_xact_lock` por tenant na transação de registro.
- **Justificativa**: não cria linha de configurações implícita e serializa contagem + inserção.

## D13 — Analyze: republicar/reagendar e retirada de `draft` uniformes

- **Contexto**: rodadas 2 e 3; FR-010 não previa republicar/reagendar, e coleções tratavam retirada repetida como no-op enquanto páginas e homepage respondiam `409`.
- **Escolha**: republicar/reagendar sem mudança = no-op sem auditoria; com mudança = transição auditada; retirar item em `draft` = `409 invalid_transition` em páginas, banners, coleções e homepage.
- **Justificativa**: uma única regra de idempotência por estado-alvo para todos os recursos publicáveis.

## Resumo do analyze

- Rodada 1: 7 itens (0 CRITICAL / 2 HIGH / 4 MEDIUM / 1 LOW) → corrigidos.
- Rodada 2: 3 itens (0/0/1/2) → corrigidos.
- Rodada 3: 1 item (0/0/1/0) → corrigido. Nenhum LOW pendente.

## D14 — Implement: contagem de permissões no teste existente

- **Contexto**: `simplification_removes_production_manager_and_keeps_previous_matrix` fixava o número de permissões por papel.
- **Opções**: manter e falhar; remover o teste; atualizar as contagens.
- **Escolha**: atualizar só as contagens (19, 18, 5 e 10).
- **Justificativa**: o teste continua protegendo a matriz; nada foi enfraquecido.

## D15 — Implement: formato do item da listagem de coleções

- **Contexto**: o contrato cita `CollectionSummary` sem defini-lo.
- **Opções**: lista completa de produtos; sem produtos; contagem.
- **Escolha**: os campos da coleção com `product_count` no lugar de `product_ids`.
- **Justificativa**: listagem leve (até 100 coleções de 200 produtos) e útil ao painel.

## D16 — Implement: quebras de linha em descrições

- **Contexto**: descrição da loja, descrição de coleção e subtítulo de banner.
- **Opções**: só uma linha; aceitar várias.
- **Escolha**: aceitar `\n`, `\r` e tabulação nesses três campos; títulos, nomes e SEO seguem de uma linha.
- **Justificativa**: descrições com parágrafos são entrada normal; demais caracteres de controle continuam recusados.

## D17 — Implement: fake de identidade compartilhado

- **Contexto**: os testes de aplicação de `content` e `storefront` precisam do mesmo fake; incluí-lo nos dois falha no clippy (`duplicate_mod`).
- **Opções**: duplicar o fake; `allow` do lint; declarar uma vez.
- **Escolha**: `tests/unit/support/fake_identity.rs`, declarado em `src/lib.rs` só com `#[cfg(test)] #[path]`.
- **Justificativa**: segue a regra de testes em `tests/` sem duplicação nem supressão de lint.

## D18 — Implement: exclusão de coleção publicada sem evento de auditoria

- **Contexto**: R13 não lista ação de exclusão.
- **Opções**: criar ação nova; exigir retirada antes; manter.
- **Escolha**: manter o contrato: exclusão permitida (se não referenciada) e sem auditoria.
- **Justificativa**: não ampliar o escopo nem o CHECK de auditoria além do aprovado; reavaliar quando houver leitura pública (Ciclo 2).

## D19 — Implement: banner sem imagem com período inválido

- **Contexto**: agendamento de banner pode violar as duas regras.
- **Opções**: 422 do período; 409 da imagem.
- **Escolha**: 409 `banner_image_required` primeiro.
- **Justificativa**: neste ciclo nenhum banner é agendável, com qualquer período.

## D20 — Converge: identificador de caminho malformado

- **Contexto**: as rotas novas respondiam `400` em texto puro a um ID que não é UUID, fora do formato comum exigido por FR-024.
- **Opções**: manter o comportamento das demais rotas do projeto; responder `404`; responder `422 validation_error`.
- **Escolha**: `422 validation_error` nas rotas `/admin/storefront/*`, depois da autenticação.
- **Justificativa**: o contrato já lista `422` como erro comum a todas as rotas; as rotas de outros contextos não foram alteradas (fora do escopo).
