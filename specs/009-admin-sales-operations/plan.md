# Implementation Plan: APIs administrativas de vendas e notificações de pedido (Parte 2 — Ciclo 8)

**Branch**: `feat/parte-2-ciclo-8-admin-vendas` | **Date**: 2026-12-28 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/009-admin-sales-operations/spec.md`

## Summary

Entregar P2-36 a P2-40: consulta e operação administrativa de pedidos (Sales), expedição única e rastreio append-only (Shipping), baixa física por movimento de venda (Inventory), avisos de pedido novo e cancelado na inbox (Notifications) e indicadores calculados na leitura (Sales). O pedido ganha o estado `confirmed` (pagamento segue `pending`, prazo e expiração da reserva deixam de valer) e uma projeção `fulfillment_status`. Toda escrita entre contextos passa por `src/order_transactions.rs`, que compõe funções `*_on_connection` dos donos, sem SQL próprio. O consumidor passa a ver a expedição no detalhe do próprio pedido.

## Technical Context

**Language/Version**: Rust 1.100.1 (toolchain do CI)

**Primary Dependencies**: Axum 0.8, SQLx 0.9, tokio, rust_decimal, serde, async-trait, thiserror, uuid, tracing. **Nenhuma dependência nova.**

**Storage**: PostgreSQL 17; `migrations/0044_order_operations_shipments.sql` ([data-model.md](data-model.md))

**Testing**: unitários em `tests/unit/` espelhando `src/`; integração com PostgreSQL real em `tests/integration/order_admin_api.rs` (alvo novo), mais `migrations`, `checkout_api`, `inventory_api`, `promotions_notifications_api`, `architecture_boundaries`; `scripts/validate-openapi.py`

**Target Platform**: servidor Linux (monólito HTTP)

**Project Type**: web-service (backend modular)

**Performance Goals**: listagem e indicadores com número fixo de consultas, apoiados em índice `(tenant_id, created_at DESC, id DESC)`; período máximo de 366 dias

**Constraints**: nenhuma rede dentro de transação; instantes de comparação vêm do `Clock`; `sales` não importa `identity::application` nem contém `shipping_`; `shipping` não importa `inventory::infrastructure` nem `sales::infrastructure` (testes de arquitetura existentes, que não mudam); erros estáticos (ADR-016)

**Scale/Scope**: 7 rotas administrativas novas; 1 detalhe público ampliado; 2 tabelas novas

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| Princípio | Avaliação | Status |
|---|---|---|
| I. Monólito modular e ownership | Sales: estados do pedido, projeção e indicadores. Shipping: expedição e eventos. Inventory: baixa e reservas. Notifications: inbox. Composição só em `order_transactions`. Domínio puro em `sales/order.rs` e `shipping/shipment.rs` | ✅ |
| II. Isolamento e autorização | Tenant da sessão; `sales.orders.read`/`sales.orders.manage` conferidas no caso de uso; `404` único; respostas sem credenciais, conta ou custo; avisos sem dados pessoais | ✅ |
| III. Test-first | Cada implementação precedida de teste que falha: domínio, aplicação com fakes, migration, HTTP + PostgreSQL, concorrência, arquitetura | ✅ |
| IV. Contratos e integridade | `/api/v1/admin`; OpenAPI novo e atualizados; `UPDATE` condicional com vencedor único; chave de idempotência por loja; eventos imutáveis por trigger; auditoria na transação | ✅ |
| V. Simplicidade | Sem worker, broker, tabela derivada, papel novo ou expedição parcial | ✅ |

Re-check pós-design: sem violações.

## Project Structure

### Documentation (this feature)

```text
specs/009-admin-sales-operations/
├── plan.md, research.md, data-model.md, quickstart.md
├── contracts/order-admin-api.md
├── checklists/requirements.md
├── decisoes-autonomas.md
└── tasks.md
```

### Source Code (repository root)

```text
migrations/0044_order_operations_shipments.sql
src/
├── identity.rs                      # permissões SalesOrdersRead/SalesOrdersManage e matriz
├── identity/staff_access.rs         # NOVO: SessionStaffAccess implementa sales::admin::StaffAccess via IdentityService
├── sales/order.rs                   # Confirmed, FulfillmentStatus, motivos da loja, transições
├── sales/admin.rs                   # NOVO: OrderAdminService (list, get, confirm, cancel, metrics); portas StaffAccess,
│                                    #   OrderAdminReader, OrderOperations, SalesMetricsReader, StoreCalendar, ShipmentViewReader
├── sales/metrics.rs                 # NOVO domínio puro: LocalDate, Period, SalesMetrics (ticket médio)
├── sales/checkout.rs                # detalhe do consumidor com a expedição (ShipmentViewReader)
├── sales/infrastructure/orders.rs   # leitura administrativa; confirmar, cancelar, projeção *_on_connection
├── sales/infrastructure/metrics.rs  # NOVO: consultas dos indicadores
├── shipping/shipment.rs             # NOVO domínio puro: ShipmentStatus, TrackingEventKind, regras
├── shipping/shipments.rs            # NOVO aplicação: ShipmentService (dispatch, add_event); portas ShipmentTransactions, ShipmentReader
├── shipping/infrastructure/shipments.rs # NOVO: SQL de expedição/eventos; implementa ShipmentViewReader de Sales
├── inventory.rs, inventory/*        # motivo Sale, baixa por pedido, reserva sem prazo, ReleaseReason::Fulfilled
├── notifications.rs, notifications/infrastructure.rs # OrderPlaced, OrderCancelled, recurso Order
├── storefront/infrastructure.rs     # implementa StoreCalendar (fuso)
├── order_transactions.rs            # confirm, cancel (consumidor e loja), dispatch, add_event; avisos no place/cancel
├── presentation/orders_admin.rs     # NOVO: rotas administrativas
├── presentation/checkout.rs         # DTO público: confirmed, shipment, expires_at nulo
├── presentation/{inventory,notifications}.rs # motivo "sale" só na saída; novos tipos
└── bootstrap.rs, presentation.rs
tests/unit/{identity.rs,inventory.rs,inventory/application.rs}
tests/unit/sales/{order,admin,metrics,checkout}.rs
tests/unit/shipping/{shipment,shipments}.rs
tests/integration/{order_admin_api,migrations,checkout_api,inventory_api,promotions_notifications_api,architecture_boundaries}.rs
docs/decisions/ADR-035-operacao-de-pedidos-expedicao-e-indicadores.md
docs/openapi-admin-orders.yaml       # NOVO
docs/openapi-{public-storefront,admin-inventory,admin-notifications}.yaml
docs/{arquitetura_plano,backend_parte_2_loja}.md, README.md
```

**Structure Decision**: cada contexto mantém domínio, aplicação e SQL próprios. Sales recebe a autorização por uma porta porque o teste de fronteira proíbe `identity::application` em Sales; Shipping já usa `IdentityService` diretamente.

## Design Notes

- **Autorização**: o handler autentica (`authenticated_session`) e entrega `SessionStaffAccess { identity, session }` ao serviço de Sales, que chama `require(OrderPermission::Read|Manage) -> StaffScope { tenant_id, user_id }` antes de qualquer leitura.
- **Confirmar**: carregar (`404`) → gravar expiração se vencido → domínio decide (já confirmado ⇒ devolve; não permitido ⇒ `409 order_transition_not_allowed`) → transação: `UPDATE ... WHERE status='awaiting_payment' AND expires_at > now` → reservas com `expires_at = NULL` → auditoria. Zero linhas ⇒ reler e decidir de novo, uma vez.
- **Cancelar pela loja**: igual, com `status IN ('awaiting_payment' no prazo, 'confirmed') AND fulfillment_status='unfulfilled'` → liberar reservas e cupom → auditoria → aviso. Repetição devolve o pedido atual mesmo com motivo diferente; o motivo original fica.
- **Expedir**: `ShipmentService::dispatch` valida → procura a chave (repetição ⇒ `200`, conflito ⇒ `409`) → transação: projeção `unfulfilled → shipped` só se `confirmed` (trava o pedido e devolve `confirmed_at` e os itens) → `shipped_at` conferido pelo domínio do Shipping contra `confirmed_at` (`422`, desfaz) → baixa (trava saldos por variante, confere todos, um movimento por item) → encerra reservas (`fulfilled`) → expedição + evento 1 → auditoria. A trava do pedido serializa concorrentes; a segunda requisição relê a chave.
- **Evento**: trava a expedição (`FOR UPDATE`), confere chave, domínio decide, insere na próxima posição, atualiza a situação atual e a projeção (`delivered`/`returned`), audita.
- **Ordem de travas**: confirmar, cancelar e expedir travam primeiro o pedido, depois saldos por `variant_id`, reservas, cupom e inbox, como o checkout. O evento trava a expedição e depois o pedido; não há ciclo, porque quem trava o pedido primeiro nunca trava uma expedição existente (a expedição só a insere).
- **Leitura**: a listagem calcula o estado efetivo no SQL sem gravar; o detalhe grava a expiração como no ADR-034.
- **Indicadores**: uma transação `REPEATABLE READ READ ONLY` com quatro consultas (totais, por estado, série diária com `generate_series`, ranking), limites do período por `AT TIME ZONE` com o nome IANA da loja.
- **Erros novos** (`409`): `order_transition_not_allowed`, `insufficient_stock`, `shipment_closed`; reutiliza `idempotency_key_conflict`.

## Complexity Tracking

Sem violações.
