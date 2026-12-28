# Quickstart — validação do carrinho e cupons (Parte 2, Ciclo 5)

## Pré-requisitos

- `docker compose up -d postgres` (serviço aprovado do `compose.yaml`).
- `TEST_DATABASE_URL` apontando para a base dedicada de testes (ver README); nunca a base principal.
- Variáveis do `.env.example` (`APP_ENV=local`, `JWT_SECRET`, `RATE_LIMIT_SECRET`).
- Ambiente virtual com `scripts/requirements-openapi.txt` para validar OpenAPI.

## Testes focados

```bash
cargo test --locked --lib sales
cargo test --locked --lib promotions
cargo test --locked --test cart_api
cargo test --locked --test coupon_redemption
cargo test --locked --test promotions_notifications_api
cargo test --locked --test migrations
cargo test --locked --test architecture_boundaries
```

## Cenários que provam o aceite

| Cenário | Esperado | Referência |
|---|---|---|
| Criar carrinho de convidado | `201`, `cart_token` de 64 hex, carrinho vazio `0.00 BRL` | US1-1, FR-002 |
| Adicionar variante com `unit_price: "0.01"` no corpo | preço do Catalog | US1-4, SC-001 |
| Adicionar a mesma variante duas vezes (inclusive em paralelo) | uma linha com a soma | US1-3, FR-008 |
| Variante de outro produto / de outra loja / produto não publicado | `422 item_not_purchasable` | US1-5, FR-011 |
| Quantidade 0, 100, `1.5` | `422` | US1-6 |
| Token de outra loja / inexistente / expirado | `404` idêntico | US1-8, SC-007 |
| Mudar preço no Admin e ler | novo preço e subtotal | US2-1, SC-002 |
| Quantidade acima do saldo | linha `unavailable`, `ready_for_checkout: false`, sem quantidade de estoque | US2-2, clarify |
| Retirar produto da vitrine | linha `not_purchasable` sem nome/preço, fora do subtotal | US2-3 |
| Cupom 10% em 119,80 | desconto 11,98; soma das parcelas = 11,98 | US3-1/2, SC-005 |
| Cupom fixo maior que o subtotal | desconto = subtotal; total `0.00` | US3-3 |
| Cupom inexistente / rascunho / expirado / esgotado / com limite por cliente para convidado | `422 coupon_not_applicable` idêntico | US3-4, FR-024 |
| Cupom desativado depois de aplicado | leitura mostra `not_applicable` e desconto `0.00` | US3-6 |
| 20 resgates simultâneos, limite global 1 | exatamente 1 aceito | US4-2, SC-003 |
| Mesma chave 10 vezes | 1 uso; resgates iguais | US4-4, SC-004 |
| Mesma chave com subtotal diferente | `IdempotencyConflict` | US4-4 |
| Admin lê cupom resgatado | `redemption_count` correto | US4-6, FR-031 |
| Junção com carrinho da conta | soma, limites, cupom do convidado, token antigo `404` | US5-3/5 |
| Carrinho da conta A com sessão de B | `404` | US5-2 |

## Gates completos (antes de push)

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo check --locked
cargo test --locked
cargo audit
python scripts/validate-openapi.py
```
