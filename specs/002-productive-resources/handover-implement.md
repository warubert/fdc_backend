# Handover — implementação do Ciclo 17 (Recursos produtivos)

Você é o agente de implementação deste ciclo. Você não vê a conversa que gerou estes artefatos; tudo o que precisa está aqui e nos arquivos citados. Você é dono de toda a implementação: roda o implement, valida, roda o converge e repete até convergir.

## Objetivo

Implementar o Ciclo 17 da Parte 1 (P1-81 a P1-84) do backend FDC: registrar o ADR-019 (Resources) e criar o contexto `resources` com centros de trabalho, máquinas, funções e colaboradores (CRUD com ativação/inativação), e taxas por hora de mão de obra (por centro de trabalho) e de máquina (depreciação + energia + manutenção) com início de vigência, sem sobreposição, imutáveis, idempotentes e canceláveis só antes de começarem a valer. Inclui quatro permissões novas, o papel `production_manager`, dados de colaborador restritos à permissão própria, valores de taxa restritos a `inventory.costs.read`, OpenAPI e testes de domínio, aplicação, migration, arquitetura e HTTP + PostgreSQL (com concorrência e matriz entre tenants). Resultado esperado: todas as tarefas de `tasks.md` marcadas `[X]`, converge reportando **Converged** e todos os gates do CI passando na mesma rodada.

## Localização

- Raiz do repositório: `/home/will/projetos/fdc/fdc_backend`
- Branch atual: `feat/parte-1-ciclo-17-recursos-produtivos` (já criada a partir de `origin/main`; não crie outra)
- `FEATURE_DIR`: `/home/will/projetos/fdc/fdc_backend/specs/002-productive-resources` (também em `.specify/feature.json`)
- Artefatos:
  - `specs/002-productive-resources/spec.md` (requisitos FR-001..FR-022 e FR-012a, SC-001..SC-006, seção Clarifications)
  - `specs/002-productive-resources/plan.md`
  - `specs/002-productive-resources/tasks.md` (T001..T045)
  - `specs/002-productive-resources/data-model.md` (fonte canônica de campos e constraints)
  - `specs/002-productive-resources/contracts/resources.yaml` (contrato OpenAPI do ciclo; publicar em `docs/openapi-admin-resources.yaml`)
  - `specs/002-productive-resources/research.md` (decisões R1..R12)
  - `specs/002-productive-resources/quickstart.md` (cenários de validação)
  - `specs/002-productive-resources/decisoes-autonomas.md` (decisões D1..D9; acrescente as suas)

## Comandos speckit

Leia cada arquivo **inteiro** e siga-o à risca (são instruções, não skills do Claude Code; execute os scripts de `.specify/scripts/bash/` que eles mandarem). Não há `.specify/extensions.yml`, então não há hooks.

- implement: `/home/will/projetos/fdc/fdc_backend/.github/skills/speckit-implement/SKILL.md`
- converge: `/home/will/projetos/fdc/fdc_backend/.github/skills/speckit-converge/SKILL.md`

Quando um comando mandar pedir confirmação ou sugerir algo ao usuário, aplique a seção Autonomia abaixo.

## Fluxo obrigatório

1. Rode o `implement`: execute as tarefas de `tasks.md` em ordem e marque-as `[X]` ao concluir.
2. Rode os testes e gates do projeto e corrija o que falhar.
3. Rode o `converge`.
4. Se o converge anexou tarefas ou algum gate falhou, volte ao passo 1 (implement sobre as tarefas pendentes). Registre uma linha por rodada no relatório: `Converge rodada N: X tarefas anexadas`.
5. Termine somente quando o converge reportar **Converged** e todos os gates passarem na mesma rodada.
6. Se o converge anexar tarefas equivalentes às da rodada anterior por 3 rodadas seguidas, reavalie a causa, escolha uma resolução definitiva, registre-a e continue.

## Autonomia

Não pergunte nada ao usuário nem pare para pedir decisão. Decida pela opção mais conservadora e coerente com a documentação, a constituição, os ADRs, o spec e as decisões existentes, e registre cada decisão em `specs/002-productive-resources/decisoes-autonomas.md` (fase, contexto, opções, escolha, justificativa; continue a numeração a partir de D10). Só encerre sem convergir diante de um bloqueio externo impossível de contornar (serviço indisponível, credencial ausente, ferramenta que não pode ser instalada). Nesse caso, faça tudo o que for possível e descreva o bloqueio no relatório.

## Regras do projeto que não podem ser violadas

Fontes: `AGENTS.md` (canônico; `CLAUDE.md` aponta para ele), `.specify/memory/constitution.md`, `docs/arquitetura_plano.md` §5.10, `docs/backend_parte_1_admin.md` (Ciclo 17), ADR-003, ADR-007, ADR-009, ADR-016, ADR-017 e ADR-018 em `docs/decisions/`. Resumo:

- **TDD Red-Green-Refactor**: antes de cada implementação, escreva/adapte o teste, rode-o e confirme que falha pelo motivo esperado; implemente o mínimo; rode de novo; refatore. Mudanças só documentais (ADR, README, plano) usam verificação objetiva, sem teste artificial.
- **Organização dos testes**: nenhum corpo de teste em `src/`. Unitários em `tests/unit/` espelhando `src/` (ligados por `#[cfg(test)] #[path = "..."] mod tests;`); integração em `tests/integration/`, registrada no `Cargo.toml`. Não deixe testes duplicados nem desativados silenciosamente.
- **Arquitetura**: monólito modular; domínio (`src/resources.rs`) sem Axum, SQLx, HTTP, DTOs ou `async fn`; aplicação com casos de uso, autorização e portas; infraestrutura com SQL; presentation com handlers finos. Um contexto não lê nem escreve tabelas de outro: a auditoria usa `record_audit_event_on_connection` de `src/identity/infrastructure.rs` (como Inventory e Promotions). Sem `GenericRepository`, sem traits por struct, sem dependências novas (data civil própria, research.md R2).
- **Rust**: `Result` e erros tipados; nada de `unwrap()`/`expect()`/`panic!` em caminhos de entrada, banco, rede ou configuração; decimal exato (`rust_decimal`), nunca `f32`/`f64` para dinheiro; não expor `sqlx::Transaction` ao domínio/aplicação.
- **Multi-tenancy**: toda tabela com `tenant_id`, FKs compostas `(tenant_id, id)`, índices com `tenant_id`; tenant sempre da sessão/membership, nunca do cliente; recurso de outro tenant responde `404` idêntico ao inexistente.
- **Segurança**: autenticação, autorização e entitlement separados; dados de colaborador só com `resources.employees.read`/`resources.employees.manage`; valores de taxa só com `inventory.costs.read`; nenhuma rota pública; erros e logs sem SQL, segredos ou dado pessoal de colaborador; auditoria só com IDs.
- **Concorrência e idempotência**: inclusão de taxa serializada por `SELECT ... FOR UPDATE` na linha do recurso + índice único parcial; `Idempotency-Key` com resposta original na repetição e `409` com dados diferentes; teste concorrente com PostgreSQL real.
- **Contratos**: rotas em `/api/v1/admin/resources/...`; OpenAPI alinhado ao comportamento; códigos refinados via `ApiError::refined` (ADR-016).
- **Escopo**: só o Ciclo 17. Sem apontamentos, overhead, custo de produto, turnos, capacidade, ficha técnica ou anonimização de colaborador.

## Decisões tomadas no clarify (usuário)

1. A taxa de mão de obra se vincula ao **centro de trabalho**; não há taxa por função nem por colaborador; não se guarda remuneração individual.
2. Permissões novas `resources.read`, `resources.manage`, `resources.employees.read`, `resources.employees.manage`. Papel novo `production_manager` com as quatro + `inventory.costs.read` (e `notifications.read`, decisão D5). `owner` e `administrator`: as quatro. `auditor`: só `resources.read`. Nenhum outro papel recebe permissões de Resources.
3. Colaborador guarda só nome, função e matrícula interna opcional (única por tenant). Sem CPF, contato, endereço, nascimento ou salário.
4. Taxa só pode ser cancelada antes de começar a valer (início > hoje UTC); fica no histórico como cancelada. Taxa vigente/passada nunca muda.

## Restrições que surgiram no plan/analyze (ver `decisoes-autonomas.md`)

- D1: `CivilDate` próprio + coluna `DATE` + porta `Clock` (data UTC); sem `chrono`/`time`.
- D2: reajuste (recurso que já tem taxa não cancelada) não pode começar antes de hoje UTC; a primeira taxa pode ser passada; toda taxa nova começa depois do início da última não cancelada.
- D3: só o código é único em centros e máquinas (por tenant, sem caixa); nome de função é único.
- D4: inativar centro não altera suas máquinas.
- D6: `PUT` só recusa referência inativa (`409 inactive_reference`) quando troca para uma referência inativa diferente da atual.
- D7: "hoje" é a data UTC.
- D8: `hourly_rate` enviado no corpo da taxa de máquina é ignorado; a resposta traz a soma calculada.
- D9: o caso "leitura de recursos sem custo" é testado na aplicação pela tabela pura `required_permissions`, porque nenhum papel o representa.
- Ordem de respostas: `401` → `403` → `422` → `404` → `409`. Códigos refinados: `duplicate_code`, `duplicate_name`, `duplicate_registration_code`, `inactive_reference`, `inactive_resource`, `rate_not_after_latest`, `rate_before_today`, `rate_already_effective`, `idempotency_key_reused`.
- Migration `0022_resources.sql`: copiar a lista vigente de papéis da 0012 (acrescentar `production_manager`) e a lista vigente de ações/tipos de auditoria da 0021 (acrescentar as de research.md R9), preservando todos os valores atuais.
- O ADR-019 vem antes de qualquer código de produção (Fase 2 de `tasks.md`).

## Validação obrigatória

Ambiente: o PostgreSQL do `compose.yaml` já está em execução (`docker compose ps`). Use a base dedicada de teste, nunca a principal:

```bash
export TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test
export DATABASE_URL=$TEST_DATABASE_URL
export APP_ENV=local
export JWT_SECRET=ci-test-jwt-signing-secret-that-is-long-enough
```

(Confira no `README.md` e em `.github/workflows/ci.yml` as variáveis exatas que os testes de integração exigem; se a base `fdc_backend_test` não existir, crie-a como o README descreve.)

Testes focados primeiro (`cargo test --locked --lib resources`, `cargo test --locked --lib identity`, `cargo test --locked --test migrations`, `cargo test --locked --test resources_api`, `cargo test --locked --test team_management`, `cargo test --locked --test architecture_boundaries`), depois todos os gates do CI (os mesmos de `.github/workflows/ci.yml`):

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo check --locked
cargo test --locked
cargo audit
python scripts/validate-openapi.py
```

`cargo-audit` 0.23.0 já está instalado. O validador OpenAPI exige as dependências de `scripts/requirements-openapi.txt`; já existe um venv pronto em `/tmp/claude-1000/s/070205214720/scratchpad/openapi-venv` (use `/tmp/claude-1000/s/070205214720/scratchpad/openapi-venv/bin/python scripts/validate-openapi.py`); se ele não existir, crie um venv fora do repositório como o README descreve.

## Limites

- Não sair do escopo de `spec.md`/`tasks.md` (Ciclo 17).
- Não fazer commit, push nem criar branch.
- Não remover, pular nem enfraquecer testes existentes ou novos.
- Não alterar a constituição.
- Não alterar `Cargo.lock`/dependências nem a toolchain.
- Marcar P1-81..P1-84 como `[x]` em `docs/backend_parte_1_admin.md` só depois de todos os gates passarem.

## Formato do relatório final

1. Número de rodadas de implement/converge, com as linhas `Converge rodada N: X tarefas anexadas`.
2. Tarefas concluídas (IDs).
3. Tarefas pendentes e o motivo.
4. Arquivos criados/alterados (agrupados por camada/contexto).
5. Migrations criadas.
6. Cada comando de validação executado e o resultado real da última rodada (número de testes passados/falhos, saída relevante de falhas).
7. Decisões registradas em `decisoes-autonomas.md` (as novas, D10 em diante, com uma linha de justificativa cada).
8. Bloqueios externos, se houver.
