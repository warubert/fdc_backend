# Handover — Implementação do Ciclo 19 da Parte 1 (custo estimado e custo padrão)

Você é o agente de implementação. Você não viu a conversa que produziu estes artefatos; tudo o que precisa está aqui e nos arquivos indicados. Você é dono de toda a implementação: roda o implement, valida, roda o converge e repete até convergir.

## Objetivo

Implementar o Ciclo 19 da Parte 1 (P1-90 a P1-94). O primeiro passo é registrar o ADR-022 (Costing). Depois vem o novo contexto `costing`:
- **Estimativa sob demanda** do custo de uma unidade de cada variante, a partir da versão vigente da ficha técnica e do roteiro (ADR-021), do custo médio dos materiais (ADR-018), das taxas de mão de obra por centro e de máquina vigentes hoje em UTC (ADR-019) e da taxa de overhead da loja (BRL por hora de mão de obra direta, com vigência por data). Só o tempo por unidade entra; a preparação é ignorada. Composição por componente (materiais diretos, embalagem, mão de obra, máquinas, overhead) e por item/operação, com a origem de cada valor. Falta de custo ou taxa marca a estimativa como incompleta, nunca como zero.
- **Custo padrão**: snapshot imutável de uma estimativa completa, vigente por variante, com histórico e `Idempotency-Key`.
- **Consultas**: custo por variante com margem contra o preço vigente (ADR-005) e resumo por produto (menor/maior, contadores).

Resultado esperado: todas as tarefas de `tasks.md` marcadas `[X]`, o converge reportando **Converged** e todos os gates do CI passando na mesma rodada.

## Localização

- Raiz do repositório: `/home/will/projetos/fdc/fdc_backend`
- Branch atual: `feat/parte-1-ciclo-19-custo-estimado-padrao` (criada a partir de `origin/main`; não crie outra)
- `FEATURE_DIR`: `specs/004-estimated-standard-cost` (também registrado em `.specify/feature.json`)
- Artefatos:
  - `specs/004-estimated-standard-cost/spec.md` (requisitos FR-001..FR-030, SC-001..SC-007, clarificações)
  - `specs/004-estimated-standard-cost/plan.md`
  - `specs/004-estimated-standard-cost/tasks.md` (T001..T046)
  - `specs/004-estimated-standard-cost/data-model.md`
  - `specs/004-estimated-standard-cost/contracts/costing.yaml`
  - `specs/004-estimated-standard-cost/quickstart.md`
  - `specs/004-estimated-standard-cost/research.md` (decisões R1..R15)
  - `specs/004-estimated-standard-cost/decisoes-autonomas.md` (D1..D11; acrescente as suas)
  - `specs/004-estimated-standard-cost/checklists/requirements.md`
- Ciclos anteriores, como referência de padrões (não os altere): `specs/002-productive-resources/`, `specs/003-bom-routing-versions/`, `src/resources*`, `src/engineering*`, `src/presentation/{resources,engineering}.rs`, `tests/integration/{resources_api,engineering_api}.rs`, `migrations/0022_resources.sql`, `migrations/0023_engineering.sql`, `migrations/0024_tenant_removal_cascade.sql`.

## Comandos speckit

Leia cada arquivo **inteiro** e siga-o à risca (são instruções, não skills do Claude Code). Os scripts que eles mandam rodar ficam em `.specify/scripts/bash/`. Não existe `.specify/extensions.yml`, então não há hooks a executar.

- implement: `/home/will/projetos/fdc/fdc_backend/.github/skills/speckit-implement/SKILL.md`
- converge: `/home/will/projetos/fdc/fdc_backend/.github/skills/speckit-converge/SKILL.md`

Quando um desses comandos mandar pedir confirmação ao usuário (por exemplo, checklists incompletos), aplique a regra de Autonomia abaixo e siga.

## Fluxo obrigatório

1. Rode o `implement`: execute as tarefas de `tasks.md` em ordem e marque-as `[X]` ao concluir.
2. Rode os testes e gates do projeto e corrija o que falhar.
3. Rode o `converge`.
4. Se o converge anexou tarefas ou algum gate falhou, volte ao passo 1 (implement sobre as tarefas pendentes). Registre uma linha por rodada no relatório: `Converge rodada N: X tarefas anexadas`.
5. Termine somente quando o converge reportar **Converged** e todos os gates passarem na mesma rodada.
6. Se o converge anexar tarefas equivalentes às da rodada anterior por 3 rodadas seguidas, reavalie a causa, escolha uma resolução definitiva, registre-a e continue.

## Autonomia

Não pergunte nada ao usuário nem pare para pedir decisão. Decida pela opção mais conservadora e coerente com a documentação, a constituição, os ADRs, o spec e as decisões já registradas. Registre cada decisão em `specs/004-estimated-standard-cost/decisoes-autonomas.md`, continuando a numeração (D12, D13…), com fase, contexto, opções, escolha e justificativa.

Só encerre sem convergir diante de um bloqueio externo impossível de contornar (serviço indisponível, credencial ausente, ferramenta que não pode ser instalada). Nesse caso, faça tudo o que for possível e descreva o bloqueio no relatório.

## Regras do projeto que não podem ser violadas

Fontes: `AGENTS.md` (fonte de verdade; `CLAUDE.md` aponta para ele), `.specify/memory/constitution.md` (1.1.0), `docs/arquitetura_plano.md` §5.12–§5.13, `docs/backend_parte_1_admin.md` (Ciclo 19) e os ADRs `docs/decisions/ADR-003`, `ADR-005`, `ADR-006`, `ADR-007`, `ADR-016`, `ADR-017`, `ADR-018`, `ADR-019` e `ADR-021`. Resumo:

- **TDD Red-Green-Refactor**:
  - Escreva o teste primeiro, rode e confirme que falha pelo motivo esperado.
  - Implemente o mínimo, rode de novo e refatore.
  - Nunca implemente comportamento antes de observar a falha. A ordem de `tasks.md` já foi montada para isso (D11): checks e gatilhos da migration e os adapters entram depois dos testes que os exercitam.
  - Mudanças só documentais (ADR, docs) têm verificação objetiva, sem teste artificial.
- **Organização dos testes**:
  - Todo corpo de teste fica em `tests/`.
  - Unitários vão em `tests/unit/` espelhando `src/`. No `src/` fica só `#[cfg(test)] #[path = "..."] mod tests;`.
  - Integração vai em `tests/integration/`, registrada em `Cargo.toml` (`[[test]]`).
  - Não deixe testes duplicados nem desativados silenciosamente.
- **Arquitetura**:
  - Monólito modular com camadas próprias:
    - domínio puro em `src/costing.rs` (sem `sqlx`, `axum`, `presentation`, `reqwest`, `async fn`);
    - aplicação em `src/costing/application.rs`;
    - infraestrutura em `src/costing/infrastructure.rs`;
    - HTTP fino em `src/presentation/costing.rs`.
  - Costing nunca lê nem escreve tabelas de Catalog, Product Engineering, Inventory, Materials, Resources, Pricing ou `audit_events`. Ele usa os adapters `pub(crate) *_on_connection` criados nos contextos donos (research.md R2) e `record_audit_event_on_connection` do Identity. Costing nunca escreve em outro contexto.
  - Reaproveite só `crate::resources::CivilDate` e `crate::resources::application::Clock`/`SystemClock` (D2); as regras de vigência do overhead são próprias do Costing.
  - Não exponha `sqlx::Transaction` à aplicação.
  - Nada de `GenericRepository`, traits por struct ou dependências novas.
- **Rust**:
  - Nada de `unwrap()`/`expect()`/`panic!`/`todo!`/`unimplemented!` em código de produção (em testes é permitido, como no restante do repositório).
  - Dinheiro e quantidades em `rust_decimal`, nunca `f32`/`f64`. Arredondamento `MidpointNearestEven`: 6 casas por linha de custo e somas de linhas arredondadas; margens em 2 casas (research.md R4, D6). Entradas com casas demais (taxa de overhead) são recusadas, não arredondadas.
- **Multi-tenancy**:
  - Toda tabela tem `tenant_id`, FKs compostas, índices iniciados em `tenant_id` e o tenant vindo da sessão.
  - O `tenant_id` do cliente é ignorado.
  - Recurso de outra loja responde `404` idêntico ao inexistente.
- **Segurança**:
  - Permissões `costing.read`/`costing.manage` definidas no código; escrever exige as duas.
  - Invariante (D9): todo papel com `costing.read` também tem `inventory.costs.read` e `resources.read`.
  - Nenhuma rota pública; rotas só sob `/api/v1/admin/costing`. Nenhuma resposta existente de outros contextos muda.
  - Erros sem SQL nem detalhes internos.
- **Concorrência e idempotência**:
  - Fixação de padrão: lock `FOR UPDATE` do cabeçalho `costing_variant_cost_headers` (criado com `ON CONFLICT DO NOTHING`), chave verificada sob o lock, violação de índice único relida e resolvida (nunca `500`) (R6, R7).
  - Taxa de overhead: lock do cabeçalho `costing_overhead_schedules`, chave verificada antes das regras de vigência, índice único parcial por início não cancelado (R8).
  - Transações curtas `READ COMMITTED`, sem I/O externo (D3).
- **Imutabilidade**: gatilhos no banco impedem alterar ou excluir snapshots e suas linhas, excluir o cabeçalho diretamente e alterar taxas de overhead (só o cancelamento é permitido); a remoção do tenant inteiro continua em cascata (`pg_trigger_depth() > 1`).
- **Contrato**: rotas em `/api/v1/admin/costing`, OpenAPI publicado em `docs/openapi-admin-costing.yaml` a partir de `contracts/costing.yaml` e coerente com o comportamento real.
- **Escopo**: somente o Ciclo 19. Nada de custo real, variações, custo planejado de ordem, ordens de produção, sugestão de preço ou markup.

## Decisões do clarify (sessão 2026-12-16, tomadas pelo usuário)

1. Overhead: taxa em BRL por hora de mão de obra direta, por loja. Overhead = horas de mão de obra direta da unidade × taxa. A base nunca inclui custo de máquina.
2. Tempo de preparação (setup) por lote: ignorado na estimativa e no padrão; só o tempo por unidade entra. O setup fica para o custo real (Ciclo 22).
3. Permissões: `costing.read` e `costing.manage`. `owner`, `administrator` e `production_manager` recebem ambas; `auditor` só `costing.read`; nenhum outro papel.
4. Fixar padrão com estimativa incompleta é recusado.
5. A taxa de overhead tem vigência por data, como as taxas do ADR-019 (início, fim derivado, sem retroagir quando já há taxa, cancelamento só antes de começar a valer).

## Restrições que surgiram no plan e nas correções do analyze

Ver `decisoes-autonomas.md`:

- **D1**: a recusa por estimativa incompleta responde `409 incomplete_estimate` sem detalhes no erro; as pendências ficam em `GET /variants/{id}/cost`.
- **D2**: reaproveitar só `CivilDate` e `Clock` do Resources.
- **D3**: `READ COMMITTED`, guardando as origens no snapshot.
- **D4**: uma rota `GET /variants/{id}/cost` para estimativa + padrão + preço + margens.
- **D5**: operação com tempo por unidade zero não exige taxa (custo zero, sem pendência).
- **D6**: 6 casas metade-para-o-par por linha; totais por soma; margens em 2 casas.
- **D7**: o ADR novo é o `ADR-022-custeio.md`; a migration é `0025_costing.sql`.
- **D8**: cabeçalho próprio `costing_overhead_schedules` para serializar inclusões de overhead.
- **D9**: invariante de permissões (`costing.read` ⇒ `inventory.costs.read` + `resources.read`).
- **D10**: precisão da taxa de overhead validada no domínio; `NUMERIC(15,6)` no banco não recusa 7 casas (arredonda), então não há teste de banco para isso.
- **D11**: migration e adapters entregues por TDD dentro das histórias.

## Ambiente local de teste

- PostgreSQL do `compose.yaml`: `docker compose up -d postgres`.
- Base dedicada `fdc_backend_test` (veja o README; nunca use a base principal). Variáveis:
  `export TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test` e `export DATABASE_URL=$TEST_DATABASE_URL`.
- O CI também roda testes ignorados específicos (por exemplo `team_management -- --ignored`, mailcatcher, seaweedfs). Veja `.github/workflows/ci.yml` e rode os que estiverem disponíveis localmente. Se um serviço não estiver disponível, registre isso como bloqueio, sem fingir que passou.
- Validador OpenAPI: um venv já existe em `/tmp/claude-1000/s/256238162366/scratchpad/openapi-venv` (use `/tmp/claude-1000/s/256238162366/scratchpad/openapi-venv/bin/python scripts/validate-openapi.py`). Se não existir, crie um venv fora do repositório e instale `scripts/requirements-openapi.txt`.

## Validação obrigatória

Rode exatamente os comandos do workflow `.github/workflows/ci.yml`:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo check --locked
cargo test --locked
cargo audit                      # se faltar: cargo install cargo-audit --version 0.23.0 --locked
python scripts/validate-openapi.py   # com o python do venv do validador
```

Rode também, antes, os testes focados de cada fatia:
- `cargo test --locked --lib costing`
- `cargo test --locked --lib identity`
- `cargo test --locked --test migrations`
- `cargo test --locked --test costing_api`
- `cargo test --locked --test architecture_boundaries`
- `cargo test --locked --test catalog_api --test inventory_api --test inventory_valuation_api --test resources_api --test engineering_api` (regressão: contratos existentes inalterados)

Depois rode os cenários de `quickstart.md`.

## Limites

- Não saia do escopo de `spec.md`/`tasks.md` (Ciclo 19).
- Não faça commit, push nem crie branch: o usuário não autorizou nesta etapa.
- Não remova, enfraqueça, ignore nem pule testes existentes ou novos para obter aprovação.
- Não altere a constituição (`.specify/memory/constitution.md`).
- Não altere os artefatos dos ciclos anteriores (`specs/001-*`, `specs/002-*`, `specs/003-*`) nem migrations já existentes (`0001`..`0024`).
- Marque P1-90..P1-94 como `[x]` em `docs/backend_parte_1_admin.md` só depois de todos os gates passarem (T046).

## Formato do relatório final

1. Número de rodadas de implement/converge, com as linhas `Converge rodada N: X tarefas anexadas`.
2. Tarefas concluídas (IDs).
3. Tarefas pendentes e o motivo.
4. Arquivos alterados e criados, agrupados por camada/contexto.
5. Migrations criadas.
6. Cada comando de validação executado, com o resultado real da última rodada (passou/falhou, contagem de testes, erros), e o que não foi executado e por quê.
7. Decisões registradas em `decisoes-autonomas.md` (as novas, D12+), com uma linha de justificativa cada.
8. Bloqueios externos.
