# Contrato — API pública de conta do consumidor

Base: `/api/v1/public/stores/{store_slug}`. Loja resolvida pelo `StorefrontResolver` (slug do tenant, vitrine aberta); loja não resolvida → `404 not_found` idêntico às demais rotas públicas, antes de qualquer outra validação. Todas as respostas: `Cache-Control: no-store`. Rotas autenticadas exigem `Authorization: Bearer <access_token>` de uma sessão **desta** loja; senão `401 unauthenticated`. Instantes em segundos Unix (UTC). Erros no formato `{"error": {"code", "message"}}`.

Documentação final: `docs/openapi-public-storefront.yaml` (esquema de segurança `consumerBearer`).

## POST /account/register

Limites: IP (`consumer_register`) e e-mail (`consumer_register_account`, 10/min).

Request: `{"name": "Ana Souza", "email": "ana@example.com", "password": "uma-senha-longa"}`

- `201` → `{"account": {"id": "uuid", "email": "ana@example.com", "name": "Ana Souza", "phone": null}, "session": {"access_token": "<64 hex>", "token_type": "Bearer", "expires_at": 1767225600}}`
- `409 email_already_registered`; `422 validation_error`; `413 payload_too_large`; `429 rate_limit_exceeded`; `404`.

## POST /account/login

Limites: IP (`consumer_login`) e e-mail (`consumer_login_account`).

Request: `{"email": "...", "password": "..."}`

- `200` → `{"access_token": "<64 hex>", "token_type": "Bearer", "expires_at": 1767225600}`
- `401 unauthenticated` (idêntico para conta inexistente e senha errada); `422`; `413`; `429`; `404`.

## POST /account/logout (autenticada)

- `204`; `401` sem sessão válida.

## GET /account (autenticada)

- `200` → `{"id": "uuid", "email": "...", "name": "...", "phone": "+55 11 99999-0000" | null, "session_expires_at": 1767225600}`

## PUT /account/profile (autenticada)

Request: `{"name": "Ana S.", "phone": "+55 11 99999-0000" | null}`

- `200` → mesmo corpo de `GET /account`; `422`; `401`.

## GET /account/addresses (autenticada)

- `200` → `{"items": [Address]}` (ordem de criação; no máximo 10)

`Address`: `{"id": "uuid", "label": "Casa", "recipient_name": "Ana Souza", "postal_code": "01310100", "street": "Av. Paulista", "number": "1000", "complement": "ap 12" | null, "district": "Bela Vista", "city": "São Paulo", "state": "SP", "country_code": "BR", "is_default": true}`

Endereços cadastrados pelo lojista sem os campos de entrega podem vir com `recipient_name`, `number`, `district` (e `state`/`postal_code` fora do formato de entrega) iguais a `null` ou como gravados (decisão D13); endereços gravados pelo consumidor sempre têm todos os campos.

## POST /account/addresses (autenticada)

Request: `Address` sem `id`, `country_code` e `is_default` (país sempre `BR`; o primeiro vira padrão). `postal_code` aceita `01310-100`.

- `201` → `Address`; `409 address_limit_reached`; `422`; `401`.

## GET /account/addresses/{address_id} (autenticada)

- `200` → `Address`; `404` (inexistente, de outra conta, de outra loja ou `address_id` que não é UUID); `401`.

## PUT /account/addresses/{address_id} (autenticada)

Request: igual ao `POST`. Mantém `is_default`.

- `200` → `Address`; `404`; `422`; `401`.

## DELETE /account/addresses/{address_id} (autenticada)

- `204`; `404`; `401`. Remover o padrão não promove outro.

## PUT /account/addresses/{address_id}/default (autenticada)

- `200` → `Address` (agora padrão); `404`; `401`. Idempotente.

## POST /account/password-reset

Limites: IP (`consumer_password_reset`) e e-mail (`consumer_password_reset_account`).

Request: `{"email": "..."}`

- `202` sem corpo (idêntico para conta existente e inexistente); `503 service_unavailable` sem entregador (fora de `APP_ENV=local`), também idêntico; `422`; `413`; `429`; `404`.

## POST /account/password-reset/confirm

Limite: IP (`consumer_password_reset_confirm`).

Request: `{"token": "<64 hex>", "new_password": "..."}`

- `204` (senha trocada, token consumido, todas as sessões da conta revogadas); `401 unauthenticated` (token inválido, usado, expirado ou de outra loja); `422`; `429`; `404`.

## Alteração administrativa — `docs/openapi-admin-customers.yaml`

`CustomerAddressRequest`/`CustomerAddressResponse` ganham `recipient_name` (string ≤120, opcional), `number` (string ≤20, opcional), `district` (string ≤120, opcional) e `is_default` (boolean, padrão `false`; no máximo um `true` por requisição → senão `422`). O `PUT` continua substituindo todos os endereços.
