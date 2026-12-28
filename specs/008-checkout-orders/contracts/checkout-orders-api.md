# Contrato — Checkout e pedidos públicos (Ciclo 7)

Base: `/api/v1/public/stores/{store_slug}`. Loja ausente, fechada ou pendente: `404 not_found`. Todas as respostas: `Cache-Control: no-store`. Erros no formato do ADR-016: `{"error": {"code", "message"}}` com mensagem estática. Valores monetários são strings decimais com duas casas (`"129.90"`), moeda `BRL`.

Credenciais: `X-Cart-Token` (carrinho de convidado, ADR-032), `Authorization: Bearer` (consumidor, ADR-031; com o cabeçalho presente, sessão inválida é `401` sem cair para convidado), `X-Order-Token` (pedido de convidado). Tokens nunca vão em URL.

## POST `/checkout`

Cabeçalhos: `Idempotency-Key` (obrigatório, `^[A-Za-z0-9_-]{1,128}$`), e `X-Cart-Token` **ou** `Authorization`. Corpo até 16 KiB. Cota do limitador: `checkout`.

```json
{
  "contact": { "name": "Ana Souza", "email": "ana@example.com", "phone": "+55 11 99999-0000" },
  "shipping_address": {
    "recipient_name": "Ana Souza", "postal_code": "01310100", "street": "Av. Paulista",
    "number": "1000", "complement": "ap 12", "district": "Bela Vista",
    "city": "São Paulo", "state": "SP", "country": "BR"
  },
  "shipping_address_id": null,
  "shipping_quote_id": "7c1e…",
  "shipping_method_code": "1",
  "items": [ { "variant_id": "a1b2…", "height_cm": 172 } ],
  "expected_total": "259.80"
}
```

- Exatamente um de `shipping_address` e `shipping_address_id`; `shipping_address_id` só com `Authorization` (endereço do próprio consumidor; alheio → `404`).
- `contact`: para o consumidor autenticado, campos ausentes vêm do perfil (nome, e-mail da conta, telefone principal); para o convidado, `name` e `email` são obrigatórios.
- `items`: altura por variante do carrinho; obrigatória para cada linha cujo produto `requires_height`; ignorada nas demais; variante fora do carrinho, repetida ou altura fora de 50..250 → `422 validation_error`.
- `expected_total` opcional; nunca é autoridade.
- Campos de preço, desconto, frete ou total desconhecidos são ignorados.

**201 Created** (novo pedido) / **200 OK** (repetição idempotente):

```json
{
  "order": { "...": "OrderDetail (abaixo)" },
  "order_access_token": "64 hex — só convidado; na repetição é um token novo e o anterior deixa de valer"
}
```

Erros:

| Status | Código | Quando |
|---|---|---|
| 401 | `unauthenticated` | `Authorization` presente e sessão inválida/expirada/de outra loja |
| 404 | `not_found` | loja, carrinho (inexistente, expirado, mesclado ou já consumido), cotação ou endereço salvo |
| 409 | `idempotency_key_conflict` | chave já usada por outro dono ou com outros dados |
| 409 | `items_unavailable` | algum item sem disponível suficiente na reserva; nada reservado |
| 409 | `shipping_quote_changed` | recotação mudou tarifa ou janela da modalidade; recotar |
| 409 | `checkout_total_changed` | `expected_total` difere do recalculado |
| 409 | `cart_changed` | o carrinho mudou durante o checkout |
| 422 | `validation_error` | chave, contato, endereço, alturas ou corpo inválidos |
| 422 | `cart_not_ready` | carrinho vazio, com linha não comprável/indisponível ou disponibilidade degradada |
| 422 | `coupon_not_applicable` | cupom do carrinho deixou de valer ou atingiu limite |
| 422 | `shipping_method_unavailable` | modalidade inexistente na cotação ou que deixou de existir |
| 422 | `shipping_not_available` | CEP do endereço não é atendido |
| 413 | `payload_too_large` | corpo acima de 16 KiB |
| 429 | `rate_limit_exceeded` | cota `checkout` |
| 503 | `service_unavailable` | armazenamento ou leitura do catálogo indisponível; nada gravado |

## GET `/orders`

`Authorization` obrigatório (`401` sem ele). Query: `limit` 1..100 (padrão 25), `offset` ≥ 0.

```json
{ "items": [ { "id": "…", "number": 42, "status": "awaiting_payment", "payment_status": "pending",
               "total": "259.80", "currency": "BRL", "created_at": "2026-12-28T15:00:00Z",
               "expires_at": "2026-12-31T15:00:00Z" } ],
  "limit": 25, "offset": 0 }
```

Só pedidos da conta nessa loja, `created_at DESC, id DESC`. Pedidos vencidos aparecem como `expired`/`cancelled`.

## GET `/orders/{order_id}`

`Authorization` (pedido da conta) **ou** `X-Order-Token` (pedido de convidado). Inexistente, de outra conta/loja, token inválido/ausente, ou UUID malformado: o mesmo `404 not_found`. Cota `order_access` quando por `X-Order-Token`.

**OrderDetail**:

```json
{
  "id": "…", "number": 42,
  "status": "awaiting_payment", "payment_status": "pending",
  "created_at": "…", "expires_at": "…", "cancelled_at": null, "cancel_reason": null,
  "currency": "BRL",
  "items": [ {
    "product_id": "…", "variant_id": "…", "product_name": "Vestido Midi", "variant_name": "Azul M",
    "sku": "VM-AZ-M", "options": [ { "name": "Cor", "value": "Azul" } ],
    "quantity": 2, "unit_price": "129.90", "line_subtotal": "259.80",
    "discount": "25.98", "line_total": "233.82", "requires_height": true, "height_cm": 172
  } ],
  "subtotal": "259.80", "discount": "25.98", "shipping_fee": "19.90", "total": "253.72",
  "coupon": { "code": "BEMVINDO10", "discount_type": "percentage", "discount_value": "10" },
  "shipping": { "method_name": "Padrão", "fee": "19.90", "earliest_date": "2027-01-04",
                "latest_date": "2027-01-08", "estimate_only": true },
  "contact": { "name": "Ana Souza", "email": "ana@example.com", "phone": null },
  "shipping_address": { "recipient_name": "…", "postal_code": "01310100", "street": "…", "number": "…",
                        "complement": null, "district": "…", "city": "…", "state": "SP", "country": "BR" }
}
```

`product_id`/`variant_id` podem ser `null` se o lojista apagou a variante depois. Sem foto: a loja usa os contratos públicos do catálogo para mostrar a foto atual, quando existir. Nunca traz custo, margem, saldo, IDs de tenant/cliente/conta, hashes ou a chave de idempotência.

## POST `/orders/{order_id}/cancel`

`Authorization` ou `X-Order-Token`; sem corpo. `200` com o OrderDetail cancelado (repetição em pedido já cancelado também `200`, sem efeito). `404` como no GET. `409 order_not_cancellable` se o pedido expirou. Efeitos (na mesma transação): pedido e pagamento `cancelled`, `cancel_reason = consumer_requested`, reservas liberadas, uso do cupom devolvido.

## Alterações em contratos existentes

- `GET /account` passa a trazer `height_cm` (inteiro ou `null`); `PUT /account/profile` aceita `height_cm` opcional (ausente mantém, `null` remove, inteiro 50..250 define; fora da faixa `422`).
- Catálogo público (lista e detalhe de produto) passa a trazer `requires_height` (booleano).
- Linhas do carrinho (`GET /cart` e respostas de mutação) passam a trazer `requires_height` nas linhas com dados da variante.
- Admin catálogo: `POST/PUT /api/v1/admin/catalog/products…` aceitam `requires_height` (opcional; ausente = `true`) e as respostas o trazem.
- A suficiência mostrada no carrinho e usada pela cotação passa a descontar reservas ativas (sem mudança de formato).
- Admin promoções: `redemption_count` passa a contar só usos não devolvidos.
