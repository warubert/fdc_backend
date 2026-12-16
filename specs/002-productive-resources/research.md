# Research — Ciclo 17: Recursos produtivos

Decisões técnicas e de política que resolvem o que o spec deixou para o plano. As decisões de produto vieram do clarify (spec, seção Clarifications); as demais estão também em [decisoes-autonomas.md](decisoes-autonomas.md).

## R1. Contexto dono e módulos

- **Decision**: novo contexto `resources` com `src/resources.rs` (domínio puro), `src/resources/application.rs` (casos de uso e porta de repositório), `src/resources/infrastructure.rs` (PostgreSQL) e `src/presentation/resources.rs` (rotas e DTOs). O serviço `ResourcesService` é composto em `src/bootstrap.rs` como os demais contextos.
- **Rationale**: ADR-017 define Resources (arquitetura §5.10) como dono de colaboradores, funções, centros de trabalho, máquinas e taxas. A estrutura repete a de `materials`, que tem o mesmo tipo de CRUD com ativação/inativação.
- **Alternatives considered**: colocar recursos dentro de `materials` ou `inventory` (rejeitado: mistura donos, viola §5.10); um módulo por entidade (rejeitado: fragmenta um contexto pequeno sem ganho).

## R2. Data civil sem nova dependência

- **Decision**: a vigência usa um value object de domínio `CivilDate` (ano, mês, dia), com parse/format estrito `YYYY-MM-DD`, validação de calendário gregoriano (inclusive anos bissextos), faixa 2000-01-01 a 9999-12-31 e `Ord`. No PostgreSQL a coluna é `DATE`; a infraestrutura grava com `$n::date` a partir do texto e lê com `to_char(col, 'YYYY-MM-DD')`. A data atual em UTC vem de uma porta `Clock` da aplicação (`SystemClock` calcula a data UTC a partir de `SystemTime` com o algoritmo de dias desde a época; os testes usam relógio fixo).
- **Rationale**: o crate não tem `chrono` nem `time` e o SQLx não está com essas features; AGENTS.md proíbe adicionar dependências sem necessidade. O projeto já troca instantes como texto (`to_char`).
- **Alternatives considered**: adicionar `chrono`/`time` (rejeitado: dependência nova para um tipo simples); guardar a data como texto (rejeitado: perde validação e ordenação no banco); obter "hoje" do banco dentro do repositório (rejeitado: a regra ficaria na infraestrutura e não seria testável com fakes).

## R3. Taxas: unidade, precisão e composição

- **Decision**: taxas em BRL por hora, `NUMERIC(15,6)` não negativo, até 6 casas decimais; valor com mais casas é recusado (`422`), nunca arredondado. Máximo 999.999.999,999999. A taxa de máquina tem três componentes obrigatórios (`depreciation_per_hour`, `energy_per_hour`, `maintenance_per_hour`); `hourly_rate` é a soma exata, calculada pelo domínio e protegida por `CHECK` no banco. Zero é um valor válido e explícito.
- **Rationale**: o ADR-007 já usa 6 casas sem arredondamento para quantidades; custos médios do ADR-018 têm 6 casas. Arredondamento a centavos só ocorrerá no cálculo de valores (Ciclos 19 e 21), conforme ADR-018.
- **Alternatives considered**: taxa por minuto (rejeitado: valores pequenos perdem legibilidade; apontamentos convertem minutos em horas); 2 casas (rejeitado: força arredondamento antes do cálculo); componente "outros" (rejeitado: abre espaço para dupla contagem com overhead).

## R4. Vigência e não sobreposição

- **Decision**: cada taxa tem só `effective_from`; o fim é derivado (dia anterior ao início da próxima taxa não cancelada do mesmo recurso e tipo). Regras de inclusão, aplicadas pelo domínio sobre a lista de taxas não canceladas carregada sob lock:
  1. `effective_from` deve ser estritamente posterior ao início da última taxa não cancelada do recurso;
  2. se o recurso já tem taxa não cancelada, `effective_from` deve ser maior ou igual à data atual UTC (impede encurtar retroativamente o período de uma taxa que já valeu; ver decisão autônoma D2);
  3. a primeira taxa de um recurso pode ter qualquer data válida, inclusive passada.
  Recurso inativo não recebe taxa (`409` com código refinado `inactive_resource`); violações de 1 e 2 respondem `409` com `rate_not_after_latest` e `rate_before_today`.
  No banco: `UNIQUE (tenant_id, <recurso>_id, effective_from) WHERE cancelled_at IS NULL`. A serialização é feita com `SELECT ... FOR UPDATE` na linha do centro de trabalho ou da máquina antes de ler as taxas.
- **Rationale**: um início só por taxa torna a sobreposição impossível por construção, e o lock da linha do recurso serializa inclusões concorrentes (mesma estratégia do saldo no Ciclo 16). A regra 2 cumpre "taxa nova não reescreve a anterior" (P1-82).
- **Alternatives considered**: intervalos com `daterange` e `EXCLUDE USING gist` (rejeitado: exige editar o fim da taxa anterior, o que reescreve a taxa; requer `btree_gist`); permitir início retroativo livre (rejeitado: altera a taxa vigente em datas já passadas).

## R5. Cancelamento de taxa futura

- **Decision**: `POST .../rates/{rate_id}/cancel` cancela a taxa se `effective_from > hoje (UTC)`; grava `cancelled_at` e `cancelled_by_user_id`. Cancelar taxa já cancelada devolve `200` com o estado atual, sem novo evento de auditoria. Taxa com início hoje ou no passado: `409` com código refinado `rate_already_effective`. A taxa cancelada continua no histórico com `status: cancelled` e é ignorada pela taxa vigente e pelas regras de R4. Exige as mesmas permissões do registro (R7).
- **Rationale**: resposta do clarify (Q4). O cancelamento é a única mutação em uma taxa e não altera valores nem datas.
- **Alternatives considered**: `DELETE` físico (rejeitado: perde histórico e auditoria).

## R6. Idempotência da inclusão de taxa

- **Decision**: a inclusão exige o cabeçalho `Idempotency-Key` (UUID), como os movimentos de Inventory. `UNIQUE (tenant_id, idempotency_key)` em cada tabela de taxas. Repetição com a mesma chave e os mesmos dados (recurso, data, valores) devolve `201` com a taxa original, sem nova taxa nem novo evento de auditoria; com dados diferentes, `409` com código refinado `idempotency_key_reused`. Cabeçalho ausente ou inválido: `422`. A chave é verificada antes das regras de vigência, para que a repetição de uma taxa já aceita não seja recusada por R4.
- **Rationale**: FR-015; segue o padrão do ADR-018 (R8).
- **Alternatives considered**: chave no corpo (rejeitado: diverge do padrão de Inventory).

## R7. Permissões, papéis e visibilidade de valores

- **Decision** (clarify Q2):
  - Novas permissões: `resources.read`, `resources.manage`, `resources.employees.read`, `resources.employees.manage`.
  - Novo papel `production_manager`: as quatro + `inventory.costs.read` + `notifications.read`.
  - `owner` e `administrator`: as quatro. `auditor`: `resources.read`. Demais papéis: nenhuma.
  - Centros, máquinas, funções: leitura `resources.read`; escrita `resources.manage`.
  - Colaboradores: leitura `resources.employees.read`; escrita `resources.employees.manage`. A escrita de colaborador também valida a função (sem exigir `resources.read`, porque a função vem por ID e a resposta só traz nome da função).
  - Taxas: histórico e taxa vigente exigem `resources.read` **e** `inventory.costs.read`; inclusão e cancelamento exigem `resources.manage` **e** `inventory.costs.read`. As respostas de centros e máquinas nunca contêm valores de taxa, então não há campos condicionais.
  - As permissões exigidas por operação ficam numa tabela pura (`required_permissions(operation) -> &[Permission]`) na aplicação, testável sem papéis.
  - Ordem de verificação: autenticação (`401`) → permissões (`403`) → validação do corpo (`422`) → existência no tenant (`404`) → regras (`409`).
  - Migration atualiza `memberships_role_key_check` e `team_invitations_role_key_check` para aceitar `production_manager`; o papel pode ser atribuído por convite e por troca de papel (exceto `owner`, como hoje).
- **Rationale**: dados de colaboradores com permissão própria (§5.10, P1-81); custo restrito à permissão de custo (ADR-017/018).
- **Alternatives considered**: ver opções do clarify Q2.

## R8. Cadastros, unicidade e estados

- **Decision**:
  - Centro de trabalho: `name` (1–100, trim), `code` (1–30, trim, sem caracteres de controle) único por tenant via índice único em `(tenant_id, lower(code))`, `description` opcional (≤ 500). Nome não é único (decisão autônoma D3).
  - Máquina: `name` (1–100), `code` (mesma regra, unicidade própria das máquinas), `work_center_id` obrigatório, ativo e do mesmo tenant (FK composta `(tenant_id, work_center_id)`). Pode mudar de centro por `PUT` para centro ativo.
  - Função: `name` (1–100) único por tenant via `(tenant_id, lower(name))`.
  - Colaborador: `name` (1–200), `job_function_id` obrigatório (FK composta), `registration_code` opcional (1–30, trim; vazio vira ausente) único por tenant via índice único parcial em `(tenant_id, lower(registration_code)) WHERE registration_code IS NOT NULL`.
  - Todos têm `status` `active|inactive`, `created_at`, `updated_at`. Mudança de estado por `PUT .../status` com `{status}` (padrão de Materials). Mudar para o estado atual devolve `200` sem alteração e sem auditoria.
  - Referência a recurso inativo em criação ou troca (máquina → centro inativo; colaborador → função inativa): `409` com código refinado `inactive_reference`. Manter a mesma referência já inativa num `PUT` que não a troca é permitido.
  - Código ou nome duplicado: `409` com código refinado `duplicate_code` (centros, máquinas), `duplicate_name` (funções) ou `duplicate_registration_code` (colaboradores).
  - Inativar centro com máquinas ativas é permitido; as máquinas não mudam (decisão autônoma D4).
  - Não há `DELETE` de recurso nem de taxa.
- **Rationale**: FR-003 a FR-007; padrões de ADR-007 e ADR-016.

## R9. Auditoria

- **Decision**: eventos em `audit_events`, na mesma transação, via `record_audit_event_on_connection` do Identity (adapter explícito, como Inventory e Promotions). Ações: `resources.work_center.created|updated|status_changed`, `resources.machine.created|updated|status_changed`, `resources.job_function.created|updated|status_changed`, `resources.employee.created|updated|status_changed`, `resources.labor_rate.created|cancelled`, `resources.machine_rate.created|cancelled`. Tipos de entidade: `work_center`, `machine`, `job_function`, `employee`, `labor_rate`, `machine_rate`. O evento só guarda IDs; nenhum nome ou matrícula de colaborador. A migration estende as constraints `audit_events_action_check` e `audit_events_entity_type_check` mantendo todos os valores atuais.
- **Rationale**: FR-020; ADR-003.

## R10. Listagens, paginação e consulta de taxa vigente

- **Decision**: listagens com `limit` (padrão 25, máx. 100) e `offset` (máx. `MAX_PAGE_OFFSET` = 10.000), filtro opcional `status`, ordem `lower(code)` (centros e máquinas), `lower(name)` (funções e colaboradores) com desempate por `id`. Máquinas aceitam filtro `work_center_id`. Histórico de taxas: paginado da mesma forma, ordem `effective_from` crescente, inclui canceladas. Taxa vigente: `GET .../rates/effective?date=YYYY-MM-DD` (obrigatório) devolve `200` com `{date, rate}` onde `rate` é a taxa ou `null` quando não há taxa vigente (nunca zero implícito). Data inválida: `422`.
- **Rationale**: FR-013, FR-021; padrões de paginação existentes.

## R11. Contrato HTTP e documentação

- **Decision**: rotas em `/api/v1/admin/resources/...` (ver [contracts/resources.yaml](contracts/resources.yaml)); o contrato final é publicado em `docs/openapi-admin-resources.yaml` e validado por `scripts/validate-openapi.py` (que já valida todo `docs/openapi-*.yaml`). O contrato de Identity (`docs/openapi-admin-identity.yaml`) passa a listar `production_manager` nos enums de papel. Novo ADR `docs/decisions/ADR-019-recursos-produtivos.md`; ADR-003 recebe nota de status com as permissões e o papel novos; ADR-017 recebe nota de que os papéis de Resources foram decididos no ADR-019; o plano da Parte 1 marca P1-81 a P1-84 somente depois dos gates.
- **Rationale**: constituição IV; padrão dos ciclos anteriores.

## R12. Testes

- **Decision**:
  - Domínio (`tests/unit/resources.rs`): validação de nomes/códigos, `CivilDate` (parse, bissexto, ordem, faixa), composição da taxa de máquina, precisão, regras de inclusão de R4, cancelamento de R5, taxa vigente numa data (limites).
  - Aplicação com fakes (`tests/unit/resources/application.rs`): autorização de cada caso de uso por papel, colaboradores invisíveis sem permissão própria, taxas exigindo custo, `404` entre tenants, idempotência, relógio fixo.
  - Identity (`tests/unit/identity.rs`): matriz de permissões com `production_manager` e as novas permissões.
  - Integração (`tests/integration/resources_api.rs`, registrado no `Cargo.toml`): HTTP + PostgreSQL real com todos os endpoints, matriz entre tenants, permissões por papel, idempotência, concorrência de inclusões de taxa sobrepostas e auditoria sem PII.
  - Migrations (`tests/integration/migrations.rs`): constraints, FKs compostas, unicidade e checks.
  - Arquitetura (`tests/integration/architecture_boundaries.rs`): domínio `resources.rs` sem `sqlx`/`axum`/`async fn`; infraestrutura usa `record_audit_event_on_connection` e não escreve em `audit_events` diretamente nem em tabelas de outros contextos.
- **Rationale**: AGENTS.md (TDD e organização de testes), constituição III.
