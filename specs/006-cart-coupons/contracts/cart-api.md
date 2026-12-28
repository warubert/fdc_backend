# Contrato — Carrinho e cupom (público) e usos de cupom (Admin)

Base: `/api/v1/public/stores/{store_slug}`. Todas as respostas: `Cache-Control: no-store`. Corpo máximo: 16 KiB. Loja ausente, fechada ou pendente: `404` indistinguível (ADR-028).

## Credenciais

- Convidado: `X-Cart-Token: <64 hex>` (devolvido só na criação).
- Consumidor: `Authorization: Bearer <token de sessão>` (ADR-031). Com `Authorization`, `X-Cart-Token` é ignorado (exceto em `/cart/merge`). `Authorization` inválido → `401`.
- Sem nenhuma credencial em rota que exige carrinho → `404`.

## Rotas

| Método e caminho | Credencial | Sucesso | Erros |
|---|---|---|---|
| `POST /cart` | nenhuma (convidado) ou Bearer | convidado: `201` `{ "cart_token": "…", "cart": Cart }`; Bearer: `200` (existente) ou `201` (novo) `{ "cart": Cart }` | `401`, `404` |
| `GET /cart` | X-Cart-Token ou Bearer | `200` `Cart` (Bearer sem carrinho → `404`) | `401`, `404` |
| `POST /cart/items` | idem | `200` `Cart` | `404`, `422 validation_error`, `422 item_not_purchasable`, `409 cart_line_limit_reached` |
| `PUT /cart/items/{variant_id}` | idem | `200` `Cart` | `404` (linha ausente), `422 validation_error` |
| `DELETE /cart/items/{variant_id}` | idem | `200` `Cart` | `404` |
| `PUT /cart/coupon` | idem | `200` `Cart` | `404`, `422 coupon_not_applicable` |
| `DELETE /cart/coupon` | idem | `200` `Cart` (sem cupom: no-op) | `404` |
| `POST /cart/merge` | Bearer **e** X-Cart-Token | `200` `{ "cart": Cart, "merge": { "capped_variant_ids": [uuid], "dropped_variant_ids": [uuid] } }`; repetição pela mesma conta: `200` sem `merge` | `401`, `404` |

Repetição de cada rota: ver research.md R12 ("Repetição dos comandos"). Corpo acima de 16 KiB → `413`.

### Corpos de entrada

- `POST /cart/items`: `{ "product_id": uuid, "variant_id": uuid, "quantity": 1..99 }` — soma à linha existente; soma > 99 → `422`. Campos extras (preço, total…) são ignorados.
- `PUT /cart/items/{variant_id}`: `{ "quantity": 1..99 }`.
- `PUT /cart/coupon`: `{ "code": string }` — aparado e em maiúsculas; formato inválido ou > 64 → `422 coupon_not_applicable`.

### `Cart`

```json
{
  "items": [
    {
      "product_id": "uuid",
      "variant_id": "uuid",
      "quantity": 2,
      "purchase_state": "purchasable | unavailable | not_purchasable",
      "product_name": "Camiseta",
      "product_slug": "camiseta",
      "variant_name": "P Azul",
      "sku": "CAM-P-AZ",
      "options": [{ "name": "Tamanho", "value": "P" }],
      "unit_price": { "amount": "59.90", "currency": "BRL" },
      "line_total": { "amount": "119.80", "currency": "BRL" },
      "discount": { "amount": "11.98", "currency": "BRL" },
      "total": { "amount": "107.82", "currency": "BRL" }
    }
  ],
  "subtotal": { "amount": "119.80", "currency": "BRL" },
  "discount": { "amount": "11.98", "currency": "BRL" },
  "total": { "amount": "107.82", "currency": "BRL" },
  "coupon": { "code": "VERAO10", "status": "applied | not_applicable" },
  "ready_for_checkout": true,
  "availability_degraded": false,
  "expires_at": "2027-01-27T12:00:00Z"
}
```

- `not_purchasable`: só `product_id`, `variant_id`, `quantity`, `purchase_state` (demais campos `null`).
- `unavailable`: dados e preço presentes; `discount` `0.00`; não entra em `subtotal`.
- `coupon`: `null` sem cupom. `status = not_applicable` → `discount` `0.00`.
- `ready_for_checkout`: ao menos uma linha, todas `purchasable`, `availability_degraded = false`.
- Comando já gravado responde `200` mesmo que a leitura do catálogo ou do cupom falhe depois: linhas `unavailable` sem preço ou cupom `not_applicable`, com `availability_degraded = true` (revisão de código).
- `POST /cart` e `PUT /cart/coupon` respondem `429 rate_limit_exceeded` com `Retry-After` acima do limite por endereço (`AUTH_RATE_LIMIT_PER_MINUTE`).
- Nunca: quantidade em estoque, custo, margem, IDs de tenant, cliente, conta ou carrinho.

## Admin de cupons (aditivo)

`openapi-admin-promotions.yaml`: o esquema `Coupon` ganha `redemption_count: integer (>= 0)` em listagem, detalhe, criação, atualização e arquivamento.

## Operação interna (sem HTTP)

`CouponRedemptionService::redeem(RedeemCoupon { tenant_id, code, customer_id: Option<Uuid>, subtotal: Decimal, idempotency_key, now_unix }) -> Result<CouponRedemption, RedemptionError>` com `RedemptionError = NotApplicable | IdempotencyConflict | Validation | Storage`, e `redeem_coupon_on_connection(&mut PgConnection, …)` para o checkout do Ciclo 7.
