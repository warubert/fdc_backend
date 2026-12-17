# Handover — implementação do Ciclo 22 da Parte 1 (conclusão, custo real e fechamento do escopo industrial)

Você é o agente de implementação. Você **não vê** a conversa que gerou este material: tudo de que precisa está aqui e nos arquivos indicados. Você é dono de toda a implementação: roda o `implement`, valida, roda o `converge` e repete até convergir.

## Objetivo

Implementar o Ciclo 22 da Parte 1 (P1-105 a P1-110) no backend Rust/Axum/PostgreSQL: entregas de peças boas da ordem de produção com entrada de acabado no Inventory valorizada pelo custo padrão congelado, conclusão automática ao atingir a quantidade planejada ou declarada abaixo dela, estorno de entrega; apuração do custo real da ordem no contexto Costing a partir dos snapshots do Ciclo 21; encerramento da ordem que libera as reservas remanescentes e congela o custo real; variação padrão × real; relatórios administrativos de produção e custos; e o fechamento do escopo industrial (matriz cross-tenant, revisão de autorização/PII/logs, teste ponta a ponta, relatório de saída). Resultado esperado: todas as tarefas de `tasks.md` marcadas `[X]`, o `converge` reportando **Converged** e todos os gates do CI verdes na mesma rodada.

## Localização

- Raiz do repositório: `/home/will/projetos/fdc/fdc_backend`
- Branch atual: `feat/parte-1-ciclo-22-conclusao-custo-real` (criada a partir de `origin/main`, que já contém o Ciclo 21; não troque de branch)
- `FEATURE_DIR`: `specs/007-production-completion-actual-cost` (também registrado em `.specify/feature.json`)
- Artefatos:
  - `specs/007-production-completion-actual-cost/spec.md` (FR-001..FR-034, SC-001..SC-007, Clarifications)
  - `specs/007-production-completion-actual-cost/plan.md`
  - `specs/007-production-completion-actual-cost/tasks.md` (T001..T045)
  - `specs/007-production-completion-actual-cost/research.md` (R1..R15: decisões técnicas)
  - `specs/007-production-completion-actual-cost/data-model.md` (campos e constraints canônicos)
  - `specs/007-production-completion-actual-cost/contracts/production-completion.yaml` (contrato HTTP do ciclo, já validado)
  - `specs/007-production-completion-actual-cost/quickstart.md` (cenários de validação)
  - `specs/007-production-completion-actual-cost/decisoes-autonomas.md` (D1..D9 já tomadas; acrescente as suas)
- Referência dos ciclos anteriores (padrões a seguir): `specs/005-production-orders-reservation/`, `specs/006-production-execution/`, `src/production.rs`, `src/production/application.rs`, `src/production/infrastructure.rs`, `src/production/infrastructure/{execution,entries}.rs`, `src/presentation/production.rs`, `src/costing.rs`, `src/costing/{application,infrastructure}.rs`, `src/presentation/costing.rs`, `src/inventory/infrastructure.rs` (`record_movement`, `record_material_movement_on_connection`), `src/inventory/reservation_infrastructure.rs` (`release_reservations_on_connection`, portas de produção), `src/inventory/valuation.rs`, `migrations/0025_costing.sql`, `migrations/0026_production.sql`, `migrations/0027_production_execution.sql`, `tests/integration/production_api.rs`.

## Comandos speckit

Leia cada arquivo **inteiro** e siga-o à risca, usando `specs/007-production-completion-actual-cost` como feature:

- implement: `/home/will/projetos/fdc/fdc_backend/.github/skills/speckit-implement/SKILL.md`
- converge: `/home/will/projetos/fdc/fdc_backend/.github/skills/speckit-converge/SKILL.md`

Execute os scripts de `.specify/scripts/bash/` que esses comandos mandarem executar. Não existe `.specify/extensions.yml`, portanto não há hooks. Quando um comando mandar pedir confirmação ou sugerir algo ao usuário, aplique a seção **Autonomia** abaixo (decida e registre).

## Fluxo obrigatório

1. Rode o `implement`: execute as tarefas de `tasks.md` em ordem e marque-as `[X]` ao concluir.
2. Rode os testes e gates do projeto e corrija o que falhar.
3. Rode o `converge`.
4. Se o converge anexou tarefas ou algum gate falhou, volte ao passo 1 (implement sobre as tarefas pendentes). Registre uma linha por rodada no relatório: `Converge rodada N: X tarefas anexadas`.
5. Termine somente quando o converge reportar **Converged** e todos os gates passarem na mesma rodada.
6. Se o converge anexar tarefas equivalentes às da rodada anterior por 3 rodadas seguidas, reavalie a causa, escolha uma resolução definitiva, registre-a e continue.

## Autonomia

Não pergunte nada ao usuário nem pare para pedir decisão. Decida pela opção mais conservadora e coerente com a documentação, a constituição, os ADRs, o spec e as decisões existentes, e registre cada decisão em `specs/007-production-completion-actual-cost/decisoes-autonomas.md` (fase, contexto, opções, escolha, justificativa), continuando a numeração (D10 em diante). Só encerre sem convergir diante de um bloqueio externo impossível de contornar (serviço indisponível, credencial ausente, ferramenta que não pode ser instalada). Nesse caso, faça tudo o que for possível e descreva o bloqueio no relatório.

## Regras do projeto que não podem ser violadas

Fontes: `AGENTS.md` (canônico; `CLAUDE.md` aponta para ele), `.specify/memory/constitution.md`, `docs/arquitetura_plano.md` (§5.8, §5.11, §5.12), ADRs `docs/decisions/ADR-023-producao.md`, `ADR-022-custeio.md`, `ADR-018-valorizacao-estoque.md`, `ADR-019-recursos-produtivos.md`, `ADR-017-escopo-industrial-parte-1.md`, `ADR-006-estoque-produtos-acabados.md`, `ADR-003-autorizacao-equipe-auditoria.md`, `ADR-016-codigos-de-erro-refinados-e-categorias-do-produto.md`. Resumo:

- **TDD Red-Green-Refactor obrigatório**: escreva/adapte o teste, rode-o e confirme que falha pelo motivo esperado **antes** de implementar; implemente o mínimo; refatore; rode de novo. As tarefas de `tasks.md` já estão ordenadas assim — respeite a ordem. A refatoração T008 não muda comportamento: os testes existentes devem continuar verdes.
- **Organização de testes**: todo código de teste em `tests/`; unitários em `tests/unit/` espelhando `src/` e ligados por `#[cfg(test)] #[path = "..."] mod tests;` (vínculos existentes: `src/costing.rs` → `tests/unit/costing.rs`, `src/costing/application.rs` → `tests/unit/costing/application.rs`, `src/production.rs` → `tests/unit/production.rs`, `src/production/application.rs` → `tests/unit/production/application.rs`, `src/inventory.rs` → `tests/unit/inventory.rs`; crie `src/costing/actual.rs` → `tests/unit/costing/actual.rs`); integração em `tests/integration/` (`production_api`, `migrations`, `inventory_api`, `inventory_valuation_api`, `costing_api`, `architecture_boundaries` já registrados no `Cargo.toml`). Nada de corpo de teste inline em `src/`.
- **Arquitetura**: monólito modular; domínio sem Axum/SQLx/HTTP/`async` (`src/costing/actual.rs` é domínio puro); handlers finos. Production nunca escreve em tabelas de Inventory/Costing nem lê tabelas de Costing; Costing nunca lê tabelas de Production (os fatos vêm de `order_cost_facts_on_connection`, D6); Inventory grava a entrada/saída de acabado e libera reservas por suas portas `pub(crate) *_on_connection`. Sem `GenericRepository`, sem traits por struct, sem dependências novas.
- **Rust**: sem `unwrap()/expect()/panic!` em caminhos de entrada/banco; erros tipados; decimal exato (`rust_decimal`), nunca `f32/f64`; arredondamento metade-para-o-par (`MidpointNearestEven`) a 6 casas por linha de custo e 2 casas para valores de movimento e percentuais; não expor `sqlx::Transaction` ao domínio/aplicação.
- **Multi-tenancy/segurança**: toda consulta com o `tenant_id` da sessão; recurso de outra loja responde `404` idêntico ao inexistente; FKs compostas por tenant; respostas de Production sem custo; custo real, variação e relatórios de custo só com `costing.read` + `production.read`; linhas de mão de obra só com `employee_id` (sem PII); logs sem corpo de requisição nem segredos.
- **Integridade/concorrência**: transações curtas `READ COMMITTED`, sem I/O externo; locks de research R7/R8 (advisory lock da chave → replay → `FOR UPDATE` da ordem → validações → porta do Inventory que trava a linha de saldo; no encerramento: ordem → liberação de reservas → fatos → snapshot do Costing); todo efeito de estoque é movimento rastreável; nenhum movimento passado é editado; snapshots imutáveis por gatilho.
- **Contratos**: `/api/v1`; OpenAPI atualizado (`docs/openapi-admin-production.yaml`, `docs/openapi-admin-costing.yaml`, `docs/openapi-admin-inventory.yaml`) a partir do contrato do ciclo; ordem de verificação `401 → 403 → 422 → chave → 404 → 409`; decimais como texto JSON.

## Decisões tomadas no clarify (do usuário)

1. **Operações abertas**: a conclusão (automática ou declarada) exige todas as operações concluídas; senão a entrega que atingiria a quantidade planejada e a declaração são recusadas com `409 operations_not_completed`; entregas parciais continuam aceitas.
2. **Encerramento com custo incompleto**: permitido; congela o snapshot marcado como incompleto, com pendências; total, custo por peça e variação dos componentes afetados ficam `null`.
3. **Permissões**: custo real, variação e relatórios de custo exigem `costing.read` + `production.read`; relatório de produção por período exige só `production.read`; nenhuma permissão nova.
4. **Zero peças boas**: declarar conclusão sem peça boa é permitido com motivo; custo real total apurado, custo por peça e variação `null`.
5. **Overhead**: taxa de overhead vigente na data de trabalho de cada apontamento de mão de obra; sem taxa nessa data → pendência `overhead_rate_missing` daquele apontamento.

## Restrições que surgiram no plano e no analyze

- Decisões D1–D9 em `decisoes-autonomas.md`: branch (D1); estorno de entrega = saída pelo custo médio vigente, regra de saída do ADR-018 (D2); declaração de conclusão e encerramento são transições idempotentes pelo estado, sem `Idempotency-Key` — só a entrega e o estorno exigem chave (D3); declaração só com a ordem `in_progress`, pausada → `order_not_in_progress` (D4); snapshot do custo real sem FK para a ordem, copiando número/variante/quantidades (D5); fronteira Production ↔ Costing por adapters `order_cost_facts_on_connection` e `freeze_actual_cost_on_connection` (D6); custo real/variação de ordem nunca iniciada → `409 not_started` (D7); testes de integração estendendo `tests/integration/production_api.rs` (D8); variação não é gravada — derivada por `Variance::compute` dos valores congelados (componentes reais, `standard_unit_*`, peças boas) (D9).
- Motivos de variante `production_output`/`production_output_reversal` só nascem pela porta de produção; a rota manual de movimento os recusa (`422`).
- A entrada de acabado vale `round2(quantidade × custo padrão unitário congelado)`, gravada com `EntryCost::Value`; a variante arquivada depois da liberação continua recebendo entregas.
- Estornos de consumo/perda do Ciclo 21 devolvem exatamente o valor da saída: o custo real considera só apontamentos não estornados (research R2).
- O custo provisório e o congelado usam a mesma coleta de fatos e o mesmo cálculo de domínio; o teste de encerramento compara os dois.
- P1-105..P1-110 só são marcados `[x]` em `docs/backend_parte_1_admin.md` depois dos gates verdes (T044).

## Validação obrigatória

Pré-requisitos: PostgreSQL do `compose.yaml` ativo (`docker compose up -d postgres`) e base dedicada de teste (README):

```bash
export TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test
export DATABASE_URL=$TEST_DATABASE_URL
```

Testes focados (rode primeiro o mais estreito do trecho alterado): ver `quickstart.md` (`cargo test --locked --lib costing`, `--lib production`, `--lib inventory`, `--test migrations`, `--test production_api`, `--test inventory_api`, `--test inventory_valuation_api`, `--test costing_api`, `--test architecture_boundaries`).

Gates do CI (`.github/workflows/ci.yml`), todos obrigatórios na rodada final:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo check --locked
cargo test --locked
cargo audit            # se ausente: cargo install cargo-audit --version 0.23.0 --locked
/tmp/fdc-openapi-venv/bin/python scripts/validate-openapi.py   # venv já criado com scripts/requirements-openapi.txt
```

Se o venv não existir: `python3 -m venv /tmp/fdc-openapi-venv && /tmp/fdc-openapi-venv/bin/pip install --requirement scripts/requirements-openapi.txt`. O CI também roda testes `--ignored` específicos (mailcatcher, seaweedfs, `team_management`) que este ciclo não toca; rode-os se o ambiente local permitir e informe se não for possível. Confira `.github/workflows/ci.yml` para a lista exata de comandos.

## Limites

- Não sair do escopo do spec/`tasks.md` (nada de custo planejado de ordem, ajuste de estoque ao custo real, reabertura de ordem, rotas públicas, Parte 2).
- Não fazer commit, push nem criar/trocar branch.
- Não remover, pular, marcar `#[ignore]` sem documentação nem enfraquecer testes, inclusive os existentes.
- Não alterar a constituição nem atualizar dependências/toolchain.
- Não apontar testes destrutivos para a base principal.

## Formato do relatório final

1. Número de rodadas de implement/converge, com a linha `Converge rodada N: X tarefas anexadas` de cada uma.
2. Tarefas concluídas (IDs).
3. Tarefas pendentes e o motivo.
4. Arquivos alterados (agrupados por camada/contexto).
5. Migrations criadas.
6. Cada comando de validação executado na última rodada, com o resultado real (contagem de testes, passou/falhou).
7. Decisões registradas em `decisoes-autonomas.md` (IDs e resumo).
8. Bloqueios externos, se houver.
