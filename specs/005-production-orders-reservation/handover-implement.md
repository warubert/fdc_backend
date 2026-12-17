# Handover — implementação do Ciclo 20 da Parte 1 (ordens de produção: planejamento e reserva)

Você é o agente de implementação. Você **não vê** a conversa que gerou estes artefatos; tudo o que precisa está aqui e nos arquivos indicados. Você é dono de toda a implementação: roda o implement, valida, roda o converge e repete até convergir.

## Objetivo

Implementar o Ciclo 20 da Parte 1 (P1-95 a P1-99) do backend Rust/Axum/SQLx: registrar o ADR-023 (Production), criar o contexto `production` (ordem de produção em rascunho apontando a versão vigente da ficha técnica, edição com `revision`, planejamento que congela o snapshot de materiais e operações, liberação que reserva todos os materiais no Inventory na mesma transação — tudo-ou-nada, sem reservar além do saldo sob concorrência — e congela o custo padrão vigente, e cancelamento que libera as reservas de forma idempotente), as reservas de materiais no Inventory (disponibilidade = saldo − reservas ativas, sem alterar saldo físico) e as APIs administrativas com OpenAPI e testes. Resultado esperado: todas as tarefas de `tasks.md` marcadas `[X]`, o converge reportando **Converged** e todos os gates do CI passando na mesma rodada.

## Localização

- Raiz do repositório: `/home/will/projetos/fdc/fdc_backend`
- Branch atual: `feat/parte-1-ciclo-20-ordens-producao` (já criada a partir de `origin/main`; não crie outra)
- `FEATURE_DIR`: `specs/005-production-orders-reservation` (também em `.specify/feature.json`)
- Artefatos (leia todos antes de começar):
  - `specs/005-production-orders-reservation/spec.md` (requisitos FR-001..FR-030, clarificações)
  - `specs/005-production-orders-reservation/plan.md`
  - `specs/005-production-orders-reservation/tasks.md` (T001..T053, em ordem)
  - `specs/005-production-orders-reservation/research.md` (R1..R15 — decisões técnicas)
  - `specs/005-production-orders-reservation/data-model.md` (fonte canônica de campos e restrições)
  - `specs/005-production-orders-reservation/contracts/production.yaml` e `contracts/inventory-availability.yaml`
  - `specs/005-production-orders-reservation/quickstart.md` (cenários de validação)
  - `specs/005-production-orders-reservation/decisoes-autonomas.md` (D1..D13; acrescente as suas)
  - `specs/005-production-orders-reservation/checklists/requirements.md`

## Comandos speckit

Leia cada arquivo **inteiro** e siga-o à risca (substituindo `$ARGUMENTS` por vazio ou pelo contexto indicado aqui). Execute os scripts de `.specify/scripts/bash/` que eles mandarem executar. Não existe `.specify/extensions.yml` (pule as seções de hooks).

- implement: `/home/will/projetos/fdc/fdc_backend/.github/skills/speckit-implement/SKILL.md`
- converge: `/home/will/projetos/fdc/fdc_backend/.github/skills/speckit-converge/SKILL.md`

Quando um desses comandos mandar perguntar algo ao usuário ou pedir confirmação, aplique a seção **Autonomia** abaixo (o checklist `requirements.md` está completo; siga em frente).

## Fluxo obrigatório

  1. Rode o `implement`: execute as tarefas de `tasks.md` em ordem e marque-as `[X]` ao concluir.
  2. Rode os testes e gates do projeto e corrija o que falhar.
  3. Rode o `converge`.
  4. Se o converge anexou tarefas ou algum gate falhou, volte ao passo 1 (implement sobre as tarefas pendentes). Registre uma linha por rodada no relatório: `Converge rodada N: X tarefas anexadas`.
  5. Termine somente quando o converge reportar **Converged** e todos os gates passarem na mesma rodada.
  6. Se o converge anexar tarefas equivalentes às da rodada anterior por 3 rodadas seguidas, reavalie a causa, escolha uma resolução definitiva, registre-a e continue.

## Autonomia

Não pergunte nada ao usuário nem pare para pedir decisão. Decida pela opção mais conservadora e coerente com a documentação, a constituição, os ADRs, o spec e as decisões existentes, e registre cada decisão em `specs/005-production-orders-reservation/decisoes-autonomas.md` (fase, contexto, opções, escolha, justificativa), continuando a numeração (D14, D15, ...). Só encerre sem convergir diante de um bloqueio externo impossível de contornar (serviço indisponível, credencial ausente, ferramenta que não pode ser instalada). Nesse caso, faça tudo o que for possível e descreva o bloqueio no relatório.

## Regras do projeto que não podem ser violadas

Fontes: `AGENTS.md` (canônico; `CLAUDE.md` aponta para ele), `.specify/memory/constitution.md`, `docs/arquitetura_plano.md` (§5.8, §5.9, §5.11, §5.12), `docs/backend_parte_1_admin.md` (Ciclo 20) e os ADRs `docs/decisions/ADR-003`, `ADR-006`, `ADR-016`, `ADR-017`, `ADR-018`, `ADR-019`, `ADR-021`, `ADR-022`. Resumo:

- **TDD Red-Green-Refactor obrigatório**: escreva/adapte o teste, rode-o e confirme que falha pelo motivo esperado, implemente o mínimo, refatore e rode de novo. Nunca implemente comportamento antes de observar a falha. Mudanças só documentais (ADR, notas) usam verificação objetiva, sem teste artificial.
- **Organização dos testes**: nenhum corpo de teste em `src/`. Unitários em `tests/unit/` espelhando `src/`, ligados por `#[cfg(test)] #[path = "..."] mod tests;` no arquivo de origem; integração em `tests/integration/`, registrada com `[[test]]` no `Cargo.toml`.
- **Arquitetura**: monólito modular; domínio puro (sem `axum`, `sqlx`, DTOs, `async fn`); aplicação com casos de uso, autorização e portas; infraestrutura com SQLx; handlers finos. Um contexto não lê nem escreve tabelas privadas de outro: use os adapters `pub(crate) *_on_connection` dos contextos donos (research.md R2). Production **nunca** escreve em tabelas do Inventory: reservas só por `src/inventory/reservation_infrastructure.rs`. Nada de `GenericRepository`, traits por struct ou `shared` genérico. Não exponha `sqlx::Transaction` ao domínio/aplicação.
- **Rust**: sem `unwrap()`/`expect()`/`panic!`/`todo!`/`unimplemented!` em caminhos que dependem de entrada, banco ou configuração; erros tipados; decimal exato (`rust_decimal`), nunca `f32`/`f64`; newtypes para IDs; não atualize dependências nem toolchain.
- **Multi-tenancy e segurança**: toda tabela com `tenant_id`; FKs compostas `(tenant_id, id)`; índices com `tenant_id`; tenant vem da sessão, nunca do cliente; recurso de outra loja responde `404` idêntico ao inexistente; autenticação, autorização (`production.read`/`production.manage`; `inventory.stock.read` na disponibilidade por material) separadas; respostas sem custo, valor de estoque ou taxa; transações curtas sem I/O externo; concorrência com lock/constraint e teste concorrente real.
- **Estoque**: reserva não altera saldo físico nem gera movimento; os movimentos e respostas existentes do Inventory não mudam (clarify Q2).
- **Contratos**: REST em `/api/v1`; OpenAPI alinhado aos DTOs; ordem de verificação `401` → `403` → `422` → chave de idempotência → `404` → `409`.
- **Migrations**: versionadas, revisáveis; a nova é `migrations/0026_production.sql`; ao ampliar `audit_events_action_check`/`audit_events_entity_type_check`, copie a lista vigente da `0025_costing.sql` e acrescente; gatilhos de imutabilidade com exceção `pg_trigger_depth() > 1` para a cascata do tenant (técnica da 0022/0024/0025).
- **Testes de integração**: PostgreSQL real do Compose, base dedicada `fdc_backend_test` (nunca a principal), identificadores exclusivos e limpeza; siga o padrão de `tests/integration/costing_api.rs` e `engineering_api.rs`.

## Decisões do clarify (sessão 2026-12-16)

1. **Valorização da entrada de acabado**: custo padrão com variação — a entrada usa o custo padrão vigente da variante, congelado na liberação; no encerramento (Ciclo 22) a variação real − padrão é reportada, sem ajustar estoque. **Liberar exige custo padrão vigente** (`409 no_standard_cost`); a ordem guarda só `standard_cost_id`.
2. **Movimentos existentes vs reservas**: continuam aceitos como hoje; a disponibilidade pode ficar negativa e aparece como falta; novas reservas do material são recusadas enquanto faltar. Nenhum contrato existente muda.
3. **Permissões**: novas `production.read` e `production.manage`; `owner`, `administrator`, `production_manager` ambas; `auditor` só leitura; nenhum outro papel. Disponibilidade da ordem com `production.read`; disponibilidade por material no Inventory com `inventory.stock.read`.
4. **Conclusão (política no ADR, aplicada no Ciclo 22)**: parcial em várias entregas, peças boas nunca acima do planejado; ordem concluída ao atingir o planejado ou por declaração do gestor.
5. **Refugo e retrabalho (política no ADR, Ciclos 21–22)**: refugo com quantidade e motivo, fora do estoque, absorvido no custo real das peças boas; retrabalho apontado na própria ordem; perda de material além da planejada registrada com motivo.

## Restrições surgidas no analyze (já incorporadas aos artefatos)

- Custo planejado de ordem **fora** do Ciclo 20; a nota no ADR-022 registra isso (D11).
- `record_audit_event_on_connection` não guarda detalhes; a trilha das reservas fica nas linhas de `inventory_material_reservations` (D12). Não altere o adapter do Identity.
- Rascunho de variante arquivada ainda pode ser editado; atualizar especificação, planejar e liberar recusam `archived_variant` (D13).
- `production_orders.specification_version_number` é copiado na criação/atualização (a versão pode ficar obsoleta).
- Estado é verificado antes do `revision`; ordem do planejamento: estado → `revision` → variante arquivada → versão vigente; ordem da liberação: research.md R10.
- `release`/`cancel` do domínio devolvem `TransitionOutcome { Applied, AlreadyInState }`.
- Necessidade total arredondada **para cima** a 6 casas (`RoundingStrategy::ToPositiveInfinity`), multiplicando antes de dividir.
- Locks da liberação: ordem `FOR UPDATE` → linhas de saldo de material `FOR UPDATE` em ordem de `material_id` (o mesmo lock dos movimentos, ADR-018) → soma das reservas ativas → avaliação tudo-ou-nada → inserção.
- Reserva sem FK para a ordem (`origin_kind`/`origin_id`), única por origem e material (D5).

## Validação obrigatória

Pré-requisitos: `docker compose up -d postgres` (o container `fdc_backend-postgres-1` normalmente já está ativo); base `fdc_backend_test` conforme o README; venv do validador OpenAPI fora do repositório conforme o README (dependências de `scripts/requirements-openapi.txt`).

```bash
export TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test
export DATABASE_URL=$TEST_DATABASE_URL
```

Testes focados (primeiro o mais estreito): `cargo test --locked --lib production`, `cargo test --locked --lib inventory::reservation`, `cargo test --locked --lib identity`, `cargo test --locked --test migrations`, `cargo test --locked --test production_api`, `cargo test --locked --test inventory_api`, `cargo test --locked --test architecture_boundaries`.

Gates do CI (`.github/workflows/ci.yml`), todos na mesma rodada final:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo check --locked
cargo test --locked
cargo audit
python scripts/validate-openapi.py
```

Se `cargo audit` não estiver instalado: `cargo install cargo-audit --version 0.23.0 --locked`. O CI também roda `cargo test --locked --test team_management -- --ignored` e testes `--ignored` de SMTP/SeaweedFS; rode-os se os serviços do Compose estiverem disponíveis e relate o resultado.

## Limites

- Não saia do escopo do spec/`tasks.md`: nada de execução, apontamentos, consumo, conclusão, custo real, custo planejado, rotas públicas ou frontend.
- **Não faça commit, push nem crie branch.** O usuário decide depois da revisão.
- Não remova, não pule nem enfraqueça testes existentes ou novos; não marque `#[ignore]` para fazer passar.
- Não altere a constituição. Não atualize dependências nem toolchain.
- Preserve alterações que não são suas; não reverta arquivos fora do escopo.
- Marque P1-95..P1-99 como `[x]` em `docs/backend_parte_1_admin.md` somente depois de todos os gates passarem (T053).

## Formato do relatório final

1. Número de rodadas de implement/converge, com as linhas `Converge rodada N: X tarefas anexadas`.
2. Tarefas concluídas (IDs).
3. Tarefas pendentes e o motivo.
4. Arquivos alterados/criados (por camada e contexto).
5. Migrations criadas.
6. Cada comando de validação executado na **última** rodada, com o resultado real (passou/falhou, contagem de testes quando houver).
7. Decisões registradas em `decisoes-autonomas.md` por você (IDs e resumo).
8. Bloqueios externos, se houver.
