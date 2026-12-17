# Handover — implementação do Ciclo 21 da Parte 1 (execução da produção e apontamentos)

Você é o agente de implementação. Você **não vê** a conversa que gerou este material: tudo de que precisa está aqui e nos arquivos indicados. Você é dono de toda a implementação: roda o `implement`, valida, roda o `converge` e repete até convergir.

## Objetivo

Implementar o Ciclo 21 da Parte 1 (P1-100 a P1-104) no backend Rust/Axum/PostgreSQL: iniciar, pausar e retomar ordens de produção e suas operações; registrar consumo real de materiais (saída valorizada pelo custo médio pela porta do Inventory, baixando primeiro a reserva da ordem), perdas de material, apontamentos de mão de obra e de máquina com snapshot da taxa vigente, refugo de peças e retrabalho; estorno total e único de qualquer apontamento; e expor tudo em APIs administrativas com testes de integração HTTP + PostgreSQL cobrindo concorrência, repetição e isolamento entre lojas. Resultado esperado: todas as tarefas de `tasks.md` marcadas `[X]`, o `converge` reportando **Converged** e todos os gates do CI verdes na mesma rodada.

## Localização

- Raiz do repositório: `/home/will/projetos/fdc/fdc_backend`
- Branch atual: `feat/parte-1-ciclo-21-execucao-producao` (criada a partir de `origin/main`; não troque de branch)
- `FEATURE_DIR`: `specs/006-production-execution` (também registrado em `.specify/feature.json`)
- Artefatos:
  - `specs/006-production-execution/spec.md` (requisitos FR-001..FR-034, SC-001..SC-006, Clarifications)
  - `specs/006-production-execution/plan.md`
  - `specs/006-production-execution/tasks.md` (T001..T043)
  - `specs/006-production-execution/research.md` (R1..R15: decisões técnicas)
  - `specs/006-production-execution/data-model.md` (campos e constraints canônicos)
  - `specs/006-production-execution/contracts/production-execution.yaml` (contrato HTTP do ciclo)
  - `specs/006-production-execution/quickstart.md` (cenários de validação)
  - `specs/006-production-execution/decisoes-autonomas.md` (decisões já tomadas; acrescente as suas)
- Referência do ciclo anterior (padrões a seguir): `specs/005-production-orders-reservation/`, `src/production.rs`, `src/production/application.rs`, `src/production/infrastructure.rs`, `src/presentation/production.rs`, `src/inventory/reservation*.rs`, `migrations/0026_production.sql`, `tests/integration/production_api.rs`.

## Comandos speckit

Leia cada arquivo **inteiro** e siga-o à risca, usando `specs/006-production-execution` como feature:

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

Não pergunte nada ao usuário nem pare para pedir decisão. Decida pela opção mais conservadora e coerente com a documentação, a constituição, os ADRs, o spec e as decisões existentes, e registre cada decisão em `specs/006-production-execution/decisoes-autonomas.md` (fase, contexto, opções, escolha, justificativa), continuando a numeração (D5 em diante). Só encerre sem convergir diante de um bloqueio externo impossível de contornar (serviço indisponível, credencial ausente, ferramenta que não pode ser instalada). Nesse caso, faça tudo o que for possível e descreva o bloqueio no relatório.

## Regras do projeto que não podem ser violadas

Fontes: `AGENTS.md` (canônico; `CLAUDE.md` aponta para ele), `.specify/memory/constitution.md`, `docs/arquitetura_plano.md` (§5.8, §5.11), ADRs `docs/decisions/ADR-023-producao.md`, `ADR-018-valorizacao-estoque.md`, `ADR-019-recursos-produtivos.md`, `ADR-022-custeio.md`, `ADR-007-materias-primas-e-unidades.md`, `ADR-003-autorizacao-equipe-auditoria.md`, `ADR-016-codigos-de-erro-refinados-e-categorias-do-produto.md`. Resumo:

- **TDD Red-Green-Refactor obrigatório**: escreva/adapte o teste, rode-o e confirme que falha pelo motivo esperado **antes** de implementar; implemente o mínimo; refatore; rode de novo. As tarefas de `tasks.md` já estão ordenadas assim — respeite a ordem.
- **Organização de testes**: todo código de teste em `tests/`; unitários em `tests/unit/` espelhando `src/` e ligados por `#[cfg(test)] #[path = "..."] mod tests;` (os vínculos de `src/production.rs`, `src/production/application.rs`, `src/inventory/reservation.rs` e `src/inventory/material_stock.rs` já existem); integração em `tests/integration/` (`production_api`, `migrations`, `inventory_api`, `architecture_boundaries` já registrados no `Cargo.toml`). Nada de corpo de teste inline em `src/`.
- **Arquitetura**: monólito modular; domínio sem Axum/SQLx/HTTP/`async`; handlers finos; Production nunca escreve em tabelas de Inventory nem lê tabelas de Resources/Materials/Costing diretamente — use os adapters `pub(crate) *_on_connection` dos donos (research R2, R9). Sem `GenericRepository`, sem traits por struct, sem dependências novas.
- **Rust**: sem `unwrap()/expect()/panic!` em caminhos de entrada/banco; erros tipados; decimal exato (`rust_decimal`), nunca `f32/f64`; não expor `sqlx::Transaction` ao domínio/aplicação.
- **Multi-tenancy/segurança**: toda consulta com o `tenant_id` da sessão; recurso de outra loja responde `404` idêntico ao inexistente; FKs compostas por tenant; respostas sem custo, valor de estoque nem valores de taxa (só `has_rate`); sem PII de colaborador além do id; logs sem segredos.
- **Integridade/concorrência**: transações curtas `READ COMMITTED`, sem I/O externo; sequência de locks de research R6/R7 (advisory lock da chave → replay → `FOR UPDATE` da ordem → validações → porta do Inventory que trava a linha de saldo e a reserva); todo efeito de estoque é movimento rastreável; snapshots não são reescritos.
- **Contratos**: `/api/v1`; OpenAPI atualizado (`docs/openapi-admin-production.yaml`, `docs/openapi-admin-inventory.yaml`); ordem de verificação `401 → 403 → 422 → chave → 404 → 409`.

## Decisões tomadas no clarify (do usuário)

1. Correção de apontamento = **estorno vinculado**: total, uma única vez, com motivo e `Idempotency-Key`; o original permanece marcado como estornado. Consumo/perda: entrada de devolução no Inventory pelo mesmo valor da saída original e restauração exata da reserva baixada. Só com a ordem em produção.
2. Permissão: **reusar `production.manage`** (com `production.read`) para transições, apontamentos e estornos; sem papel novo; `auditor` só lê.
3. Operações **independentes da sequência**: qualquer uma pode iniciar a qualquer momento com a ordem em produção; várias em andamento ao mesmo tempo.
4. Apontamento de tempo aceito em operação **em andamento, pausada ou concluída**; pendente → `operation_not_started`.
5. Consumo ou perda de **material fora da ficha é aceito** como acima do planejado: material ativo da loja, motivo obrigatório, sem reserva, só com disponibilidade livre.

## Restrições que surgiram no plano e no analyze

- Decisões autônomas D1–D4 em `decisoes-autonomas.md` (branch; devolução de saída sem custo segue a regra de entrada sem custo do ADR-018; perda não baixa a reserva e usa só disponibilidade livre; não existe `material_not_in_order`).
- Reserva ganha `consumed_quantity`; disponibilidade = saldo − Σ(quantity − consumed_quantity) das reservas ativas; os testes do Ciclo 20 devem continuar verdes (research R1, tarefa T009).
- Motivos de movimento `production_consumption`, `production_loss`, `production_return` só gravados pela porta de produção; a rota manual continua recusando-os (`422`) (research R4).
- O movimento usa como chave de idempotência o `id` gerado no servidor do apontamento (research R5); FK composta do apontamento para o movimento é aceita (precedente do Procurement).
- Estorno implementado como bloco de colunas no próprio apontamento, preenchido uma única vez (research R7); centro do apontamento de tempo garantido por FK `(tenant_id, order_id, operation_id, work_center_id)` (data-model).
- Testes de concorrência e matriz cross-tenant ficam dentro de cada história, escritos antes da implementação; T037 e T039 são testes de guarda de invariáveis existentes (podem passar de primeira — registre isso).
- P1-100..P1-104 só são marcados `[x]` em `docs/backend_parte_1_admin.md` depois dos gates verdes (T042/T043).

## Validação obrigatória

Pré-requisitos: PostgreSQL do `compose.yaml` ativo (`docker compose up -d postgres`) e base dedicada de teste (README):

```bash
export TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test
export DATABASE_URL=$TEST_DATABASE_URL
```

Testes focados (rode primeiro o mais estreito do trecho alterado): ver `quickstart.md` (`cargo test --locked --lib production`, `--lib inventory::reservation`, `--test migrations`, `--test production_api`, `--test inventory_api`, `--test architecture_boundaries`).

Gates do CI (`.github/workflows/ci.yml`), todos obrigatórios na rodada final:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo check --locked
cargo test --locked
cargo audit            # se ausente: cargo install cargo-audit --version 0.23.0 --locked
/tmp/fdc-openapi-venv/bin/python scripts/validate-openapi.py   # venv já criado com scripts/requirements-openapi.txt
```

Se o venv não existir: `python3 -m venv /tmp/fdc-openapi-venv && /tmp/fdc-openapi-venv/bin/pip install --requirement scripts/requirements-openapi.txt`. O CI também roda testes `--ignored` específicos (`team_management`, mailcatcher, seaweedfs) que este ciclo não toca; rode-os se o ambiente local permitir e informe se não for possível.

## Limites

- Não sair do escopo do spec/`tasks.md` (nada de conclusão, entrada de acabado, custo real, variação ou encerramento — Ciclo 22).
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
