# Quickstart — Ciclo 9

Pré-requisitos: `docker compose up -d postgres seaweedfs mailcatcher` e uma base dedicada:

```bash
docker compose exec postgres createdb -U fdc fdc_backend_p2c9_test
export TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_p2c9_test
export DATABASE_URL=$TEST_DATABASE_URL
export STORE_READ_RATE_LIMIT_PER_MINUTE=100000 STORE_WRITE_RATE_LIMIT_PER_MINUTE=100000
```

As demais variáveis seguem `.env.example` e o bloco `env` do job `tests` da CI. O papel do banco precisa poder criar bancos (o do Compose pode).

```bash
cargo test --locked --test store_isolation_api          # SC-001
cargo test --locked --test rate_limit_api               # SC-002
cargo test --locked --test checkout_api --test storefront_public_api  # SC-005a, vitrine
cargo test --locked --test order_consistency_api        # SC-003
cargo test --locked --test migrations
cargo test --locked --test store_journey_api            # SC-005
python scripts/validate-openapi.py                      # SC-004
python -m unittest discover -s tests/scripts
```

Resultados esperados: todos passam; a jornada termina com `payment_status = pending` e respeita as cotas padrão.

Regras em [data-model.md](data-model.md); contratos em [contracts/public-hardening.md](contracts/public-hardening.md).
