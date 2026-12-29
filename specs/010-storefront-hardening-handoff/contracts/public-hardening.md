# Contratos alterados — Ciclo 9

Nenhuma rota nova. Os formatos de sucesso não mudam.

## Todas as rotas sob `/api/v1/public/stores/{store_slug}`

- `429 rate_limit_exceeded` com `Retry-After` em segundos ao exceder a cota; `503 service_unavailable` se o contador estiver indisponível.
- Cota da operação:

| Rotas | Cota | Limite por minuto e endereço |
|---|---|---|
| `POST account/register`, `account/login`, `account/password-reset`, `account/password-reset/confirm` | próprias (ADR-031) | 30, e 10 por e-mail e loja nas três primeiras |
| `POST cart`; `PUT cart/coupon`; `POST cart/shipping-quote`; `POST checkout` | próprias | 30 |
| `GET`/`HEAD orders/{order_id}` e `POST orders/{order_id}/cancel` com `X-Order-Token` | `order_access` | 30 |
| demais `GET`/`HEAD` | `store_read` | 600 |
| demais métodos | `store_write` | 120 |

Uma rota com cota própria não consome a geral.

## `POST /api/v1/public/stores/{store_slug}/checkout`

Novo `409`:

```json
{ "error": { "code": "open_order_limit_reached", "message": "Too many orders are awaiting payment." } }
```

Recusado quando o e-mail de contato ou a conta já tem 5 pedidos aguardando pagamento e no prazo naquela loja. Nada é gravado; a mesma chave pode ser reenviada depois. Repetir um checkout concluído continua devolvendo o pedido original (`200`).

## Catálogo público

`purchase_state` e `available_only` passam a descontar as reservas ativas. Campos e valores não mudam; a quantidade nunca é exposta.

## CORS

Cabeçalhos de requisição aceitos: `Authorization`, `Content-Type`, `Idempotency-Key`, `X-Cart-Token`, `X-Order-Token`. Exposto: `Retry-After`.

## Contratos OpenAPI

`scripts/validate-openapi.py` recusa:

1. rota sem operação ou operação sem rota (exceções: `/api/v1/health/live` e `/api/v1/health/ready`);
2. exemplo que não valida pelo próprio schema, em qualquer contrato;
3. corpo ou resposta de sucesso `application/json` sem exemplo em `openapi-public-storefront`, `openapi-admin-storefront`, `openapi-admin-orders`, `openapi-admin-shipping`, `openapi-admin-promotions` e `openapi-admin-notifications`;
4. operação pública da loja sem `429`.
