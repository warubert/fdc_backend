# Quickstart — Ciclo 8

Pré-requisitos: `docker compose up -d postgres` e uma base dedicada, por exemplo `fdc_backend_p2c8_test`:

```bash
docker compose exec postgres createdb -U fdc fdc_backend_p2c8_test
export TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_p2c8_test
export DATABASE_URL=$TEST_DATABASE_URL
```

As demais variáveis seguem `.env.example` (ver README, testes do checkout).

```bash
cargo test --locked --lib sales:: && cargo test --locked --lib shipping::
cargo test --locked --test order_admin_api
cargo test --locked --test checkout_api --test inventory_api --test promotions_notifications_api
cargo test --locked --test migrations --test architecture_boundaries
```

## Cenários que provam o ciclo

1. **Jornada**: checkout → aviso → listar → confirmar → expedir → em trânsito → entregue; o consumidor vê o rastreio (SC-001).
2. **Isolamento**: outra loja recebe `404`; papel sem permissão, `403`; auditor lê e não opera (SC-002).
3. **Concorrência**: 20 operações simultâneas no mesmo pedido (SC-003).
4. **Estoque**: saldo cai a quantidade vendida e o disponível não muda (SC-004).
5. **Histórico**: eventos anteriores idênticos; `UPDATE` direto recusado (SC-005).
6. **Indicadores**: conjunto conhecido em volta da meia-noite local (SC-006).

Contratos em [contracts/order-admin-api.md](contracts/order-admin-api.md); schema em [data-model.md](data-model.md).
