# Data Model — Ciclo 8

Migration única: `migrations/0044_order_operations_shipments.sql`. Instantes `timestamptz` UTC; toda tabela nova tem `tenant_id` e some com o tenant.

## Sales

### `sales_orders` (alterada)

| Coluna | Tipo | Regras |
|---|---|---|
| status | TEXT | acrescenta `confirmed` |
| payment_status | TEXT | `pending` ⇔ `status IN ('awaiting_payment','confirmed')` (substitui `sales_orders_check`) |
| confirmed_at | TIMESTAMPTZ NULL | nova; obrigatória em `confirmed`; nula em `awaiting_payment` e `expired`; opcional em `cancelled` |
| cancelled_at | TIMESTAMPTZ NULL | nula ⇔ `status IN ('awaiting_payment','confirmed')` (substitui `sales_orders_check4`) |
| cancel_reason | TEXT NULL | acrescenta `customer_request`, `out_of_stock`, `payment_not_received`, `suspected_fraud`, `other` |
| cancel_note | TEXT NULL | nova; 1..500 após trim; só com motivo da loja; obrigatória em `other` |
| fulfillment_status | TEXT NOT NULL | nova; padrão `unfulfilled`; `unfulfilled`, `shipped`, `delivered`, `returned`; diferente de `unfulfilled` ⇒ `status = 'confirmed'` |

Índice novo: `(tenant_id, created_at DESC, id DESC)`.

### Transições do pedido

| De | Para | Quem | Condição |
|---|---|---|---|
| `awaiting_payment` | `confirmed` | loja | antes do prazo |
| `awaiting_payment` | `cancelled` | consumidor ou loja | antes do prazo |
| `awaiting_payment` | `expired` | sistema | no prazo ou depois |
| `confirmed` | `cancelled` | loja | `unfulfilled` |
| `confirmed`/`unfulfilled` | `shipped` | loja | saldo físico suficiente |
| `shipped` | `delivered` ou `returned` | loja | evento correspondente |

`cancelled` e `expired` são finais.

## Shipping

### `shipping_shipments`

| Coluna | Tipo | Regras |
|---|---|---|
| id | UUID PK | `UNIQUE (tenant_id, id)` |
| tenant_id | UUID | FK `tenants` cascade |
| order_id | UUID | sem FK (Shipping não conhece as tabelas de Sales); `UNIQUE (tenant_id, order_id)` |
| status | TEXT | `shipped`, `in_transit`, `out_for_delivery`, `delivery_failed`, `delivered`, `returned` |
| carrier | TEXT NULL | 1..100 após trim |
| tracking_code | TEXT NULL | 1..100 após trim |
| shipped_at | TIMESTAMPTZ | instante informado ou o do registro |
| created_at | TIMESTAMPTZ | |

### `shipping_tracking_events`

| Coluna | Tipo | Regras |
|---|---|---|
| tenant_id, shipment_id | UUID | FK composta para `shipping_shipments`, cascade |
| position | SMALLINT | 1..200; PK `(tenant_id, shipment_id, position)` |
| kind | TEXT | `shipped` (só na posição 1), `in_transit`, `out_for_delivery`, `delivery_failed`, `delivered`, `returned`, `info_corrected` |
| occurred_at | TIMESTAMPTZ | não futuro; ≥ evento anterior (domínio) |
| recorded_at | TIMESTAMPTZ | |
| description | TEXT NULL | 1..500 após trim; **visível ao consumidor** |
| carrier, tracking_code | TEXT NULL | 1..100; só em `shipped` e `info_corrected`; `info_corrected` exige ao menos um |
| actor_user_id | UUID | FK `users` RESTRICT |
| idempotency_key | TEXT | `^[A-Za-z0-9_-]{1,128}$`; `UNIQUE (tenant_id, idempotency_key)` |

Trigger recusa `UPDATE`. `info_corrected` não muda `status` e pode ocorrer enquanto a expedição não é final; campo omitido mantém o valor atual. Sequência entre os demais tipos é livre até `delivered` ou `returned`.

## Inventory

- `inventory_stock_reservations.expires_at`: passa a aceitar nulo (sem prazo).
- `inventory_stock_reservations.release_reason`: acrescenta `fulfilled`.
- `inventory_stock_movements.reason_key`: acrescenta `sale`, só com `movement_type = 'outbound'`.
- `inventory_stock_movements.reference_type` (`sales_order`) e `inventory_stock_movements.reference_id`: novas, nulas juntas; preenchidas ⇔ `reason_key = 'sale'`; índice único parcial `(tenant_id, reference_type, reference_id, variant_id)`.

## Notifications e auditoria

- `admin_notification_events.event_type`: acrescenta `sales.order_placed`, `sales.order_cancelled`.
- `admin_notification_events.resource_type`: acrescenta `order`.
- `audit_events.action`: acrescenta `sales.order.confirmed`, `sales.order.cancelled`, `sales.order.shipped`, `sales.order.tracking_added`.
- `audit_events.entity_type`: acrescenta `order` (`entity_id` = pedido). O cancelamento pelo consumidor não gera auditoria administrativa.

## Permissões

| Papel | `sales.orders.read` | `sales.orders.manage` |
|---|---|---|
| owner, administrator, customer_manager | sim | sim |
| auditor | sim | não |
| demais | não | não |
