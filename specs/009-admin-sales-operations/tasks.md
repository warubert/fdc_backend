# Tasks: APIs administrativas de vendas e notificações de pedido (Parte 2 — Ciclo 8)

**Input**: Design documents from `specs/009-admin-sales-operations/`
**Prerequisites**: plan.md, spec.md, research.md, data-model.md, contracts/order-admin-api.md, quickstart.md

**Tests**: obrigatórios (AGENTS.md, constituição III). Cada tarefa de teste é escrita e executada **antes** da implementação e precisa falhar pelo motivo esperado. Testes só em `tests/`.

**Organization**: por user story da spec. US1, US2 e US3 são P1; US4 e US5, P2.

## Phase 1: Setup

- [X] T001 Conferir branch `feat/parte-2-ciclo-8-admin-vendas`, criar a base `fdc_backend_p2c8_test` (quickstart.md) e rodar `cargo test --locked` como linha de base; registrar falhas preexistentes em `specs/009-admin-sales-operations/decisoes-autonomas.md`
- [X] T002 Registrar o alvo `[[test]]` `order_admin_api` em `Cargo.toml` e criar `tests/integration/order_admin_api.rs` com o fixture (duas lojas, usuários de cada papel, catálogo, estoque, checkout de convidado e de consumidor, `ControlledClock`, limpeza), no padrão de `tests/integration/checkout_api.rs`

---

## Phase 2: Foundational (bloqueia todas as stories)

- [X] T003 Escrever em `tests/integration/migrations.rs` os testes de `0044`: cada regra de data-model.md aceita e recusada, pedidos anteriores preservados com `unfulfilled`, `UPDATE` em evento recusado, isolamento por tenant e cascata
- [X] T004 Criar `migrations/0044_order_operations_shipments.sql` conforme data-model.md: `data-model.md` `sales_orders.status`, `data-model.md` `sales_orders.payment_status`, `data-model.md` `sales_orders.confirmed_at`, `data-model.md` `sales_orders.cancelled_at`, `data-model.md` `sales_orders.cancel_reason`, `data-model.md` `sales_orders.cancel_note`, `data-model.md` `sales_orders.fulfillment_status`; `data-model.md` `shipping_shipments.id`, `data-model.md` `shipping_shipments.tenant_id`, `data-model.md` `shipping_shipments.order_id`, `data-model.md` `shipping_shipments.status`, `data-model.md` `shipping_shipments.carrier`, `data-model.md` `shipping_shipments.tracking_code`, `data-model.md` `shipping_shipments.shipped_at`, `data-model.md` `shipping_shipments.created_at`; `data-model.md` `shipping_tracking_events.tenant_id`, `data-model.md` `shipping_tracking_events.shipment_id`, `data-model.md` `shipping_tracking_events.position`, `data-model.md` `shipping_tracking_events.kind`, `data-model.md` `shipping_tracking_events.occurred_at`, `data-model.md` `shipping_tracking_events.recorded_at`, `data-model.md` `shipping_tracking_events.description`, `data-model.md` `shipping_tracking_events.carrier`, `data-model.md` `shipping_tracking_events.tracking_code`, `data-model.md` `shipping_tracking_events.actor_user_id`, `data-model.md` `shipping_tracking_events.idempotency_key`; `data-model.md` `inventory_stock_reservations.expires_at`, `data-model.md` `inventory_stock_reservations.release_reason`; `data-model.md` `inventory_stock_movements.reason_key`, `data-model.md` `inventory_stock_movements.reference_type`, `data-model.md` `inventory_stock_movements.reference_id`; `data-model.md` `admin_notification_events.event_type`, `data-model.md` `admin_notification_events.resource_type`; `data-model.md` `audit_events.action`, `data-model.md` `audit_events.entity_type` (preservando os valores vigentes de `migrations/0042_shipping_rules_quotes.sql`); índices e trigger. Fazer T003 passar
- [X] T005 [P] Escrever em `tests/unit/identity.rs` a matriz completa de `sales.orders.read` e `sales.orders.manage` por papel (FR-005)
- [X] T006 Acrescentar as permissões em `src/identity.rs` e fazer T005 passar
- [X] T007 [P] Escrever em `tests/unit/sales/order.rs` todas as transições de data-model.md (permitidas e proibidas, no prazo e fora dele), pagamento `pending` em `confirmed`, `sales_orders.cancel_note` obrigatória em `other` e a tradução dos motivos da loja para `store_cancelled` (FR-007, FR-009, FR-011)
- [X] T008 Implementar em `src/sales/order.rs` `Confirmed`, `FulfillmentStatus`, os motivos da loja e as decisões de confirmar, cancelar (consumidor e loja) e expedir; ajustar as leituras de `src/sales/infrastructure/orders.rs` e `src/sales/checkout.rs`; fazer T007 passar
- [X] T009 Escrever em `tests/integration/architecture_boundaries.rs`: `src/shipping/shipment.rs`, `src/sales/metrics.rs` e `src/sales/order.rs` sem sqlx/axum; `src/sales/admin.rs` alcança a identidade só pela porta; nenhuma fonte contém `UPDATE shipping_tracking_events`; os testes existentes permanecem intactos. Ler os arquivos em execução (não `include_str!`): os testes novos falham por arquivo ausente até T013, T014 e T028, e cada uma dessas tarefas faz o seu passar

**Checkpoint**: schema, permissões e domínio prontos; só os testes de T009 sobre arquivos futuros ainda falham.

---

## Phase 3: User Story 1 - Consulta (Priority: P1) 🎯 MVP

**Goal**: listar, filtrar e abrir pedidos. **Independent Test**: cenário 2 do quickstart.

- [X] T010 [P] [US1] Escrever em `tests/unit/sales/admin.rs`, com fakes, permissão exigida antes de qualquer leitura, validação de filtros e página, gravação da expiração no detalhe e `NotFound` (FR-001, FR-004, FR-005, FR-006)
- [X] T011 [P] [US1] Escrever em `tests/unit/sales/metrics.rs` a validação de `LocalDate` (formato, meses, bissextos) e de período (ordem, 366 dias)
- [X] T012 [US1] Escrever em `tests/integration/order_admin_api.rs` listagem com cada filtro e combinações (datas no fuso da loja, vencido não gravado como `expired`), paginação e ordem, detalhe com todos os campos, ausência de credenciais/hash/chave/conta/custo no JSON, `no-store`, `401`, `403` por papel, auditor lendo, `404` idêntico para outra loja e inexistente (FR-001 a FR-006, SC-002)
- [X] T013 [US1] Implementar `LocalDate` e `Period` em `src/sales/metrics.rs`; fazer T011 passar
- [X] T014 [US1] Implementar em `src/sales/admin.rs` as portas `StaffAccess`, `OrderAdminReader`, `StoreCalendar`, `ShipmentViewReader` e `OrderAdminService::{list,get}`; `SessionStaffAccess` em `src/identity/staff_access.rs`; `StoreCalendar` em `src/storefront/infrastructure.rs`; leitura em `src/sales/infrastructure/orders.rs`; fazer T010 passar
- [X] T015 [US1] Implementar `ShipmentViewReader` em `src/shipping/infrastructure/shipments.rs` (leitura da expedição e dos eventos do pedido; `None` sem expedição)
- [X] T016 [US1] Criar `src/presentation/orders_admin.rs` com as duas rotas `GET`, registrar em `src/presentation.rs` e montar em `src/bootstrap.rs`; fazer T012 passar

**Checkpoint**: a equipe consulta pedidos.

---

## Phase 4: User Story 2 - Confirmar e cancelar (Priority: P1)

**Goal**: operar o pedido sem afirmar pagamento. **Independent Test**: confirmar, cancelar e repetir.

- [X] T017 [P] [US2] Escrever em `tests/unit/sales/admin.rs` confirmar e cancelar com fakes: permissão de gestão, repetição sem efeito, vencido recusado, perda de corrida relida e motivo inválido (FR-007 a FR-011)
- [X] T018 [US2] Escrever em `tests/integration/order_admin_api.rs`: confirmação mantém `pending`, sobrevive às 72 h e mantém a reserva no disponível; cancelamento de aguardando e de confirmado libera reserva e cupom uma vez; `409` nas transições proibidas; auditoria única e sem dados pessoais; auditor recebe `403`; 20 confirmações/cancelamentos simultâneos com um vencedor (FR-007 a FR-012, SC-003, SC-007)
- [X] T019 [US2] Escrever em `tests/integration/checkout_api.rs`: pedido confirmado visto pelo consumidor com `expires_at` nulo, cancelamento por ele recusado com `order_not_cancellable`, motivo da loja como `store_cancelled` e observação ausente (FR-013)
- [X] T020 [US2] Em `src/inventory/infrastructure.rs`, tratar reserva sem prazo nas duas consultas de disponibilidade e criar `hold_reservations_on_connection`; em `src/sales/infrastructure/orders.rs`, criar as gravações condicionais de confirmação e de cancelamento pela loja
- [X] T021 [US2] Compor `confirm` e `cancel_by_store` em `src/order_transactions.rs` com auditoria, implementar a porta `OrderOperations` e `OrderAdminService::{confirm,cancel}` em `src/sales/admin.rs`; fazer T017 passar
- [X] T022 [US2] Acrescentar as rotas `confirm` e `cancel` em `src/presentation/orders_admin.rs` e ajustar o DTO de `src/presentation/checkout.rs`; fazer T018 e T019 passar

**Checkpoint**: pedidos confirmados e cancelados.

---

## Phase 5: User Story 3 - Expedição e rastreio (Priority: P1)

**Goal**: baixa física e histórico imutável. **Independent Test**: cenários 1, 4 e 5 do quickstart.

- [X] T023 [P] [US3] Escrever em `tests/unit/shipping/shipment.rs` tipos, situação resultante, eventos finais, instantes (futuro, anterior ao último), limites de texto, `info_corrected` com ao menos um campo e mantendo o omitido, limite de 200 eventos (FR-017, FR-019)
- [X] T024 [P] [US3] Escrever em `tests/unit/shipping/shipments.rs`, com fakes, permissão, chave ausente ou inválida, repetição igual e diferente, e mapeamento dos erros (FR-014, FR-020)
- [X] T025 [P] [US3] Escrever em `tests/unit/inventory.rs` e `tests/unit/inventory/application.rs` que `sale` é só saída e é recusado no movimento manual (FR-016)
- [X] T026 [US3] Escrever em `tests/integration/order_admin_api.rs`: expedição de dois itens (movimentos com referência, saldo, disponível inalterado, reservas `fulfilled`, projeção, auditoria); não confirmado, já expedido e saldo insuficiente em um item sem nenhuma baixa; `shipped_at` futuro ou anterior à confirmação recusado sem efeito; variante apagada; aviso de estoque baixo; repetição e conflito de chave; 20 expedições simultâneas com uma baixa; expedição contra cancelamento; cada evento, finais, histórico idêntico; filtro por `fulfillment_status`; cancelamento após expedir recusado (FR-014 a FR-021, SC-001, SC-003, SC-004, SC-005)
- [X] T027 [US3] Escrever em `tests/unit/sales/checkout.rs` o detalhe com e sem expedição e a falha da porta; em `tests/integration/checkout_api.rs`, a expedição no detalhe do consumidor e do convidado, sem autor, chave, IDs internos ou observação (FR-013a) e, em `tests/integration/inventory_api.rs`, `sale` recusado na entrada e `reference` na listagem de movimentos (FR-016)
- [X] T028 [US3] Implementar `src/shipping/shipment.rs`; fazer T023 passar
- [X] T029 [US3] Em `src/inventory.rs`, `src/inventory/application.rs` e `src/inventory/infrastructure.rs`, criar o motivo `Sale`, `ReleaseReason::Fulfilled` e `fulfill_order_on_connection` (trava e confere todos os saldos, grava um movimento com referência por item, atualiza o estoque baixo, encerra as reservas); expor `reference` em `src/presentation/inventory.rs`; fazer T025 passar
- [X] T030 [US3] Implementar `src/shipping/shipments.rs` (`ShipmentService`, portas) e a escrita em `src/shipping/infrastructure/shipments.rs`; fazer T024 passar
- [X] T031 [US3] Criar em `src/sales/infrastructure/orders.rs` a projeção condicional de `fulfillment_status`, que devolve `confirmed_at` e os itens a baixar, e compor `dispatch` e `add_event` em `src/order_transactions.rs` com auditoria
- [X] T032 [US3] Acrescentar as rotas de expedição em `src/presentation/orders_admin.rs`, `shipment` ao detalhe de `src/sales/checkout.rs` e `src/presentation/checkout.rs`, e a montagem em `src/bootstrap.rs`; fazer T026 e T027 passar

**Checkpoint**: pedido vai de novo a entregue.

---

## Phase 6: User Story 4 - Avisos (Priority: P2)

**Goal**: um aviso por fato e membro. **Independent Test**: checkout e cancelamento repetidos.

- [X] T033 [US4] Escrever em `tests/integration/order_admin_api.rs`: aviso de pedido novo e de cancelamento (consumidor e loja) para cada membro ativo, com o recurso `order` e só o número no texto; nenhum aviso em repetição, checkout recusado, confirmação ou expiração; checkouts simultâneos sem duplicar; e em `tests/integration/promotions_notifications_api.rs` a leitura dos novos tipos (FR-022 a FR-024)
- [X] T034 [US4] Acrescentar `OrderPlaced`, `OrderCancelled` e o recurso `Order` em `src/notifications.rs`, `src/notifications/infrastructure.rs` e `src/presentation/notifications.rs`
- [X] T035 [US4] Gravar os eventos em `src/order_transactions.rs` em `place`, `cancel` e `cancel_by_store`; fazer T033 passar

---

## Phase 7: User Story 5 - Indicadores (Priority: P2)

**Goal**: números que conferem com os pedidos. **Independent Test**: cenário 6 do quickstart.

- [X] T036 [P] [US5] Escrever em `tests/unit/sales/metrics.rs` o ticket médio (arredondamento, ausência sem vendas) e em `tests/unit/sales/admin.rs` permissão, período e `top` (FR-025 a FR-027)
- [X] T037 [US5] Escrever em `tests/integration/order_admin_api.rs` um conjunto conhecido em duas lojas: 23h30 e 00h30 locais, fuso diferente do padrão, todos os estados, vencido não gravado, cupom, produto apagado, empate no ranking, dias sem venda e período vazio, conferindo cada valor; `401`, `403` e `422` (FR-025 a FR-027, SC-006)
- [X] T038 [US5] Implementar `SalesMetrics` em `src/sales/metrics.rs`, a porta `SalesMetricsReader` em `src/sales/infrastructure/metrics.rs`, `OrderAdminService::metrics` em `src/sales/admin.rs` e a rota em `src/presentation/orders_admin.rs`; fazer T036 e T037 passar

---

## Phase 8: Polish & Cross-Cutting

- [X] T039 Escrever em `tests/integration/order_admin_api.rs` a jornada completa (quickstart, cenário 1; SC-001) e a captura de logs sem nome, e-mail, telefone, endereço, observação ou código de rastreio (FR-029), no padrão de `tests/integration/cart_api.rs`; corrigir o que falhar
- [X] T040 [P] Escrever `docs/decisions/ADR-035-operacao-de-pedidos-expedicao-e-indicadores.md` com o conteúdo de FR-030 e research.md R1 a R11, e marcar nos ADRs 003, 006, 010 e 034 o que ele altera
- [X] T041 [P] Criar `docs/openapi-admin-orders.yaml` com exemplos e as definições dos indicadores; atualizar `docs/openapi-public-storefront.yaml`, `docs/openapi-admin-inventory.yaml` e `docs/openapi-admin-notifications.yaml`; incluir o arquivo novo em `scripts/validate-openapi.py` se a lista for explícita; validar (FR-028)
- [X] T042 [P] Citar o ADR-035 em `docs/arquitetura_plano.md` (§5.8, §5.15, §5.18, §5.20) e documentar o comando de teste em `README.md`
- [X] T043 Rodar todos os gates de `.github/workflows/ci.yml`; só então marcar `[x]` P2-36 a P2-40 em `docs/backend_parte_2_loja.md`

---

## Dependencies & Execution Order

- Setup → Foundational → US1 → US2 → US3. US3 depende de US2 (só pedido confirmado é expedido).
- US4 depende de US2 (cancelamento pela loja). US5 depende de US1 (período) e US2 (venda é pedido confirmado).
- Polish depende de todas.
- Dentro de cada story, o teste vem antes da implementação que o faz passar.

## Parallel Example: User Story 3

```text
T023 tests/unit/shipping/shipment.rs
T024 tests/unit/shipping/shipments.rs
T025 tests/unit/inventory.rs
```

## Implementation Strategy

MVP: Setup, Foundational e US1. Depois US2 e US3 completam a operação; US4 e US5 são incrementos independentes entre si.
