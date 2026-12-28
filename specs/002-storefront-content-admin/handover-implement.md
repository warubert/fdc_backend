# Handover — implementação da Parte 2, Ciclo 1 (conteúdo e edição da vitrine)

Você é o agente de implementação desta feature e **não vê a conversa que a planejou**. Este documento é autossuficiente. Você é dono de toda a implementação: roda o `implement`, valida, roda o `converge` e repete até convergir.

## Objetivo

Implementar P2-01 a P2-05 do plano `docs/backend_parte_2_loja.md` (Ciclo 1): ADR-028 do modelo de conteúdo e da identidade pública da loja; os contextos `content` (informações da loja, páginas e banners com `draft`/`published`/`scheduled`) e `storefront` (configurações públicas, domínios `pending`, coleções de merchandising, homepage com seções tipadas e resolução pública por slug); e a API administrativa `/api/v1/admin/storefront/*` com permissões novas, auditoria de publicação, OpenAPI e testes de domínio, aplicação, PostgreSQL e HTTP. Resultado esperado: todas as tarefas de `tasks.md` marcadas `[X]`, gates do CI passando e o gate do ciclo atendido ("conteúdo pode ser preparado e publicado por API, sem editar tabelas de outros contextos").

## Localização

- Raiz do repositório: `/home/will/projetos/fdc/fdc_backend`
- Branch atual (já criada a partir de `origin/main`, sem upstream): `feat/parte-2-ciclo-1-conteudo-vitrine`
- `FEATURE_DIR`: `/home/will/projetos/fdc/fdc_backend/specs/002-storefront-content-admin`
  - `spec.md` — requisitos, histórias, clarificações
  - `plan.md` — estrutura, arquivos, notas de desenho
  - `tasks.md` — 46 tarefas em ordem (TDD)
  - `research.md` — decisões R1–R17
  - `data-model.md` — tabelas, campos, constraints, máquina de estados (fonte canônica de campos)
  - `contracts/admin-storefront-api.md` — rotas, permissões, payloads, códigos de erro
  - `quickstart.md` — comandos de validação por cenário
  - `decisoes-autonomas.md` — decisões já tomadas (D1–D13); acrescente as suas
- `.specify/feature.json` já aponta para `specs/002-storefront-content-admin`.

## Comandos speckit

Leia cada arquivo **inteiro** e siga-o à risca (os scripts referenciados ficam em `.specify/scripts/bash/`; não há `.specify/extensions.yml`, então não há hooks):

- implement: `/home/will/projetos/fdc/fdc_backend/.github/skills/speckit-implement/SKILL.md`
- converge: `/home/will/projetos/fdc/fdc_backend/.github/skills/speckit-converge/SKILL.md`

Quando um comando mandar perguntar algo ao usuário ou pedir confirmação, aplique a seção **Autonomia** abaixo. Se um comando sugerir commit, não faça (ver **Limites**).

## Fluxo obrigatório

1. Rode o `implement`: execute as tarefas de `tasks.md` em ordem e marque-as `[X]` ao concluir.
2. Rode os testes e gates do projeto e corrija o que falhar.
3. Rode o `converge`.
4. Se o converge anexou tarefas ou algum gate falhou, volte ao passo 1 (implement sobre as tarefas pendentes). Registre uma linha por rodada no relatório: `Converge rodada N: X tarefas anexadas`.
5. Termine quando o converge reportar **Converged** e todos os gates passarem na mesma rodada, ou ao atingir o limite do passo 6.
6. No máximo 4 rodadas de converge. Se o converge anexar tarefas equivalentes às da rodada anterior por 2 rodadas seguidas, ou se o limite for atingido, escolha uma resolução definitiva, registre-a e encerre com o relatório indicando o que ficou pendente.

## Autonomia

Não pergunte nada ao usuário nem pare para pedir decisão. Decida pela opção mais conservadora e coerente com a documentação, a constituição, os ADRs, o spec e as decisões existentes, e registre cada decisão em `decisoes-autonomas.md` (fase, contexto, opções, escolha, justificativa), continuando a numeração (D14, D15…). Só encerre sem convergir diante de um bloqueio externo impossível de contornar (serviço indisponível, credencial ausente, ferramenta que não pode ser instalada). Nesse caso, faça tudo o que for possível e descreva o bloqueio no relatório.

## Regras do projeto que não podem ser violadas

Fontes: `AGENTS.md` (canônico; `CLAUDE.md` aponta para ele), `.specify/memory/constitution.md`, `docs/arquitetura_plano.md` (§3, §4, §5.2–§5.4), ADRs em `docs/decisions/` — especialmente ADR-003 (permissões/auditoria), ADR-010 (cupons: instantes em segundos Unix), ADR-015 (paginação, segurança), ADR-016 (códigos de erro refinados via `ApiError::refined`), ADR-027 (modelo simplificado de produto/variante).

- **TDD Red-Green-Refactor obrigatório**: escreva/adapte o teste, rode e confirme que falha pelo motivo esperado, implemente o mínimo, rode de novo, refatore. Não implemente comportamento antes de ver o teste falhar.
- **Organização dos testes**: todo código de teste em `tests/`. Unitários em `tests/unit/` espelhando `src/`; em `src/` só `#[cfg(test)] #[path = "../tests/unit/<...>.rs"] mod tests;` (veja `src/promotions.rs` e `src/application.rs`). Integração em `tests/integration/` com `[[test]]` explícito no `Cargo.toml`. Sem cópias duplicadas.
- **Arquitetura**: domínio sem Axum/SQLx/HTTP/DTO; aplicação com casos de uso, autorização (`IdentityService::require_permission`) e portas; infraestrutura com SQLx; handlers finos. Siga o padrão de `src/promotions*` e `src/presentation/promotions.rs`. Um contexto não lê/escreve tabelas privadas de outro: use os adapters `product_exists_on_connection` (Catalog), `tenant_slug_on_connection`/`tenant_id_by_slug_on_connection` (Identity) e `record_audit_event_on_connection` (Identity). Sem `GenericRepository`, sem traits por struct.
- **Rust**: sem `unwrap()`/`expect()`/`panic!` em caminhos de entrada, banco, rede ou configuração; erros tipados com `thiserror`; nada de `sqlx::Transaction` fora da infraestrutura; nenhuma dependência nova (o plano foi desenhado sem crate de data — instantes em segundos Unix; fusos por lista fechada).
- **Multi-tenancy**: `tenant_id` em toda tabela de negócio; tenant sempre da sessão; FKs compostas `(tenant_id, id)`; FKs sem cascata com `NO ACTION` (nunca `RESTRICT`, ver migration 0024); índices com `tenant_id`; recurso de outro tenant responde igual a inexistente.
- **Segurança/contrato**: rotas em `/api/v1/admin/storefront/*`; erros no formato comum; não revelar dados cross-tenant (ex.: `domain_taken` não diz o dono); OpenAPI alinhada ao comportamento.
- **Concorrência**: `SELECT … FOR UPDATE` nas transições/edições; unicidades e posições deferrable; advisory lock por tenant no registro de domínio; teste concorrente de publicação e de registro de domínio.
- **Testes de integração**: PostgreSQL real em base dedicada (`TEST_DATABASE_URL`, nunca a base principal), IDs únicos, limpeza garantida mesmo em falha (o projeto já teve problemas com limpeza incompleta).

## Decisões do clarify (2026-12-27)

1. Permissões: `storefront.content.read`, `storefront.content.manage`, `storefront.settings.manage`. `owner` e `administrator` → as três; `catalog_manager` → leitura e gestão de conteúdo (sem configurações/domínios); `auditor` → só leitura; demais papéis → nenhuma.
2. Domínio próprio: só registro, sempre `pending`; nunca resolve a loja; verificação é decisão futura.
3. Slug público da loja = slug existente do tenant, fixo (sem edição).
4. Banner só é publicável/agendável com imagem.
5. As rotas de publicar/agendar/retirar banner existem; publicar/agendar responde `409 banner_image_required` enquanto não houver imagem (neste ciclo, sempre). A máquina de estados é exercitada nas páginas.

## Restrições que surgiram no plan/analyze

Leia `decisoes-autonomas.md` (D1–D13). Resumo: versões em linhas `version_kind` draft/published; slug de página/coleção só muda em `draft` (`page_slug_locked`/`collection_slug_locked`); coleções com estado `draft`/`published` e edição direta; exclusão de coleção bloqueada por qualquer seção (`collection_in_use`); FKs `NO ACTION` + teste de remoção de tenant; instantes do contrato em segundos Unix; vitrine fechada por padrão, BRL, fusos brasileiros; até 5 domínios por loja com advisory lock; republicar/reagendar sem mudança é no-op sem auditoria; retirar item em `draft` → `409 invalid_transition`; criação de banner/seção não idempotente (documentado).

## Validação obrigatória

Serviços locais (já rodando via `docker compose up -d`; PostgreSQL em `127.0.0.1:5432`, usuário `fdc`, senha `fdc_local_password`). Não há `.env`: exporte as variáveis de `.env.example` necessárias e aponte as duas URLs para a base dedicada (crie `fdc_backend_test` se não existir; nunca use a base principal):

```bash
export TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test
export DATABASE_URL=$TEST_DATABASE_URL
```

Testes focados: os comandos de `quickstart.md`. Gate completo do CI (`.github/workflows/ci.yml`), todos obrigatórios na última rodada:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo check --locked
cargo test --locked
cargo audit
python scripts/validate-openapi.py
```

- `cargo audit`: se não estiver instalado, `cargo install cargo-audit --version 0.23.0 --locked`.
- OpenAPI: instale `scripts/requirements-openapi.txt` em um virtualenv **fora** do repositório (ex.: `/tmp/claude-1000/s/508841572132/scratchpad/venv-openapi`) e rode o script com esse Python.
- Os testes opt-in existentes (`--ignored`: fotos com SeaweedFS, MailCatcher, readiness) não são afetados por este ciclo; rode-os se o tempo permitir e informe se rodou ou não. Se algum falhar com 503 de SeaweedFS, a causa conhecida são buckets de teste órfãos esgotando volumes — não é regressão deste ciclo.

## Limites

- Não sair do escopo do spec/`tasks.md`: nada de rota pública, mídia/upload, publicação de produto (P2-15), consumidor, carrinho, frete, pedido, pagamento ou frontend.
- **Não fazer commit, push nem criar branch** (a branch do ciclo já existe). Não usar `git reset`, `git checkout --` ou limpeza destrutiva.
- Não remover, ignorar nem enfraquecer testes existentes; não alterar a constituição; não atualizar dependências/toolchain.
- Marcar `[x]` em `docs/backend_parte_2_loja.md` (T046) só depois do gate completo passar.

## Formato do relatório final

1. Número de rodadas de implement e de converge (uma linha `Converge rodada N: X tarefas anexadas` por rodada) e se convergiu.
2. Tarefas concluídas (IDs) e tarefas pendentes com o motivo.
3. Arquivos criados/alterados, agrupados por camada/contexto.
4. Migrations criadas.
5. Cada comando de validação executado na **última rodada** com o resultado real (passou/falhou, contagem de testes, ignorados); diga o que não foi executado e por quê.
6. Decisões registradas em `decisoes-autonomas.md` durante a implementação (IDs e uma linha cada).
7. Bloqueios externos, se houver.
