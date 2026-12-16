# Handover — Implementação do Ciclo 18 da Parte 1 (ficha técnica e roteiro versionados por variante)

Você é o agente de implementação. Você não viu a conversa que produziu estes artefatos; tudo o que precisa está aqui e nos arquivos indicados. Você é dono de toda a implementação: roda o implement, valida, roda o converge e repete até convergir.

## Objetivo

Implementar o Ciclo 18 da Parte 1 (P1-85 a P1-89). O primeiro passo é registrar o ADR-021 (Product Engineering). Depois vem o novo contexto `engineering`: por variante do Catalog, versões numeradas que contêm juntas a ficha técnica e o roteiro.
- **Ficha técnica (itens)**: material, tipo `direct_material`/`packaging`, quantidade por unidade normalizada na unidade-base sem arredondar e perda planejada percentual.
- **Roteiro (operações)**: sequência, centro de trabalho, máquina opcional do mesmo centro e tempos em minutos.

As versões seguem o ciclo rascunho → aprovada → obsoleta, com no máximo uma vigente por variante, versão aprovada imutável, revisão, cópia entre variantes e APIs administrativas documentadas e isoladas por loja.

Resultado esperado: todas as tarefas de `tasks.md` marcadas `[X]`, o converge reportando **Converged** e todos os gates do CI passando na mesma rodada.

## Localização

- Raiz do repositório: `/home/will/projetos/fdc/fdc_backend`
- Branch atual: `feat/parte-1-ciclo-18-ficha-tecnica-roteiro` (criada a partir de `origin/main`; não crie outra)
- `FEATURE_DIR`: `specs/003-bom-routing-versions` (também registrado em `.specify/feature.json`)
- Artefatos:
  - `specs/003-bom-routing-versions/spec.md` (requisitos FR-001..FR-030, SC-001..SC-006, clarificações)
  - `specs/003-bom-routing-versions/plan.md`
  - `specs/003-bom-routing-versions/tasks.md` (T001..T039)
  - `specs/003-bom-routing-versions/data-model.md`
  - `specs/003-bom-routing-versions/contracts/engineering.yaml`
  - `specs/003-bom-routing-versions/quickstart.md`
  - `specs/003-bom-routing-versions/research.md` (decisões R1..R18)
  - `specs/003-bom-routing-versions/decisoes-autonomas.md` (D1..D10; acrescente as suas)
  - `specs/003-bom-routing-versions/checklists/requirements.md`
- Ciclo anterior, como referência de padrões (não o altere): `specs/002-productive-resources/`, `src/resources*`, `tests/integration/resources_api.rs`, `migrations/0022_resources.sql`.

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

Não pergunte nada ao usuário nem pare para pedir decisão. Decida pela opção mais conservadora e coerente com a documentação, a constituição, os ADRs, o spec e as decisões já registradas. Registre cada decisão em `specs/003-bom-routing-versions/decisoes-autonomas.md`, continuando a numeração (D11, D12…), com fase, contexto, opções, escolha e justificativa.

Só encerre sem convergir diante de um bloqueio externo impossível de contornar (serviço indisponível, credencial ausente, ferramenta que não pode ser instalada). Nesse caso, faça tudo o que for possível e descreva o bloqueio no relatório.

## Regras do projeto que não podem ser violadas

Fontes: `AGENTS.md` (fonte de verdade; `CLAUDE.md` aponta para ele), `.specify/memory/constitution.md` (1.1.0), `docs/arquitetura_plano.md` §5.9, `docs/backend_parte_1_admin.md` (Ciclo 18) e os ADRs `docs/decisions/ADR-003`, `ADR-004`, `ADR-005`, `ADR-007`, `ADR-016`, `ADR-017`, `ADR-018` e `ADR-019`. Resumo:

- **TDD Red-Green-Refactor**:
  - Escreva o teste primeiro, rode e confirme que falha pelo motivo esperado.
  - Implemente o mínimo, rode de novo e refatore.
  - Nunca implemente comportamento antes de observar a falha.
  - Mudanças só documentais (ADR, README, docs) têm verificação objetiva, sem teste artificial.
- **Organização dos testes**:
  - Todo corpo de teste fica em `tests/`.
  - Unitários vão em `tests/unit/` espelhando `src/`. No `src/` fica só `#[cfg(test)] #[path = "..."] mod tests;`.
  - Integração vai em `tests/integration/`, registrada em `Cargo.toml` (`[[test]]`).
  - Não deixe testes duplicados nem desativados silenciosamente.
- **Arquitetura**:
  - Monólito modular com camadas próprias:
    - domínio puro em `src/engineering.rs` (sem `sqlx`, `axum`, `presentation`, `reqwest`, `async fn`);
    - aplicação em `src/engineering/application.rs`;
    - infraestrutura em `src/engineering/infrastructure.rs`;
    - HTTP fino em `src/presentation/engineering.rs`.
  - Engineering nunca lê nem escreve tabelas de Catalog, Materials, Resources ou `audit_events`. Ela usa os adapters `pub(crate) *_on_connection` criados nos contextos donos (research.md R8) e `record_audit_event_on_connection` do Identity.
  - Não exponha `sqlx::Transaction` à aplicação.
  - Nada de `GenericRepository`, traits por struct ou dependências novas.
- **Rust**:
  - Nada de `unwrap()`/`expect()`/`panic!` em caminhos que dependem de entrada, banco ou configuração (em testes é permitido, como no restante do repositório).
  - Use decimal exato (`rust_decimal`), nunca `f32`/`f64`, e nunca arredonde: entrada com casas demais é recusada.
- **Multi-tenancy**:
  - Toda tabela tem `tenant_id`, FKs compostas, índices iniciados em `tenant_id` e o tenant vindo da sessão.
  - O `tenant_id` do cliente é ignorado.
  - Recurso de outra loja responde `404` idêntico ao inexistente, inclusive referências no corpo.
- **Segurança**:
  - Permissões `engineering.read`/`engineering.manage` definidas no código.
  - Nenhuma rota pública.
  - Nenhuma resposta com custo, valor de estoque ou taxa.
  - Erros sem SQL nem detalhes internos.
- **Concorrência e idempotência**:
  - Lock `FOR UPDATE` do cabeçalho da variante em toda transição.
  - Índices únicos parciais (uma vigente, um rascunho).
  - Revisão otimista no `PUT` e na aprovação.
  - `Idempotency-Key` na criação.
  - Aprovar e tornar obsoleta são idempotentes por estado (research.md R4–R6).
- **Imutabilidade**: gatilhos no banco impedem alterar versão aprovada/obsoleta, seus itens e operações (data-model.md › Gatilhos).
- **Contrato**: rotas em `/api/v1/admin/engineering`, OpenAPI publicado em `docs/openapi-admin-engineering.yaml` e coerente com o comportamento real.
- **Escopo**: somente o Ciclo 18. Nada de custo, ordem de produção, reserva de estoque, MRP ou capacidade.

## Decisões do clarify (sessão 2026-12-16, tomadas pelo usuário)

1. Perda planejada: percentual sobre a quantidade líquida, 0 ≤ p < 100, até 4 casas, sem arredondar. A necessidade bruta é derivada.
2. Embalagem de fabricação: tipo no item (`direct_material` | `packaging`). O cadastro do Materials não muda.
3. Permissões: `engineering.read` e `engineering.manage` (aprovar, revisar, copiar e tornar obsoleta fazem parte de gerir).
   - `owner`, `administrator` e `production_manager` recebem ambas.
   - `auditor` recebe só leitura.
   - Nenhum outro papel recebe.
4. Ficha e roteiro são versionados juntos, numa única versão.
5. Tempos das operações em minutos, decimal com até 6 casas, sem arredondar.

## Restrições que surgiram no plan e nas correções do analyze

Ver `decisoes-autonomas.md`:

- **D1**: cabeçalho por variante com contador e lock.
- **D2**: `PUT` integral com `revision`, que a aprovação também exige.
- **D3**: `Idempotency-Key` guardado em `engineering_creation_requests`.
- **D4**: revisão e cópia não verificam referências ativas. O `PUT` verifica só as novas ou trocadas; a aprovação verifica todas.
- **D5**: máquina pertence ao centro da operação, verificado por adapter. Não há FK composta máquina-centro.
- **D6**: as regras rodam sob lock no repositório, chamando o domínio puro.
- **D7**: limites e códigos HTTP de research.md R7/R13. O ADR novo é o ADR-021.
- **D8**: variante arquivada bloqueia criação e aprovação. Edição e exclusão de rascunho e a obsolescência continuam permitidas.
- **D9**: repetir um `PUT` já aplicado responde `409 stale_revision`. "Número de edição" (`revision`) é diferente de "revisão" (nova versão).
- **D10**: `CHECK (origin <> 'empty' OR source_version_id IS NULL)` com `ON DELETE SET NULL (source_version_id)`. O gatilho permite só essa alteração em versões aprovadas. Se a remoção do tenant em cascata falhar por FK `RESTRICT`, use `NO ACTION` nessas FKs.

## Ambiente local de teste

- PostgreSQL do `compose.yaml` (`postgres:17.5-alpine`): `docker compose up -d postgres`.
- Base dedicada `fdc_backend_test` (veja o README; nunca use a base principal). Variáveis:
  `export TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test` e `export DATABASE_URL=$TEST_DATABASE_URL`.
- O CI também roda testes ignorados específicos (`team_management -- --ignored`, mailcatcher, seaweedfs). Veja `.github/workflows/ci.yml` e rode os que estiverem disponíveis localmente. Se um serviço não estiver disponível, registre isso como bloqueio, sem fingir que passou.
- Validador OpenAPI: um venv já existe em `/tmp/claude-1000/s/364421606151/scratchpad/openapi-venv`. Se não existir, crie um venv fora do repositório e instale `scripts/requirements-openapi.txt`.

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
- `cargo test --locked --lib engineering`
- `cargo test --locked --lib identity`
- `cargo test --locked --test migrations`
- `cargo test --locked --test engineering_api`
- `cargo test --locked --test architecture_boundaries`

Depois rode os cenários de `quickstart.md`.

## Limites

- Não saia do escopo de `spec.md`/`tasks.md` (Ciclo 18).
- Não faça commit, push nem crie branch: o usuário não autorizou nesta etapa.
- Não remova, enfraqueça, ignore nem pule testes existentes ou novos para obter aprovação.
- Não altere a constituição (`.specify/memory/constitution.md`).
- Não altere os artefatos dos ciclos anteriores (`specs/001-*`, `specs/002-*`).
- Marque P1-85..P1-89 como `[x]` em `docs/backend_parte_1_admin.md` só depois de todos os gates passarem (T038).

## Formato do relatório final

1. Número de rodadas de implement/converge, com as linhas `Converge rodada N: X tarefas anexadas`.
2. Tarefas concluídas (IDs).
3. Tarefas pendentes e o motivo.
4. Arquivos alterados e criados, agrupados por camada/contexto.
5. Migrations criadas.
6. Cada comando de validação executado, com o resultado real da última rodada (passou/falhou, contagem de testes, erros), e o que não foi executado e por quê.
7. Decisões registradas em `decisoes-autonomas.md` (as novas, D11+), com uma linha de justificativa cada.
8. Bloqueios externos.
