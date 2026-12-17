# Research: Ordens de produção — planejamento e reserva

Decisões técnicas do Ciclo 20 (P1-95 a P1-99). Decisões de produto: seção *Clarifications* do [spec.md](spec.md). Decisões tomadas sem consulta: [decisoes-autonomas.md](decisoes-autonomas.md).

## R1 — Contexto e módulos

- **Decision**: novo contexto `production` em `src/production.rs` (domínio puro), `src/production/application.rs` (casos de uso `ProductionService`, porta `ProductionRepository`) e `src/production/infrastructure.rs` (`PgProductionRepository`); rotas em `src/presentation/production.rs`. As reservas ficam no Inventory: domínio em `src/inventory/reservation.rs` (necessidade, disponibilidade e decisão tudo-ou-nada) e persistência em `src/inventory/reservation_infrastructure.rs` (adapters `pub(crate) *_on_connection` e o repositório da consulta de disponibilidade por material).
- **Rationale**: mesmo desenho dos contextos industriais anteriores (`resources`, `engineering`, `costing`); ADR-017 coloca reservas no Inventory e proíbe Production de escrever em tabelas de estoque.
- **Alternatives**: reservas dentro de `production` (rejeitado: viola ADR-017/§5.8); serviço de aplicação do Inventory chamado pela Production (rejeitado: reautorização com permissões que `production_manager` não tem e não roda na mesma transação — mesmo motivo do research R2 do Ciclo 19).

## R2 — Portas entre contextos

- **Decision**: `PgProductionRepository` usa, na mesma transação, somente adapters dos contextos donos:
  - Catalog: `variant_status_on_connection` (existente, `FOR SHARE`) na criação, no planejamento e na liberação.
  - Product Engineering: `current_specification_on_connection` (existente) na criação, na atualização da especificação e no planejamento; o snapshot copia itens e operações dessa leitura.
  - Materials: `material_base_units_on_connection` (existente) para a unidade-base do snapshot; `lock_material_active_on_connection` (existente, `FOR SHARE`) na liberação.
  - Resources: `work_center_status_on_connection` e `machine_profile_on_connection` (existentes, `FOR SHARE`) na liberação.
  - Costing: novo `current_standard_cost_id_on_connection(tenant, variant) -> Option<StandardCostId>` (lê o ponteiro do cabeçalho `costing_variant_cost_headers`, sem lock e sem valores).
  - Inventory: novos `reserve_materials_on_connection`, `release_reservations_on_connection`, `material_availability_on_connection` (R5).
  - Identity: `record_audit_event_on_connection` (existente).
- **Rationale**: padrão já protegido pelo teste arquitetural (um contexto não cita tabelas privadas de outro).
- **Alternatives**: views compartilhadas (rejeitado: acoplam esquema).

## R3 — Estados e transições

- **Decision**: domínio define todos os estados do ADR — ordem: `draft`, `planned`, `released`, `in_progress`, `paused`, `completed`, `closed`, `cancelled`; operação: `pending`, `in_progress`, `paused`, `completed`. Transições da ordem (tabela completa no ADR-023): `draft→planned`, `draft→cancelled`, `planned→released`, `planned→cancelled`, `released→in_progress` (C21), `released→cancelled`, `in_progress→paused` (C21), `paused→in_progress` (C21), `in_progress→completed` (C22), `completed→closed` (C22). Ordem iniciada não é cancelada (deve ser concluída/encerrada no Ciclo 22). Operação: `pending→in_progress`, `in_progress→paused`, `paused→in_progress`, `in_progress→completed` (C21). Neste ciclo só as transições de planejamento e cancelamento têm caso de uso e rota; as demais existem no domínio (função pura `ProductionOrderStatus::can_transition_to`) e são testadas como tabela, sem rota.
- **Rationale**: aceite de P1-95/P1-96; separar estado da ordem, da operação e do estoque (§5.11).
- **Alternatives**: cancelar ordem iniciada (rejeitado: material consumido e apontamentos ficariam sem destino; o encerramento do Ciclo 22 libera reservas remanescentes).

## R4 — Snapshot e imutabilidade

- **Decision**: a ordem guarda `specification_version_id` (FK composta para `engineering_specification_versions`) e `specification_version_number` (copiado da leitura da versão vigente) desde a criação. No planejamento, copia para `production_order_materials` (posição, material, tipo, quantidade-base por unidade, unidade-base, perda planejada, necessidade total) e `production_order_operations` (sequência, nome, centro, máquina, preparação, tempo por unidade, tempo total planejado, estado `pending`). Gatilhos: recusam `UPDATE`/`DELETE` em `production_order_materials`; em `production_order_operations` recusam `DELETE` e qualquer `UPDATE` que não seja só da coluna `status` por uma transição válida da operação (usado a partir do Ciclo 21; colunas de execução entram nas migrations daquele ciclo); em `production_orders` recusam mudar `variant_id`, `quantity`, `due_date`, `specification_version_id` e `note` fora de `draft`, recusam `standard_cost_id` alterado depois de definido, recusam `DELETE` e só aceitam as transições de estado da tabela do R3. Exceção `pg_trigger_depth() > 1` para a remoção do tenant em cascata (técnica da 0022/0024/0025).
- **Rationale**: FR-008, FR-012; versões aprovadas já são imutáveis (ADR-021), mas o snapshot protege a ordem e serve à auditoria e ao reprocessamento de custos (§5.11).
- **Alternatives**: referenciar só a versão (rejeitado: as operações da ordem precisam de estado próprio e o aceite pede snapshot); snapshot JSON (rejeitado: sem FKs nem constraints).

## R5 — Reservas, disponibilidade e concorrência

- **Decision**: tabela `inventory_material_reservations` (id, tenant_id, material_id, `origin_kind = 'production_order'`, `origin_id`, quantidade-base `NUMERIC CHECK (> 0 AND scale ≤ 6)`, `status` `active|released`, `released_at`, `released_by_user_id`, `release_reason`, autor e instante de criação). Índice único `(tenant_id, origin_kind, origin_id, material_id)`; índice parcial `(tenant_id, material_id) WHERE status = 'active'`. Sem FK para `production_orders` (Inventory não depende do esquema de Production); FK composta para `materials`.
  - `reserve_materials_on_connection(tenant, origin, actor, &[(MaterialId, Decimal)])`: ordena por `material_id`, garante a linha de saldo (`INSERT ... ON CONFLICT DO NOTHING`, como o movimento) e trava cada linha com `SELECT ... FOR UPDATE` (o mesmo lock dos movimentos, ADR-018), soma as reservas ativas e chama o domínio `ReservationRequest::evaluate` (tudo-ou-nada). Se faltar, devolve as faltas sem gravar; senão insere as reservas.
  - `release_reservations_on_connection(tenant, origin, actor, reason)`: `UPDATE ... SET status='released', released_by_user_id, released_at, release_reason WHERE status='active'` (no cancelamento, `reason` = motivo do cancelamento da ordem) e devolve quantas liberou (zero = idempotente). Não trava saldo (liberar só aumenta a disponibilidade).
  - `material_availability_on_connection(tenant, &[MaterialId], excluding_origin)`: saldo, reservado ativo (total e o da própria origem) e disponível, sem lock.
- **Rationale**: a ordem de lock por `material_id` evita deadlock entre liberações; o lock da linha de saldo serializa reserva e movimento sem lock novo; FR-017/FR-018.
- **Alternatives**: `SERIALIZABLE` ou advisory lock (rejeitado: convenção do projeto); coluna `reserved_quantity` na linha de saldo (rejeitado: duplica a soma e exige manutenção em dois lugares); FK para a ordem (rejeitado: dependência do dono para o consumidor).

## R6 — Necessidade total e arredondamento

- **Decision**: `necessidade = base_quantity × (1 + planned_loss_percent / 100) × quantity`, calculada com `rust_decimal` multiplicando antes de dividir (`base × (100 + perda) × quantidade / 100`) e arredondada **para cima** a 6 casas (`RoundingStrategy::ToPositiveInfinity`). Tempo total planejado da operação = `setup_minutes + per_unit_minutes × quantity`, exato (escala ≤ 6 preservada, pois a quantidade é inteira).
- **Rationale**: FR-009; nunca reservar menos que a ficha exige.
- **Alternatives**: metade-para-o-par (rejeitado: pode reservar abaixo da necessidade).

## R7 — Número sequencial

- **Decision**: tabela `production_order_counters (tenant_id PK, next_number)`; criação faz `INSERT ... ON CONFLICT DO NOTHING` e `UPDATE ... SET next_number = next_number + 1 RETURNING next_number - 1`, na transação da criação (lock de linha). Índice único `(tenant_id, number)`.
- **Rationale**: FR-005; número nunca reaproveitado; padrão de cabeçalho travado do ADR-021.
- **Alternatives**: `MAX(number)+1` (rejeitado: corrida); sequence global (rejeitado: não é por loja).

## R8 — Idempotência e concorrência dos comandos

- **Decision**: criação exige `Idempotency-Key` (UUID), guardada na própria ordem com índice único `(tenant_id, idempotency_key)` (ordens nunca são apagadas). Antes de inserir, `pg_advisory_xact_lock` no escopo da chave (como movimentos de estoque) e busca: mesma chave e mesmo pedido (variante, quantidade, prazo, observação) → devolve a original (`201`, sem auditoria); pedido diferente → `409 idempotency_key_reused`. Editar, atualizar especificação e planejar travam a ordem `FOR UPDATE` e exigem `revision` (incrementado a cada sucesso; `stale_revision`); o estado é verificado antes do `revision` (ordem fora de `draft` → `invalid_transition` mesmo com `revision` antigo), e no planejamento a ordem é: estado → `revision` → variante arquivada → versão vigente. Liberar e cancelar travam a ordem `FOR UPDATE`; repetição no estado de destino devolve a ordem sem gravação.
- **Rationale**: FR-007, FR-021, FR-022; serializa liberação × cancelamento da mesma ordem.
- **Alternatives**: tabela própria de chaves (desnecessária: não há exclusão de ordem).

## R9 — Custo padrão congelado na liberação

- **Decision**: `production_orders.standard_cost_id` nulo até a liberação, FK composta para `costing_standard_costs (tenant_id, id)`; `CHECK` exige não nulo nos estados `released` em diante (exceto `cancelled` vindo de `draft`/`planned`). A liberação lê o ponteiro com `current_standard_cost_id_on_connection`; ausente → `409 no_standard_cost`. Respostas mostram só `standard_cost_id`.
- **Rationale**: clarify Q1 (padrão + variação); FR-019a, FR-029.
- **Alternatives**: copiar o valor do padrão para a ordem (rejeitado: duplica o snapshot imutável do Costing e exporia custo a quem só tem `production.read`).

## R10 — Ordem das verificações na liberação

- **Decision**: `401` → `403` → `404` (ordem) → lock da ordem → já `released`? devolve → estado ≠ `planned` → `409 invalid_transition` → variante (`FOR SHARE`) arquivada → `archived_variant` → materiais/centros/máquinas inativos → `inactive_reference` → padrão vigente ausente → `no_standard_cost` → reserva tudo-ou-nada → falta → `insufficient_availability`. Tudo na mesma transação `READ COMMITTED`, sem I/O externo.
- **Rationale**: determinismo dos testes; regra mais barata primeiro.

## R11 — Permissões

- **Decision**: `Permission::ProductionRead` (`production.read`) e `Permission::ProductionManage` (`production.manage`) em `src/identity.rs`; `owner`, `administrator`, `production_manager` ambas; `auditor` só leitura (clarify Q3). Escrever exige ambas. Rota do Inventory exige `inventory.stock.read`. Teste da matriz em `tests/unit/identity.rs`.
- **Rationale**: paridade com ADR-021/ADR-022.

## R12 — Contrato HTTP

- **Decision**: base `/api/v1/admin/production` (OpenAPI `docs/openapi-admin-production.yaml`): `POST/GET /orders`, `GET/PUT /orders/{order_id}`, `POST /orders/{order_id}/refresh-specification`, `POST /orders/{order_id}/plan`, `GET /orders/{order_id}/availability`, `POST /orders/{order_id}/release`, `POST /orders/{order_id}/cancel`. Inventory: `GET /api/v1/admin/inventory/materials/{material_id}/availability` (acrescentado a `docs/openapi-admin-inventory.yaml`). Códigos: `422 validation_error`; `409 invalid_transition`, `stale_revision`, `no_current_specification`, `specification_not_current`, `archived_variant`, `inactive_reference`, `no_standard_cost`, `insufficient_availability`, `not_planned`, `idempotency_key_reused`. Ordem: `401` → `403` → `422` → chave de idempotência → `404` → regras. Listas: array simples com `limit` ≤ 100 e `offset` ≤ 10.000, ordenadas por número decrescente. Decimais como texto JSON.
- **Rationale**: FR-025 a FR-027; convenções do ADR-016 e dos contextos industriais.

## R13 — Migration

- **Decision**: `migrations/0026_production.sql`: tabelas de Production (`production_order_counters`, `production_orders`, `production_order_materials`, `production_order_operations`) e `inventory_material_reservations`; FKs compostas por tenant (variante, versão, material, centro, máquina, padrão, usuários com `RESTRICT`); índices com `tenant_id` (lista por estado/prazo/variante); gatilhos do R4; ampliação de `audit_events_action_check` e `audit_events_entity_type_check` copiando a lista vigente da 0025. Remoção do tenant em cascata coberta por teste.

## R14 — Auditoria

- **Decision**: ações `production.order.created`, `production.order.updated`, `production.order.specification_refreshed`, `production.order.planned`, `production.order.released`, `production.order.cancelled` (tipo `production_order`, `entity_id` = ordem), gravadas por `record_audit_event_on_connection`, que não guarda detalhes. A trilha das reservas está nas próprias linhas de `inventory_material_reservations` (autor e instante de criação e de liberação, motivo), na mesma transação do evento; repetições idempotentes não auditam.

## R15 — Testes

- **Decision**: domínio em `tests/unit/production.rs` e `tests/unit/inventory/reservation.rs`; aplicação com fakes em `tests/unit/production/application.rs`; integração `tests/integration/production_api.rs` (registrar `[[test]]`), com liberações concorrentes reais (várias tarefas `tokio` com `Barrier`), cancelamento idempotente, matriz cross-tenant e permissões; `tests/integration/migrations.rs` (constraints, gatilhos, cascata, auditoria) e `tests/integration/inventory_api.rs` (disponibilidade por material e movimentos existentes inalterados com reserva); `architecture_boundaries.rs` (Production não cita tabelas de outros contextos; rotas só sob o prefixo administrativo).
