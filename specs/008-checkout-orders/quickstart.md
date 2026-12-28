# Quickstart — validação de checkout e pedidos (Parte 2, Ciclo 7)

## Pré-requisitos

- `docker compose up -d postgres` (serviço aprovado do `compose.yaml`).
- `TEST_DATABASE_URL` apontando para a base dedicada de testes (ver README); nunca a base principal. Os testes criam lojas/IDs únicos e limpam o que criam.
- Variáveis do `.env.example` (`APP_ENV=local`, `JWT_SECRET`, `RATE_LIMIT_SECRET`).
- Ambiente virtual fora do repositório com `scripts/requirements-openapi.txt` para validar OpenAPI.
- Nenhum serviço externo: sem gateway de pagamento, transportadora, e-mail ou storage no checkout.

## Testes focados

```bash
cargo test --locked --lib sales
cargo test --locked --lib inventory
cargo test --locked --lib promotions
cargo test --locked --test checkout_api
cargo test --locked --test cart_api
cargo test --locked --test shipping_api
cargo test --locked --test coupon_redemption
cargo test --locked --test consumer_account_api
cargo test --locked --test migrations
cargo test --locked --test rate_limit_api
cargo test --locked --test architecture_boundaries
python scripts/validate-openapi.py
```

## Cenários que provam o aceite

Referências: [contracts/checkout-orders-api.md](contracts/checkout-orders-api.md), [data-model.md](data-model.md), [spec.md](spec.md).

| Cenário | Esperado | Referência |
|---|---|---|
| Convidado: carrinho com 2 variantes de produtos diferentes + cupom 10% + cotação; checkout com altura no item que exige | `201`, `order_access_token`, pedido `awaiting_payment`/`pending`, `expires_at` = criação + 72 h, snapshots e totais conferem (subtotal − desconto + frete), reservas ativas por item, uso de cupom registrado, carrinho passa a `404` | US1-1/3, FR-013..016, FR-020 |
| Mudar preço, nome, opções da variante e regras de frete; reler o pedido | snapshot inalterado | US1-2, SC-005 |
| Corpo com `unit_price`/`total` falsos | ignorados | US1-4, FR-008 |
| Item que exige altura sem altura / altura 49 / 251 / variante fora do carrinho / repetida | `422 validation_error`, nada criado | US1-5, FR-019a, SC-009 |
| Produto com `requires_height=false` | altura não exigida; se enviada, ignorada (`height_cm` `null`) | US1-5 |
| Checkout de convidado | nenhum cliente criado no CRM | US1-6, FR-018 |
| Autenticado com endereço salvo; depois editar perfil/endereço e anonimizar o cliente | pedido mantém contato e endereço copiados | US2-1/3 |
| Endereço salvo de outra conta | `404` | US2-2 |
| Bearer inválido com `X-Cart-Token` válido | `401` | US2-4 |
| Autenticado com altura no checkout | `GET /account` traz `height_cm`; `PUT /account/profile` com `null` remove; pedido mantém altura | US2-5, FR-019b |
| Saldo 1, dois checkouts simultâneos | 1 × `201`, 1 × `409 items_unavailable`; reservas ativas ≤ saldo | US3-1, SC-002 |
| 20 checkouts simultâneos disputando N unidades | exatamente N pedidos | SC-002 |
| Carrinho com item A ok e item B sem saldo | `409 items_unavailable`; nenhuma reserva de A | US3-2, SC-004 |
| Repetir checkout concluído com a mesma chave (convidado com o mesmo `X-Cart-Token`) | `200`, mesmo pedido, novo `order_access_token` (anterior inválido), nenhuma reserva/uso extra | US3-3, SC-003, R6 |
| Mesma chave com outros dados ou outro dono | `409 idempotency_key_conflict` | US3-4 |
| Dois checkouts simultâneos do mesmo carrinho com chaves diferentes | 1 pedido; o outro `404` (carrinho consumido) | FR-024 |
| Reserva ativa de outro pedido; ler carrinho/cotar com a mesma variante | disponível = saldo − reservas | US3-5, FR-022 |
| Ajuste de estoque para abaixo do reservado | aceito; carrinho mostra indisponível | Edge cases |
| Cotação expirada sem mudança / com tarifa alterada / modalidade removida / CEP do endereço fora | segue com nova cotação / `409 shipping_quote_changed` / `422 shipping_method_unavailable` / `422 shipping_not_available` | FR-010 |
| `expected_total` divergente | `409 checkout_total_changed`, nada criado | FR-011 |
| Cupom esgotado entre carrinho e checkout | `422 coupon_not_applicable`, nada criado | Edge cases |
| Carrinho vazio / linha indisponível / disponibilidade degradada | `422 cart_not_ready` | FR-009 |
| Listar pedidos de duas contas; abrir pedido alheio; token de convidado de outro pedido; outra loja | só os próprios; `404` idêntico nos demais | US4-1/2/5, SC-006 |
| Cancelar pedido aguardando pagamento; repetir | `200` cancelado, reservas liberadas, uso de cupom devolvido (`redemption_count` cai); repetição sem efeito | US4-3/4, SC-007 |
| Relógio +72 h: ler pedido, carrinho de outro consumidor, cancelar | pedido `expired`/`cancelled`; unidades disponíveis; cancelar `409 order_not_cancellable`; após materialização, uso do cupom devolvido uma única vez | US4-6, FR-005a, SC-008 |
| Cancelamento e expiração concorrentes | um único estado final; efeitos uma vez | Edge cases |
| Logs do checkout | sem token, bearer, e-mail, telefone, nome, endereço | FR-032 |
| Cotas `checkout` e `order_access` | `429` acima do limite | FR-031 |
| Sem rota, SDK ou chamada de pagamento | busca no código e na OpenAPI | FR-034 |
