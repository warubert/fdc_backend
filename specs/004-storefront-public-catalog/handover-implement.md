# Handover — implementação da Parte 2, Ciclo 3 (catálogo público e preço)

Você é o agente de implementação. Você **não vê** a conversa que produziu estes artefatos; tudo o que precisa está aqui e nos arquivos citados. Você é dono de toda a implementação: roda o implement, valida, roda o converge e repete até convergir.

## Objetivo

Implementar P2-11 a P2-15 do plano (`docs/backend_parte_2_loja.md`, Ciclo 3): publicação/retirada de produto na vitrine por API admin (Storefront, auditada), regra única de visibilidade (publicado **e** `active` no Catalog) aplicada ao novo catálogo público e à homepage/coleções já existentes, e as rotas públicas de categorias, lista de produtos (busca, filtros, ordenação, paginação limitada), detalhe com variantes/preço efetivo/fotos, fotos públicas servidas pelo backend com política de cache, e estado de compra lido do Inventory sem expor quantidade, com degradação conservadora. Resultado esperado: todas as tarefas de `tasks.md` marcadas `[X]`, todos os gates do CI verdes, ADR-030 e OpenAPI atualizados.

## Localização

- Raiz do repositório: `/home/will/projetos/fdc/fdc_backend`
- Branch atual: `feat/parte-2-ciclo-3-catalogo-publico` (criada de `origin/main`; não troque de branch)
- `FEATURE_DIR`: `specs/004-storefront-public-catalog/`
  - `spec.md` (requisitos FR-001–FR-025, SC-001–SC-006, seção Clarifications)
  - `plan.md` (estrutura de arquivos e design)
  - `research.md` (decisões R1–R14)
  - `data-model.md` (tabela, tipos, campos com restrições)
  - `contracts/admin-product-publication.md`, `contracts/public-catalog-api.md`
  - `quickstart.md` (cenários de validação)
  - `tasks.md` (T001–T043, em ordem)
  - `decisoes-autonomas.md` (decisões já tomadas; acrescente as suas)

## Comandos speckit

Leia cada arquivo **inteiro** e siga-o à risca (são instruções, não skills do Claude Code; execute os scripts de `.specify/scripts/` que eles mandarem; não existe `.specify/extensions.yml`, então não há hooks):

- implement: `/home/will/projetos/fdc/fdc_backend/.github/skills/speckit-implement/SKILL.md`
- converge: `/home/will/projetos/fdc/fdc_backend/.github/skills/speckit-converge/SKILL.md`

Onde esses comandos mandarem perguntar algo ao usuário ou pedir confirmação, aplique a seção **Autonomia** abaixo. Se o implement pedir para conferir checklists em `checklists/`, o `requirements.md` está todo marcado.

## Fluxo obrigatório

1. Rode o `implement`: execute as tarefas de `tasks.md` em ordem e marque-as `[X]` ao concluir.
2. Rode os testes e gates do projeto e corrija o que falhar.
3. Rode o `converge`.
4. Se o converge anexou tarefas ou algum gate falhou, volte ao passo 1 (implement sobre as tarefas pendentes). Registre uma linha por rodada no relatório: `Converge rodada N: X tarefas anexadas`.
5. Termine quando o converge reportar **Converged** e todos os gates passarem na mesma rodada, ou ao atingir o limite do passo 6.
6. No máximo 4 rodadas de converge. Se o converge anexar tarefas equivalentes às da rodada anterior por 2 rodadas seguidas, ou se o limite for atingido, escolha uma resolução definitiva, registre-a e encerre com o relatório indicando o que ficou pendente.

## Autonomia

Não pergunte nada ao usuário nem pare para pedir decisão. Decida pela opção mais conservadora e coerente com a documentação, a constituição, os ADRs, o spec e as decisões existentes, e registre cada decisão em `specs/004-storefront-public-catalog/decisoes-autonomas.md` (fase, contexto, opções, escolha, justificativa). Só encerre sem convergir diante de um bloqueio externo impossível de contornar (serviço indisponível, credencial ausente, ferramenta que não pode ser instalada). Nesse caso, faça tudo o que for possível e descreva o bloqueio no relatório.

## Regras do projeto que não podem ser violadas

Fontes: `AGENTS.md` (canônico; `CLAUDE.md` aponta para ele), `.specify/memory/constitution.md`, `docs/arquitetura_plano.md` (§5.2, §5.3, §6, §8.1), ADRs `docs/decisions/ADR-027-simplificacao-do-modelo.md`, `ADR-028-conteudo-e-identidade-publica-da-vitrine.md`, `ADR-029-midia-e-leitura-publica-da-vitrine.md`, `ADR-016-…` (códigos de erro), `ADR-003-…` (permissões). Resumo:

- **TDD Red-Green-Refactor obrigatório**: antes de cada mudança de implementação, escreva/adapte o teste, rode-o e confirme que falha pelo motivo esperado; implemente o mínimo; rode de novo; refatore. Não implemente comportamento antes de ver a falha.
- **Organização dos testes**: todo código de teste em `tests/`; unitários em `tests/unit/` espelhando `src/`, ligados por `#[cfg(test)] #[path = "../tests/unit/…"] mod tests;` no arquivo de origem (sem corpo de teste inline em `src/`); integração em `tests/integration/` registrada como `[[test]]` no `Cargo.toml` quando em subdiretório (os alvos `storefront_admin_api`, `storefront_public_api`, `migrations`, `architecture_boundaries` já existem).
- **Arquitetura**: domínio sem Axum/SQLx/HTTP; casos de uso no application; SQL no infrastructure; handlers finos. **Um contexto não lê tabelas de outro**: o Storefront usa adapters `pub(crate) …_on_connection` de `catalog::infrastructure` (recebendo os IDs publicados como parâmetro) e uma porta própria `VariantAvailabilityReader` implementada por `PgInventoryRepository` (padrão do `VariantStockReader` existente). O Catalog nunca referencia `storefront_product_publications`.
- **Multi-tenancy**: toda consulta com `tenant_id`; tenant público só pelo `StorefrontResolver` (slug, vitrine aberta); FK composta `(tenant_id, product_id)`; nenhum ID de tenant vindo do cliente.
- **Segurança**: respostas públicas sem custo, margem, componentes de custo, materiais, fornecedor, quantidade/saldo, chave de storage, ID de tenant, status administrativo ou ator; erros sem SQL/stack; logs sem dados sensíveis. Rotas admin: sessão + permissão (`storefront.content.manage` para publicar/retirar, `storefront.content.read` para consultar).
- **Dinheiro**: `rust_decimal`, nunca `f32/f64`; contrato `{"amount":"59.90","currency":"BRL"}`.
- **Transações curtas**, nenhuma chamada de storage dentro de transação; publicação atômica (`INSERT … ON CONFLICT DO NOTHING` / `DELETE … RETURNING`) com auditoria só em mudança efetiva; `FOR SHARE` na linha do produto ao publicar.
- **Sem `unwrap()/expect()/panic!`** em caminhos de entrada, banco, rede, configuração.
- **Sem dependências novas** e sem atualizar toolchain; `unaccent` é extensão do PostgreSQL.
- **Imagens de contêiner**: não altere as do Compose/CI.
- **SeaweedFS local**: se testes de foto responderem 503 inesperado, pode ser falta de volumes por buckets de teste órfãos; confira com `weed shell` (`s3.bucket.list`) e apague só buckets de teste criados pelos testes (`fdc-*` temporários), nunca `fdc-local`. Garanta que o teste novo de fotos limpe seu bucket mesmo em falha (rodar o fluxo em task separada, como os testes de foto existentes).

## Decisões do clarify (spec, Clarifications)

1. Migration **sem backfill**: nenhum produto nasce publicado; homepage/coleções omitem produtos até a publicação.
2. Foto pública do produto: `Cache-Control: public, max-age=60`. Foto de variante: `public, max-age=31536000, immutable`.
3. Falha/timeout da disponibilidade: `200` com variantes/produto `unavailable` e `Cache-Control: no-store`; só dois estados (`purchasable`/`unavailable`).
4. Categorias públicas: só as com produto visível (direto ou em descendente) e seus ancestrais.
5. Filtro por categoria inclui subcategorias descendentes.

## Restrições vindas do plan/analyze (ver `decisoes-autonomas.md` D1–D13 e `research.md`)

- Tabela `storefront_product_publications` (migration `0039`), linha só enquanto publicado; retirada remove a linha; histórico na auditoria (`storefront.product.published` / `storefront.product.unpublished`).
- Publicar exige produto `active`; `409 product_not_publishable` para `draft`/`archived`; publicar repetido = no-op `200` sem auditoria; retirar não publicado = `409 invalid_transition`; produto ausente/outra loja = `404`.
- Rotas admin: `GET /api/v1/admin/storefront/products`, `GET …/products/{product_id}`, `POST …/products/{product_id}/publish`, `POST …/products/{product_id}/unpublish`.
- Rotas públicas (`/api/v1/public/stores/{store_slug}`): `GET /categories`, `GET /products`, `GET /products/{product_slug}`, `GET /products/{product_slug}/photo`, `GET /variant-photos/{photo_id}`.
- Lista: `limit` 1–48 (24), `offset` 0–10000, `q` 2–100 (sem controle; `%`, `_`, `\` literais; `unaccent(lower(...))`), `category` `^[a-z0-9-]{1,80}$`, preços ≥ 0, ≤ 2 casas, ≤ 99999999.99, `min ≤ max`, `available_only`, `sort` ∈ {`newest` (padrão, `published_at DESC`), `name_asc`, `price_asc`, `price_desc`} (preço mínimo), desempate `product_id ASC`; inválido → `422 validation_error`; parâmetros desconhecidos ignorados.
- Filtro de disponibilidade/preço, ordenação e paginação em memória sobre candidatos lidos em snapshot `REPEATABLE READ READ ONLY`; disponibilidade fora do snapshot com `tokio::time::timeout(2s)`.
- Slug público de produto: trim/lowercase, `^[a-z0-9-]{1,255}$`, senão `404` sem banco.
- Até a US4, `purchase_state` sai sempre `unavailable`.
- JSON de catálogo com `public, max-age=60` (ou `no-store` se degradado); erros `no-store`.
- Testes do Ciclo 2 que assumiam "elegível = active" devem publicar os produtos no arranjo, sem enfraquecer asserções.

## Validação obrigatória

Ambiente de teste: PostgreSQL e SeaweedFS do Compose (`docker compose up -d postgres seaweedfs`), base dedicada (nunca a principal), variáveis de `.env.example`:

```bash
export TEST_DATABASE_URL=postgres://DB_USER:DB_PASSWORD@127.0.0.1:5432/fdc_backend_test   # ver .env.example/README para usuário/senha
export DATABASE_URL=$TEST_DATABASE_URL
```

Gates do CI (todos, na mesma rodada final):

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo check --locked
cargo test --locked
cargo audit                      # se ausente: cargo install cargo-audit --version 0.23.0 --locked
python scripts/validate-openapi.py   # deps de scripts/requirements-openapi.txt em venv FORA do repositório
```

Testes `--ignored` do workflow `.github/workflows/ci.yml` (rode todos os que o workflow roda, inclusive o novo):

```bash
TEST_S3_ENDPOINT=http://127.0.0.1:8333 \
TEST_S3_ACCESS_KEY_ID=fdc-local-access-key \
TEST_S3_SECRET_ACCESS_KEY=fdc-local-secret-key \
cargo test --locked --test storefront_public_api public_catalog_photos_are_served_from_object_storage -- --ignored
```

Rode primeiro o teste mais estreito do trecho alterado, depois os gates.

## Limites

- Não sair do escopo de `spec.md`/`tasks.md` (sem reserva de estoque, carrinho, promoções, rate limit, rota por domínio, frontend, pagamento).
- **Não fazer commit, push nem criar/trocar branch.**
- Não remover, pular nem enfraquecer testes.
- Não alterar `.specify/memory/constitution.md`.
- Marcar `[x]` P2-11..P2-15 em `docs/backend_parte_2_loja.md` só depois de todos os testes e gates passarem (T042).

## Formato do relatório final

1. Número de rodadas de implement/converge (com as linhas `Converge rodada N: X tarefas anexadas`).
2. Tarefas concluídas (IDs).
3. Tarefas pendentes e o motivo.
4. Arquivos alterados/criados.
5. Migrations.
6. Cada comando de validação executado na última rodada, com o resultado real (passou/falhou, contagem de testes quando houver).
7. Decisões registradas em `decisoes-autonomas.md` por você (resumo).
8. Bloqueios externos, se houver.
