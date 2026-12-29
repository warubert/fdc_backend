# Contrato — Pedidos no Admin

Bearer administrativo em todas as rotas; `Cache-Control: no-store`; erros do ADR-016. Dinheiro em texto decimal com duas casas, BRL. Entrada de instantes em segundos Unix; saída em RFC 3339 UTC. Corpos até 16 KiB; campos desconhecidos são recusados (`422`).

| Rota | Permissão |
|---|---|
| `GET /api/v1/admin/orders` | read |
| `GET /api/v1/admin/orders/{order_id}` | read |
| `POST /api/v1/admin/orders/{order_id}/confirm` | manage |
| `POST /api/v1/admin/orders/{order_id}/cancel` | manage |
| `POST /api/v1/admin/orders/{order_id}/shipment` | manage |
| `POST /api/v1/admin/orders/{order_id}/shipment/events` | manage |
| `GET /api/v1/admin/sales/metrics` | read |

## Listagem

Filtros: `status` (`awaiting_payment|confirmed|cancelled|expired`), `fulfillment_status` (`unfulfilled|shipped|delivered|returned`), `created_from`, `created_to` (`AAAA-MM-DD`, inclusivas, fuso da loja, cada uma opcional), `number` (≥ 1), `customer_id`, `limit` (1..100, padrão 50), `offset` (≤ 10000).

`200`: `{ "items": [ { id, number, status, payment_status, fulfillment_status, contact_name, customer_id, item_count, total, currency, created_at, expires_at } ], limit, offset }`. `item_count` soma as quantidades. `expires_at` é `null` em pedido confirmado.

## Detalhe

`200`: o pedido público (itens, totais, cupom, entrega, contato, endereço) mais `customer_id`, `confirmed_at`, `fulfillment_status`, `cancel_reason` original, `cancel_note` e `shipment`:

```json
{ "id": "…", "status": "in_transit", "carrier": "Correios", "tracking_code": "AA123456789BR",
  "shipped_at": "…", "events": [ { "position": 1, "kind": "shipped", "occurred_at": "…",
  "recorded_at": "…", "description": null, "carrier": "Correios", "tracking_code": "AA123456789BR",
  "actor_user_id": "…" } ] }
```

`shipment` é `null` antes da expedição.

## Confirmar

Sem corpo. `200` com o detalhe, também na repetição. `409 order_transition_not_allowed` se cancelado ou expirado.

## Cancelar

`{ "reason": "customer_request|out_of_stock|payment_not_received|suspected_fraud|other", "note": "…" }` (`note` obrigatória em `other`). `200` com o detalhe; repetir devolve o cancelamento original. `409 order_transition_not_allowed` se expirado ou expedido.

## Expedir

`Idempotency-Key` obrigatória. `{ "carrier": "…", "tracking_code": "…", "shipped_at": 1798460000 }`, tudo opcional; `shipped_at` não pode ser futuro nem anterior à confirmação. `201` com o objeto `shipment`; repetição `200`. Erros: `409 order_transition_not_allowed` (não confirmado ou já expedido com outra chave), `409 insufficient_stock`, `409 idempotency_key_conflict`.

## Acrescentar evento

`Idempotency-Key` obrigatória. `{ "kind": "in_transit|out_for_delivery|delivery_failed|delivered|returned|info_corrected", "occurred_at": 1798460000, "description": "…", "carrier": "…", "tracking_code": "…" }`. `description` é visível ao consumidor. `carrier`/`tracking_code` só em `info_corrected`, que exige ao menos um. `201` com o `shipment` completo; repetição `200`. Erros: `404` sem expedição, `409 shipment_closed`, `409 idempotency_key_conflict`, `422`.

## Indicadores

`GET /api/v1/admin/sales/metrics?from=AAAA-MM-DD&to=AAAA-MM-DD&top=10` (`from` e `to` obrigatórias, inclusivas, até 366 dias; `top` 1..50).

```json
{ "from": "2026-12-01", "to": "2026-12-02", "timezone": "America/Sao_Paulo", "currency": "BRL",
  "orders": 2, "total": "300.00", "subtotal": "290.00", "discount": "10.00", "shipping_fee": "20.00",
  "average_order_value": "150.00",
  "by_status": [ { "status": "awaiting_payment", "orders": 1, "total": "50.00" } ],
  "daily": [ { "date": "2026-12-01", "orders": 2, "total": "300.00" }, { "date": "2026-12-02", "orders": 0, "total": "0.00" } ],
  "top_products": [ { "product_id": "…", "product_name": "Camiseta", "units": 3, "revenue": "150.00" } ] }
```

`orders`, totais, `daily` e `top_products` contam só pedidos `confirmed`; `by_status` traz sempre os quatro estados. `revenue` é a soma das linhas após desconto, sem frete. `average_order_value` é `null` sem vendas. Nenhum valor indica pagamento recebido.

## Mudanças em contratos existentes

- **Público, pedido**: `status` pode ser `confirmed`; `expires_at` é `null` nesse estado; `cancel_reason` pode ser `store_cancelled` (qualquer motivo da loja); o detalhe traz `shipment` (`status`, `carrier`, `tracking_code`, `shipped_at`, `events[kind, occurred_at, description]`) ou `null`. Cancelar pedido confirmado responde `409 order_not_cancellable`.
- **Inventory**: movimentos podem trazer `reason: "sale"` e `reference: { type, id }` (`null` nos demais); `sale` não é aceito na entrada.
- **Notifications**: `event_type` `sales.order_placed` e `sales.order_cancelled`; `resource_type` `order`.
