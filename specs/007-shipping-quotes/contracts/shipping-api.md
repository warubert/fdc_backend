# Contrato: Frete e estimativa de entrega

Dinheiro: `{"amount": "19.90", "currency": "BRL"}` (string com duas casas). Datas locais: `AAAA-MM-DD`. Instantes: RFC 3339 UTC. Erros no formato já usado pelo projeto (`src/presentation/api_error.rs`, ADR-016): `{"error": {"code", "message"}}` com código e mensagem estáticos; nenhum erro traz campo ou dado dinâmico.

## Admin — `docs/openapi-admin-shipping.yaml` (novo)

### `GET /api/v1/admin/shipping/settings`

Permissão `shipping.read`. Tenant da membership.

`200`:

```json
{
  "version": 3,
  "preparation_days": 2,
  "regions": [
    {
      "name": "Capital SP",
      "postal_code_start": "01000000",
      "postal_code_end": "05999999",
      "methods": [
        {
          "code": "1",
          "name": "Padrão",
          "fee": {"amount": "15.00", "currency": "BRL"},
          "free_shipping_min_subtotal": {"amount": "200.00", "currency": "BRL"},
          "transit_min_days": 2,
          "transit_max_days": 4
        },
        {
          "code": "2",
          "name": "Expressa",
          "fee": {"amount": "35.00", "currency": "BRL"},
          "free_shipping_min_subtotal": null,
          "transit_min_days": 1,
          "transit_max_days": 1
        }
      ]
    }
  ],
  "updated_at": "2026-12-28T15:00:00Z",
  "updated_by_user_id": "…"
}
```

Sem configuração: `version: 0`, `preparation_days: 0`, `regions: []`, `updated_at`/`updated_by_user_id` `null`.

### `PUT /api/v1/admin/shipping/settings`

Permissão `shipping.manage`. Corpo: `preparation_days` e `regions` (mesma forma da resposta, sem `code`; `fee`/`free_shipping_min_subtotal` aceitam a string `amount` com moeda `BRL` obrigatória). CEPs aceitam com ou sem hífen e são devolvidos com 8 dígitos. Limite de corpo 256 KiB. Substitui tudo atomicamente; conteúdo igual ao vigente não cria versão.

| Status | Código | Quando |
|---|---|---|
| `200` | — | configuração vigente (forma do `GET`) |
| `401` | `unauthenticated` | sem sessão |
| `403` | `forbidden` | sem `shipping.manage` |
| `413` | — | corpo acima do limite |
| `422` | `validation_error` | campo inválido, > 200 regiões, > 5 modalidades, nomes repetidos, moeda ≠ BRL (sem detalhe de campo: formato do ADR-016) |
| `422` | `shipping_regions_overlap` | faixas sobrepostas (mensagem estática; os nomes das regiões só vão para o log) |

## Público — `docs/openapi-public-storefront.yaml`

### `POST /api/v1/public/stores/{store_slug}/cart/shipping-quote`

Identificação do carrinho como no ADR-032: `X-Cart-Token` (convidado) ou `Authorization: Bearer` (consumidor). Corpo (16 KiB), exatamente um destino:

```json
{"postal_code": "01310-100"}
```
ou
```json
{"address_id": "…"}
```

Campos de preço, tarifa, prazo ou total são ignorados.

`201` (`Cache-Control: no-store`):

```json
{
  "quote_id": "…",
  "postal_code": "01310100",
  "region_name": "Capital SP",
  "preparation_days": 2,
  "options": [
    {
      "code": "1",
      "name": "Padrão",
      "fee": {"amount": "0.00", "currency": "BRL"},
      "free_shipping_applied": true,
      "min_days": 4,
      "max_days": 6,
      "earliest_date": "2027-01-01",
      "latest_date": "2027-01-03"
    }
  ],
  "timezone": "America/Sao_Paulo",
  "issued_at": "2026-12-28T15:00:00Z",
  "expires_at": "2026-12-28T15:30:00Z",
  "estimate_only": true
}
```

`min_days`/`max_days` em dias corridos (preparo incluído), contados a partir do dia seguinte à emissão no fuso da loja. `estimate_only` é sempre `true`: a janela é estimativa, não garantia de prazo.

| Status | Código | Quando |
|---|---|---|
| `201` | — | cotação emitida e registrada |
| `401` | `unauthenticated` | `Authorization` inválido; `address_id` sem `Authorization` |
| `404` | `not_found` | loja inexistente/fechada/pendente; carrinho inexistente/expirado/de outra loja; endereço de outro consumidor ou inexistente |
| `413` | — | corpo acima do limite |
| `422` | `validation_error` | CEP malformado; nenhum ou ambos os destinos |
| `422` | `cart_not_quotable` | carrinho sem linha `purchasable` (vazio, só indisponíveis/não compráveis, disponibilidade degradada) |
| `422` | `shipping_not_available` | CEP fora das regiões ou loja sem regras |
| `429` | (código já usado pelo limitador) | cota `shipping_quote` excedida |
| `503` | `service_unavailable` | falha de leitura do carrinho ou das regras |

Nenhuma resposta pública contém faixas de CEP, tarifa configurada antes do frete grátis, versão das regras ou impressão do carrinho.

## Interno (sem rota) — `ShippingQuoteService::revalidate`

Entrada: `tenant_id`, `CartQuoteBasis` (`cart_id`, impressão, subtotal após cupom, se há linha comprável), CEP, `quote_id`, `method_code`. Saída:

- `Current { quote, option }` — válida e nada mudou;
- `Requoted { reasons: RevalidationReason (primeira por prioridade), previous_quote_id, quote, option: Option<…>, fee_changed, window_changed }` — nova cotação persistida; `option = None` quando a modalidade escolhida (por nome) não existe mais nas regras vigentes — é o caso "modalidade indisponível" após recotação;
- `MethodUnavailable { quote }` — código de modalidade inexistente na cotação original (`quote` = original, sem persistir nada);
- `NotFound` — cotação de outra loja/carrinho/inexistente;
- `NotAvailable` — CEP deixou de ser atendido;
- `NotQuotable` — carrinho sem linha comprável.
