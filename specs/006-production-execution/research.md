# Research — Ciclo 21: execução da produção e apontamentos

Decisões técnicas que resolvem o Technical Context do [plan.md](plan.md). Decisões de produto estão no [spec.md](spec.md) (Clarifications); decisões tomadas sem consulta, em [decisoes-autonomas.md](decisoes-autonomas.md).

## R1 — Consumo da reserva: coluna `consumed_quantity` na reserva do Inventory

- **Decision**: `inventory_material_reservations` ganha `consumed_quantity NUMERIC NOT NULL DEFAULT 0` com `0 ≤ consumed_quantity ≤ quantity` e escala ≤ 6. O gatilho de atualização passa a aceitar, além de `active → released`, a mudança só de `consumed_quantity` enquanto a reserva está `active` (aumento no consumo, redução no estorno). A disponibilidade passa a ser `saldo físico − Σ (quantity − consumed_quantity)` das reservas ativas; o índice parcial de reservas ativas continua servindo. A liberação no cancelamento (Ciclo 20) continua igual (ordem cancelada nunca tem consumo, porque só ordem iniciada consome e ordem iniciada não é cancelada).
- **Rationale**: a reserva é do Inventory (ADR-023) e precisa expor o restante sem somar outra tabela a cada lock; uma coluna na mesma linha, travada `FOR UPDATE`, mantém a consistência sob concorrência.
- **Alternatives considered**: tabela de baixas de reserva no Inventory (soma a cada avaliação, mais um join no caminho quente); liberar parcialmente criando nova reserva (quebra a unicidade origem+material do Ciclo 20); guardar o consumo só em Production (o Inventory não saberia o restante e a disponibilidade ficaria errada).

## R2 — Porta do Inventory para produção

- **Decision**: novos adapters `pub(crate)` em `src/inventory/reservation_infrastructure.rs`, todos sobre `&mut PgConnection` da transação de Production:
  - `consume_for_origin_on_connection(tenant, origin, material, actor, movement_key, quantity_base, input, has_reason)` — garante e trava a linha de saldo do material (`FOR UPDATE`), trava a reserva ativa da origem para o material (se houver), decide a divisão pela função pura de domínio `ConsumptionSplit::evaluate` (em `src/inventory/reservation.rs`), grava a saída valorizada por `record_material_movement_on_connection` com motivo `production_consumption` e incrementa `consumed_quantity`. Devolve `{movement_id, from_reservation, over_planned}` ou o motivo da recusa (`ReasonRequired`, `Insufficient`).
  - `record_production_loss_on_connection(...)` — mesma trava de saldo; aceita só se saldo físico ≥ quantidade e disponível livre ≥ quantidade; grava saída `production_loss`; não toca a reserva (decisão D3).
  - `return_to_origin_on_connection(tenant, origin, material, actor, movement_key, quantity_base, input, original_value, restore_reserved)` — grava entrada `production_return` com `EntryCost::Value(|value_delta original|)` (ou sem custo, D2) e reduz `consumed_quantity` em `restore_reserved` (que é exatamente o `from_reservation` do apontamento original).
- **Rationale**: Production nunca escreve em tabelas de estoque (ADR-017/023); o lock da linha de saldo é o mesmo dos movimentos (ADR-018) e da reserva (ADR-023 R5), então consumo, reserva e movimento manual se serializam sem lock novo.
- **Alternatives considered**: Production chamar o caso de uso HTTP de movimento (transação separada, não atômica); um adapter genérico "movimento com origem" sem a regra de reserva (a regra de divisão ficaria fora do dono).

## R3 — Divisão do consumo (função pura de domínio)

- **Decision**: `ConsumptionSplit::evaluate(quantity, reserved_remaining_for_origin, on_hand, reserved_remaining_total, has_reason)`:
  - `from_reservation = min(quantity, reserved_remaining_for_origin)`; `over_planned = quantity − from_reservation`.
  - Se `over_planned > 0` e não há motivo → `ReasonRequired`.
  - Disponível livre depois de baixar a parte reservada = `on_hand − (reserved_remaining_total − from_reservation) − from_reservation` = `on_hand − reserved_remaining_total`. Exige `on_hand ≥ quantity` e `on_hand − reserved_remaining_total ≥ over_planned` → senão `Insufficient`.
  - A perda usa `evaluate_loss(quantity, on_hand, reserved_remaining_total)`: `on_hand ≥ quantity` e `on_hand − reserved_remaining_total ≥ quantity`.
- **Rationale**: regra D2 do ADR-023 testável sem banco; exemplos do spec (65,625 m reservados, 60 m + 10 m) viram testes de tabela.
- **Alternatives considered**: permitir excedente só limitado ao saldo físico (invadiria reservas de outras ordens).

## R4 — Motivos de movimento de produção

- **Decision**: o `CHECK` de `reason_key` de `inventory_material_stock_movements` ganha `production_consumption`, `production_loss` e `production_return`; o enum `MaterialStockMovementReason` ganha as três variantes. As rotas manuais de movimento continuam recusando esses motivos como entrada (`422`), porque só o Inventory, pela porta de produção, os grava. As listagens de movimentos do Inventory passam a poder devolvê-los; `docs/openapi-admin-inventory.yaml` documenta os novos valores (mudança aditiva).
- **Rationale**: rastreabilidade do movimento pela sua causa; nenhuma regra existente muda.
- **Alternatives considered**: reutilizar `internal_use`/`loss`/`return` (confunde movimentos manuais com produção e permitiria falsificar a origem pela rota manual).

## R5 — Chave de idempotência do movimento

- **Decision**: o movimento gerado por um apontamento usa como `idempotency_key` o `id` (UUID v4 gerado no servidor) do apontamento; a devolução do estorno usa um UUID v4 gerado no servidor e gravado no apontamento (`return_movement_id`). A idempotência de cara para o cliente é a do apontamento (R6).
- **Rationale**: a chave do cliente é por tipo de apontamento; a dos movimentos é por loja inteira — reutilizar a chave do cliente colidiria entre tipos.
- **Alternatives considered**: UUID v5 derivado da chave do cliente (mais complexo sem ganho).
- **FK para o movimento**: os apontamentos têm FK composta `(tenant_id, movement_id)` para `inventory_material_stock_movements`, como os recebimentos do Procurement (0013). É integridade referencial declarada no banco, não leitura nem escrita de tabela alheia pelo código: Production só obtém o `movement_id` devolvido pela porta do Inventory.

## R6 — Idempotência e ordem de locks dos apontamentos

- **Decision**: cada tabela de apontamento tem `UNIQUE (tenant_id, idempotency_key)` (escopo por loja e por tipo, D3 do ADR-023). Sequência na transação `READ COMMITTED`:
  1. `pg_advisory_xact_lock(hashtextextended('<tenant>:production:<tipo>:<chave>', 0))`;
  2. busca pela chave: existe com mesmos dados → devolve o original (`replayed`), sem auditoria; dados diferentes → `idempotency_key_reused`;
  3. `SELECT … FROM production_orders … FOR UPDATE` (ordem da loja; senão `404`) e checa `in_progress` (`order_not_in_progress`);
  4. validações de operação/recursos/material;
  5. porta do Inventory (trava a linha de saldo e a reserva);
  6. insere o apontamento e a auditoria.
  O lock da ordem vem antes dos locks de estoque, como na liberação do Ciclo 20 (ordem → saldos por `material_id`); um consumo trava um único saldo, então não há ciclo de espera com liberações nem com movimentos manuais.
- **Rationale**: mesmo padrão dos movimentos e da criação de ordem; o lock da ordem serializa apontamentos com pausa/conclusão (apontamento nunca entra numa ordem que acabou de ser pausada).
- **Alternatives considered**: `SERIALIZABLE` com retry (rejeitado no Ciclo 20 pelo mesmo motivo); lock só no saldo (pausa concorrente poderia passar).

## R7 — Estorno como colunas do próprio apontamento

- **Decision**: cada tabela de apontamento ganha `reversed_at`, `reversed_by_user_id`, `reversal_reason`, `reversal_idempotency_key` (e, em consumo/perda, `return_movement_id`), todos nulos juntos ou preenchidos juntos. Gatilho: o apontamento é imutável, exceto preencher uma vez essas colunas (de nulas para preenchidas); nunca volta. `UNIQUE (tenant_id, reversal_idempotency_key)` por tabela dá a idempotência por tipo de estorno. Estorno: advisory lock da chave de estorno → replay (mesma chave, mesmo apontamento e mesmo motivo → devolve; senão `idempotency_key_reused`) → lock da ordem (`in_progress`) → lock do apontamento `FOR UPDATE` → já estornado → `already_reversed` → efeito no Inventory → update.
- **Rationale**: "estorno total, uma única vez, vinculado ao original" (clarify Q1) vira invariável de linha protegida pelo banco; a consulta do original já traz o estorno.
- **Alternatives considered**: tabela única de estornos com `entry_kind`/`entry_id` polimórfico (sem FK real); lançamento negativo como novo apontamento (somas e "uma única vez" mais frágeis).

## R8 — Snapshot das taxas

- **Decision**: mão de obra usa `labor_rates_effective_on_connection` (centro da operação, data de trabalho) e grava `labor_rate_id` (FK composta para a taxa) e `hourly_rate` copiado; máquina usa `machine_rates_effective_on_connection` e grava `machine_rate_id`, `hourly_rate`, `depreciation_rate`, `energy_rate`, `maintenance_rate`. Sem taxa vigente: colunas nulas juntas (`has_rate = false`). O valor (horas × taxa) não é calculado nem exposto neste ciclo.
- **Rationale**: ADR-019 (taxa por centro/máquina, vigência por data), ADR-022 (incompleto em vez de zero, snapshots); cópia dos valores torna o apontamento autossuficiente para o Ciclo 22 mesmo que leituras de taxa mudem de forma.
- **Alternatives considered**: só a referência à taxa (taxas são imutáveis, mas o snapshot explícito é o padrão do Costing); taxa do dia do registro (a regra de negócio é o dia do trabalho).

## R9 — Validação de recursos

- **Decision**: novo adapter `employee_profile_on_connection` em `src/resources/infrastructure.rs` (status do colaborador e da função); `work_center_status_on_connection` e `machine_profile_on_connection` existentes. Lidos com `FOR SHARE` na transação do apontamento para que uma inativação concorrente espere ou seja vista. Referência inexistente na loja → `404`; inativa → `inactive_reference`; máquina de outro centro → `machine_not_in_work_center`.
- **Rationale**: ADR-019 (recurso inativo não é referenciado em novos registros); leitura pelo dono (ADR-017).
- **Alternatives considered**: leitura sem lock (inativação concorrente poderia passar; custo do `FOR SHARE` é baixo).

## R10 — Estados de execução

- **Decision**: domínio (`src/production.rs`) ganha `start`, `pause(reason)`, `resume` da ordem e `start/pause/resume/complete` da operação, sobre a tabela de transições já existente (repetição para o mesmo estado → `TransitionOutcome::Unchanged`). Operação só muda com ordem `in_progress` (`order_not_in_progress`) e sem dependência de sequência (clarify Q3). Persistência: `production_orders` ganha `started_by_user_id`/`started_at` (presentes juntos e obrigatórios de `in_progress` em diante); tabela `production_order_pauses` (um registro por pausa: autor, instante, motivo; retomada preenche autor e instante; no máximo uma pausa aberta por ordem por índice único parcial). `production_order_operations` ganha `started_at/by` (primeiro início), `completed_at/by` e `status_changed_at/by`; o gatilho passa a aceitar essas colunas junto com a mudança de estado.
- **Rationale**: histórico de pausas consultável sem depender só da auditoria; gatilhos do Ciclo 20 já aceitam as transições do Ciclo 21.
- **Alternatives considered**: colunas de última pausa na ordem (perde histórico); eventos genéricos de estado (desnecessário).

## R11 — Quantidade e unidade

- **Decision**: consumo e perda recebem `quantity` (decimal em texto, > 0, ≤ 6 casas) e `unit_code`; a unidade precisa ser a base ou uma conversão habilitada do material (`material_unit_profile_on_connection`); a conversão para a base é exata e com ≤ 6 casas, senão `422` (mesma regra do `MaterialStockMovement`). Horas: decimal em texto, `0 < h ≤ 24`, ≤ 4 casas. Data de trabalho: `AAAA-MM-DD`, `data de início da ordem (UTC) ≤ data ≤ hoje (UTC)`, senão `422`. Refugo: inteiro 1..1.000.000. Motivos: 1..500 caracteres, sem espaços nas pontas.
- **Rationale**: ADR-007/018 (unidades, 6 casas), ADR-019 (data civil UTC).

## R12 — Contrato HTTP

- **Decision**: sob `/api/v1/admin/production/orders/{order_id}`:
  - `POST /start`, `POST /pause` (`{reason}`), `POST /resume` → `200` com a ordem (incluindo operações e pausas).
  - `POST /operations/{operation_id}/start|pause|resume|complete` → `200` com a operação.
  - `POST|GET /material-consumptions`, `POST /material-consumptions/{id}/reverse`.
  - `POST|GET /material-losses`, `POST /material-losses/{id}/reverse`.
  - `POST|GET /labor-entries`, `POST /labor-entries/{id}/reverse`.
  - `POST|GET /machine-entries`, `POST /machine-entries/{id}/reverse`.
  - `POST|GET /scrap-entries`, `POST /scrap-entries/{id}/reverse`.
  - `GET /material-usage` (por material: necessidade, reservado, baixado da reserva, reserva restante, acima do planejado, perdas — líquidos de estornos; sem custo).
  Criação e estorno exigem `Idempotency-Key` (UUID) → `201` (também na repetição). Listas: `limit` ≤ 100 (padrão 50), `offset` ≤ 10.000, ordem `recorded_at, id` crescente. Ordem de verificação `401 → 403 → 422 → chave → 404 → 409`. Novos códigos `409`: `order_not_in_progress`, `operation_not_started`, `reason_required`, `already_reversed`, `machine_not_in_work_center`; reutilizados: `invalid_transition`, `inactive_reference`, `insufficient_availability`, `idempotency_key_reused`. Respostas sem custo, valor ou taxa; consumo/perda trazem `movement_id` e, se estornados, `return_movement_id`. OpenAPI: `docs/openapi-admin-production.yaml` (acréscimo a partir de `contracts/production-execution.yaml`).
- **Rationale**: padrão do Ciclo 20 (ADR-016/023).

## R13 — Auditoria

- **Decision**: ações novas em `audit_events` (lista vigente da 0026 + novas): `production.order.started`, `production.order.paused`, `production.order.resumed`, `production.operation.started`, `production.operation.paused`, `production.operation.resumed`, `production.operation.completed`, `production.material_consumption.recorded|reversed`, `production.material_loss.recorded|reversed`, `production.labor_entry.recorded|reversed`, `production.machine_entry.recorded|reversed`, `production.scrap_entry.recorded|reversed`. Tipos de entidade novos: `production_operation`, `production_material_consumption`, `production_material_loss`, `production_labor_entry`, `production_machine_entry`, `production_scrap_entry`. Metadados sem custo nem PII além do id do colaborador.
- **Rationale**: FR-024 e trilha de auditoria de P1-102.

## R14 — Permissões

- **Decision**: `ProductionOperation` ganha `Execute` (mapeada para `production.read` + `production.manage`, clarify Q2); leituras usam `Read`. Nenhuma mudança em papéis.

## R15 — Testes

- **Decision**: domínio em `tests/unit/production.rs` (transições de execução, value objects de horas/data/motivo/refugo) e `tests/unit/inventory/reservation.rs` (`ConsumptionSplit`, perda, devolução); aplicação com fakes em `tests/unit/production/application.rs` (autorização, ordem de verificação, idempotência, estados, estorno); migração em `tests/integration/migrations.rs` (constraints, gatilhos, FKs, remoção do tenant); HTTP + PostgreSQL em `tests/integration/production_api.rs` (fluxo, concorrência — consumos simultâneos da mesma ordem/material e de ordens diferentes, mesma chave em paralelo, pausa × apontamento —, matriz cross-tenant, ausência de custo); `tests/integration/inventory_api.rs` (novos motivos listados e recusados na rota manual; disponibilidade com consumo); `architecture_boundaries.rs` (Production não cita tabelas de outros contextos).
