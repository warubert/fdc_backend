# Quickstart — validação de frete e estimativa de entrega (Parte 2, Ciclo 6)

## Pré-requisitos

- `docker compose up -d postgres` (serviço aprovado do `compose.yaml`).
- `TEST_DATABASE_URL` apontando para a base dedicada de testes (ver README); nunca a base principal.
- Variáveis do `.env.example` (`APP_ENV=local`, `JWT_SECRET`, `RATE_LIMIT_SECRET`).
- Ambiente virtual com `scripts/requirements-openapi.txt` para validar OpenAPI.
- Nenhum serviço externo: sem transportadora nem consulta de CEP.

## Testes focados

```bash
cargo test --locked --lib shipping
cargo test --locked --lib sales
cargo test --locked --test shipping_api
cargo test --locked --test migrations
cargo test --locked --test rate_limit_api
cargo test --locked --test architecture_boundaries
python scripts/validate-openapi.py
```

## Cenários que provam o aceite

Referências a [contracts/shipping-api.md](contracts/shipping-api.md) e [data-model.md](data-model.md).

| Cenário | Esperado | Referência |
|---|---|---|
| `PUT` com 2 regiões, uma com 2 modalidades; `GET` | valores iguais, `version` 1 | US1-1/2, FR-006 |
| `PUT` repetido com o mesmo conteúdo | `version` não muda | data-model §Transições |
| Faixa invertida, CEP de 7 dígitos, tarifa `-1.00` ou `1.001`, região sem modalidade, modalidade repetida, trânsito mín > máx, 61 dias, 201 regiões | `422 validation_error` (sem detalhe de campo); configuração anterior intacta | US1-3, FR-007 |
| Faixas `01000000–01999999` e `01999999–02999999` | `422 shipping_regions_overlap` | US1-4, FR-008 |
| Sem sessão / sem permissão / Auditor no `PUT` | `401` / `403` / `403` | US1-5 |
| Dois `PUT` concorrentes diferentes | resultado é um dos dois por inteiro | Edge cases |
| Cotar CEP `01000000` e `01999999` (bordas) e `00999999`/`02000000` (vizinhos fora) | `201` nas bordas; `422 shipping_not_available` nos vizinhos | US2-1/2, SC-001 |
| Cotar `01310-100` e `01310100` | mesmo resultado, `postal_code` `01310100` | US2-3 |
| Cotar `0131010`, `ABCDE-FGH`, corpo com os dois destinos | `422 validation_error` | US2-3, R9 |
| Loja sem regras | `422 shipping_not_available` | US2-2 |
| Carrinho vazio / só linhas indisponíveis | `422 cart_not_quotable` | US2-5 |
| Subtotal após cupom 199,99 vs 200,00 com mínimo 200,00 | tarifa configurada vs `0.00` com `free_shipping_applied` | US2-9, FR-003 |
| Emissão 2026-12-31T02:30Z em `America/Sao_Paulo` (23:30 local de 30/12), preparo 1 + trânsito 1 | `earliest_date` 2027-01-01 | R3/R4, Edge cases |
| Mesmo instante em `America/Noronha` (00:30 local de 31/12) | `earliest_date` 2027-01-02 | R3 |
| `address_id` do próprio consumidor / de outro / sem `Authorization` | `201` / `404` / `401` | US2-4 |
| Alterar a região depois da cotação e reler a cotação | snapshot original | US1-6, US3-5, SC-003 |
| Revalidar sem mudanças | `Current` | US3-1 |
| Revalidar com relógio em `expires_at` | `Requoted(Expired)`, original intacta | US3-2, Edge cases |
| Revalidar após mudar tarifa / carrinho / CEP | `Requoted` com motivo e `fee_changed` | US3-3 |
| Modalidade escolhida removida das regras | `Requoted` com `option = None` | US3-6 |
| Código de modalidade inexistente na cotação | `MethodUnavailable` com a cotação original | US3-6 |
| Cotação de outra loja / outro carrinho | `NotFound` | US3-4, SC-004 |
| Cotações repetidas acima da cota | `429` | FR-017 |
| Resposta pública | sem faixas, sem `rules_version`, `Cache-Control: no-store`, `estimate_only: true` | FR-014/018, SC-006 |
