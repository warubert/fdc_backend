# fdc_backend

Backend administrativo do FDC, construído em Rust como monólito modular.

## Desenvolvimento local

Pré-requisitos: Rust 1.97.1 (instalado pelo `rustup`) e Docker Compose v2.

```bash
cp .env.example .env
docker compose up -d
docker compose ps
cargo check
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

O serviço HTTP usa `127.0.0.1:3000`. As verificações estão disponíveis em
`GET /api/v1/health/live` e `GET /api/v1/health/ready`; readiness valida o
PostgreSQL e o bucket S3 configurado, sem incluir detalhes das dependências na
resposta.

Antes de iniciar o backend pela primeira vez, crie o bucket local usando AWS
CLI v2 e as credenciais de desenvolvimento do `.env.example`:

```bash
AWS_ACCESS_KEY_ID=fdc-local-access-key \
AWS_SECRET_ACCESS_KEY=fdc-local-secret-key \
AWS_DEFAULT_REGION=us-east-1 \
aws --endpoint-url http://localhost:8333 s3api create-bucket --bucket fdc-local
```

As migrations não são executadas pelo startup. Para aplicá-las explicitamente,
instale o SQLx CLI compatível com a versão do crate e execute:

```bash
cargo install sqlx-cli --version 0.8.6 --locked --no-default-features --features rustls,postgres
sqlx migrate run
cargo run
```

O teste de integração de migrations usa `TEST_DATABASE_URL` quando definido e,
caso contrário, `DATABASE_URL` do ambiente ou de `.env`.

O PostgreSQL fica disponível em `localhost:5432`. O SeaweedFS oferece a API S3
em `http://localhost:8333`; não há console web exposto neste Compose. As
credenciais definidas em `.env.example` e `config/seaweedfs/s3.json` são
exclusivamente locais e devem ser alteradas se o serviço for exposto fora da
máquina de desenvolvimento.

Os dados persistem nos volumes `postgres_data` e `seaweedfs_data`. Para parar os
serviços sem apagar os dados, execute `docker compose down`. A remoção dos
volumes é manual e apaga os dados locais.

O carregamento lê `.env` quando presente e, em qualquer ambiente, aceita as
mesmas configurações por variáveis de ambiente. Staging e produção devem
injetar credenciais por seus respectivos gestores de segredos; não precisam
de arquivo `.env`.

### Acesso aos registries Docker

Se o pull do Docker Hub retornar `unauthorized`, autentique o Docker CLI com
seu usuário e um Personal Access Token do Docker Hub:

```bash
docker login --username SEU_USUARIO
docker pull docker.io/chrislusf/seaweedfs:4.57
```

Digite o token no prompt do Docker; não use `--password` nem grave o token em
`.env`, Compose ou no repositório. O storage local usa a imagem do SeaweedFS
publicada pelo próprio projeto no Docker Hub, com a API S3 habilitada.

Decisões e adiamentos do Ciclo 1 estão registrados em
[ADR-001](docs/decisions/ADR-001-fundacao-e-ambiente-local.md).
