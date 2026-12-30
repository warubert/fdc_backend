# fdc_backend

Backend administrativO do FDC, construído em Rust como monólito modular.

## Desenvolvimento local

Pré-requisitos: Rust 1.100.1 (instalado pelo `rustup`) e Docker Compose v2.

```bash
cp .env.example .env
docker compose up -d
docker compose ps
cargo check
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Os contratos OpenAPI em `docs/openapi-*.yaml` são validados na CI (job
**OpenAPI contracts**): o YAML precisa ter chaves únicas em cada mapeamento e
o documento precisa ser um OpenAPI estruturalmente válido. Para validar
localmente, com Python 3.13, use um ambiente virtual fora do repositório:

```bash
python3 -m venv /tmp/fdc-openapi-venv
/tmp/fdc-openapi-venv/bin/pip install --requirement scripts/requirements-openapi.txt
/tmp/fdc-openapi-venv/bin/python scripts/validate-openapi.py
/tmp/fdc-openapi-venv/bin/python -m unittest discover -s tests/scripts
```

O serviço HTTP usa `127.0.0.1:3000`. As verificações estão disponíveis em
`GET /api/v1/health/live` e `GET /api/v1/health/ready`; readiness valida o
PostgreSQL e o bucket S3 configurado, sem incluir detalhes das dependências na
resposta, e exige `x-health-token` quando `HEALTH_READY_TOKEN` está definido.

O Ciclo 3 adiciona `POST /api/v1/auth/login`, `POST /api/v1/auth/logout`,
`GET /api/v1/identity` e `PUT /api/v1/identity/tenant`. Requests autenticadas
usam `Authorization: Bearer <token>`. Configure `JWT_SECRET` com pelo menos
32 bytes aleatórios fora do repositório. `CORS_ALLOWED_ORIGINS` aceita uma
lista separada por vírgula de origens HTTP(S) exatas e fica vazia por padrão.
Em ambiente local, a recuperação envia um token de uso único ao MailCatcher,
visível em `http://localhost:1080`; SMTP usa `127.0.0.1:1025` por padrão. O
token expira em uma hora. Para solicitar, envie `POST /api/v1/auth/password-reset`
com `{"email":"..."}`. Use o token recebido em
`POST /api/v1/auth/password-reset/confirm` com `{"token":"...","new_password":"..."}`.
Staging e produção continuam sem sender até a aprovação de um provedor real.

Desde o Ciclo 26
([ADR-026](docs/decisions/ADR-026-email-de-recuperacao-com-link-em-portugues.md)),
os e-mails de recuperação e de convite estão em português do Brasil. A variável
opcional `ADMIN_APP_URL` (localmente `http://localhost:5173`) é a URL pública do
painel Admin. Com ela, o e-mail de recuperação traz o link
`{ADMIN_APP_URL}/redefinir-senha?token={token}` e também o token em texto, para
quem preferir colar. Sem ela, traz só o token. A inicialização recusa valores
que não sejam URL `http(s)` sem query, fragmento ou credenciais e exige `https`
fora de `APP_ENV=local`. Uma barra final é ignorada. O e-mail avisa que o token
vale por uma hora e que pedir um novo invalida o anterior. O convite continua
só com o token, porque o painel ainda não tem tela de aceite. Token e link
nunca vão para logs.

O Ciclo 4 adiciona `GET /api/v1/identity/team`,
`POST /api/v1/identity/invitations`,
`POST /api/v1/identity/invitations/accept` e
`PUT /api/v1/identity/team/{user_id}/role`. Os endpoints de equipe usam o tenant
ativo da sessão; não recebem `tenant_id` do cliente. `owner` pode gerir equipe;
`administrator` e `auditor` podem consultar a equipe, mas somente `owner` pode
convidar ou alterar papéis. Os papéis `catalog_manager`, `materials_manager`, `inventory_manager`,
`procurement_manager`, `customer_manager` e `auditor` são limitados às
permissões documentadas em
[`docs/decisions/ADR-003-autorizacao-equipe-auditoria.md`](docs/decisions/ADR-003-autorizacao-equipe-auditoria.md)
e, para matérias-primas, em
[`docs/decisions/ADR-007-materias-primas-e-unidades.md`](docs/decisions/ADR-007-materias-primas-e-unidades.md).
Convites expiram em 24 horas, são de uso único e não retornam o token na API.
No ambiente local, o token é enviado ao MailCatcher; staging/produção seguem sem
envio até a aprovação de um provedor. Uma identidade existente aceita o convite
com sua própria sessão; uma nova identidade define a senha ao aceitar.

O Ciclo 12 limita login, solicitação e confirmação de recuperação de senha e
aceitação de convite a 30 requisições por minuto, por operação e IP da conexão
direta. O limite é compartilhado por PostgreSQL; respostas excedentes usam
`429` e `Retry-After`. Dados de conexão ausentes ou falha do banco retornam
`503`. Atrás de proxy reverso ou balanceador, configure `TRUSTED_PROXIES`
(Ciclo 14); sem ela, cabeçalhos encaminhados são ignorados.
O servidor local escuta somente em `127.0.0.1`; exposição pública exige TLS e
decisão específica sobre a topologia. Consulte
[ADR-012](docs/decisions/ADR-012-limitacao-autenticacao.md).

O Ciclo 13 torna a sessão renovável
([ADR-014](docs/decisions/ADR-014-sessao-renovavel-refresh-cookie.md)). O login
mantém o corpo (`access_token`, agora válido por 15 minutos) e define o cookie
`fdc_admin_refresh` (`HttpOnly; SameSite=Strict; Path=/api/v1/auth`, com
`Secure` fora de `APP_ENV=local`). `POST /api/v1/auth/refresh` troca o cookie por
um novo JWT de acesso e um novo cookie, na mesma sessão e com a loja ativa
preservada. O token é de uso único, e reapresentar um token já substituído revoga a
sessão. Refresh e logout por cookie exigem `Origin` igual a uma origem de
`CORS_ALLOWED_ORIGINS`, e o CORS passa a enviar `Access-Control-Allow-Credentials`.
A sessão mantém a validade absoluta de 30 dias. O frontend precisa ser
*same-site* com a API: localmente, use `localhost` nos dois lados
(`CORS_ALLOWED_ORIGINS=http://localhost:5173` e o Admin chamando
`http://localhost:3000`); `127.0.0.1` e `localhost` são sites diferentes para o
navegador. Teste HTTP + PostgreSQL do fluxo, com `DATABASE_URL` e
`TEST_DATABASE_URL` apontando para a base dedicada:

```bash
TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test \
DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test \
cargo test --locked --test session_refresh_api
```

O Ciclo 14 endurece a segurança
([ADR-015](docs/decisions/ADR-015-endurecimento-seguranca-admin.md)):

- `RATE_LIMIT_SECRET` (obrigatório, ≥ 32 bytes, diferente de `JWT_SECRET`) deriva
  os hashes do limitador. Fora de `APP_ENV=local`, segredos com o prefixo de
  exemplo `replace-this-` são recusados na inicialização.
- `TRUSTED_PROXIES` lista IPs/CIDRs dos proxies reversos. Quando o par TCP é um
  deles, o cliente é o endereço mais à direita de `X-Forwarded-For` que não seja
  proxy confiável. Liste somente os proxies da borda: uma lista ampla permite
  forjar endereços.
- Login e pedido de redefinição também têm limite de 10 requisições por minuto
  por e-mail; corpos acima de 16 KiB nessas rotas respondem `413`.
- `AUTH_RATE_LIMIT_PER_MINUTE` (opcional, padrão `30`) define o limite por IP de
  cada operação pública de credencial
  ([ADR-020](docs/decisions/ADR-020-limite-autenticacao-configuravel-local.md)).
  Aceita de `1` a `100000` em `APP_ENV=local`; fora dele, valores acima de `30`
  são recusados na inicialização. `.env.example` e a CI usam `1000`, para que
  suítes paralelas a partir de `127.0.0.1` não esbarrem no limite. O limite por
  e-mail não muda.
- `STORE_READ_RATE_LIMIT_PER_MINUTE` (padrão `600`) e
  `STORE_WRITE_RATE_LIMIT_PER_MINUTE` (padrão `120`) limitam por IP as demais
  rotas públicas da loja
  ([ADR-036](docs/decisions/ADR-036-protecao-da-loja-publica-e-saida-da-parte-2.md)),
  com a mesma regra.
- `DELETE /api/v1/identity/team/{user_id}` (somente `owner`) remove um membro por
  desativação lógica: as permissões e a loja ativa são retiradas na hora, a
  remoção é auditada e um novo convite aceito reativa o membro.
- O pedido de redefinição responde `202` igualmente para contas existentes e
  inexistentes e envia o e-mail em segundo plano.
- Listagens recusam `offset` acima de 10.000.
- `HEALTH_READY_TOKEN` (obrigatório fora do local, ≥ 32 bytes) protege
  `GET /api/v1/health/ready`, que passa a exigir o cabeçalho `x-health-token` e
  responde `404` sem ele. `GET /api/v1/health/live` continua público.
- Toda resposta inclui `X-Content-Type-Options`, `X-Frame-Options`,
  `Referrer-Policy`, `Content-Security-Policy` e `Cache-Control: no-store`; fora
  do local, também `Strict-Transport-Security`.

Testes HTTP + PostgreSQL do ciclo, com as URLs de banco na base dedicada (o de
equipe com MailCatcher está em `team_management`):

```bash
TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test \
DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test \
cargo test --locked --test rate_limit_api --test team_removal_api \
  --test password_reset_api --test pagination_api
```

Em `rate_limit_api`, o teste
`hot_key_burst_does_not_hold_the_counter_row_during_durable_flush` simula
armazenamento lento abrindo as sessões das instâncias com `commit_delay` e
`commit_siblings` na URL do banco. Definir esses parâmetros exige que o papel do
banco de teste seja superusuário, como o `fdc` criado pelo Compose e pela CI.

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

Após aplicar as migrations, crie o primeiro usuário e tenant uma única vez. O
comando exige `FDC_BOOTSTRAP_ADMIN_EMAIL`, `FDC_BOOTSTRAP_ADMIN_PASSWORD`,
`FDC_BOOTSTRAP_TENANT_NAME` e `FDC_BOOTSTRAP_TENANT_SLUG` no ambiente; recusa
execução quando já existe usuário ou tenant:

```bash
cargo run -- bootstrap-owner
```

Em máquina com disco lento ou ocupado, os testes de concorrência (`cart_api`,
`checkout_api`) podem falhar com `503`: cada commit espera a gravação em disco e a
fila passa dos 2 s de espera por uma conexão. Desligue essa espera só na base de
testes, nunca na principal:

```bash
docker compose exec postgres psql -U fdc -d postgres \
  -c 'ALTER DATABASE fdc_backend_test SET synchronous_commit = off'
```

Os testes de integração de migrations existentes usam `TEST_DATABASE_URL` quando
definido e, caso contrário, `DATABASE_URL` do ambiente ou de `.env`. O teste de
constraints do catálogo exige `TEST_DATABASE_URL`, cria um schema aleatório
isolado para aplicar as migrations e o remove ao terminar. A URL deve apontar
para a base dedicada `fdc_backend_test`.

Com PostgreSQL local ativo e a base de teste criada, execute o teste focado:

```bash
TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test \
cargo test --locked --test migrations catalog_constraints_enforce_tenant_scope_and_uniqueness -- --exact
```

Para validar as rotas HTTP administrativas de catálogo, mantenha PostgreSQL
ativo, configure as variáveis de aplicação conforme `.env.example` e direcione
`DATABASE_URL` e `TEST_DATABASE_URL` à base dedicada. O teste usa IDs únicos,
verifica operações de categoria/produto/variante/preço e tentativas cross-tenant,
e remove os registros criados. Desde o Ciclo 15
([ADR-016](docs/decisions/ADR-016-codigos-de-erro-refinados-e-categorias-do-produto.md))
ele também cobre a leitura do produto e das suas categorias, a substituição
atômica e concorrente de categorias e os códigos `duplicate_sku` e
`duplicate_variant_combination`. Desde o ciclo R3 da simplificação
([ADR-027](docs/decisions/ADR-027-simplificacao-do-modelo.md)) cobre também a
descrição e o preço do produto, o nome e o preço próprio da variante, o preço
efetivo e os códigos `product_needs_price` e `active_variant_needs_price`:

```bash
TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test \
DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test \
cargo test --locked --test catalog_api
```

O Ciclo 6 adiciona `GET /api/v1/admin/inventory/variants/{variant_id}/stock`,
`GET /api/v1/admin/inventory/variants/{variant_id}/movements` e
`POST /api/v1/admin/inventory/variants/{variant_id}/movements`. As rotas usam
o tenant ativo da sessão e as permissões `inventory.stock.read` e
`inventory.stock.adjust`; cada tenant tem o local padrão `Principal`. Quantidades
são inteiras, saldo negativo é rejeitado e todo movimento exige um motivo
categorizado. O contrato completo está em
[`docs/openapi-admin-inventory.yaml`](docs/openapi-admin-inventory.yaml).
Cada criação de movimento exige um `Idempotency-Key` UUID, único por tenant;
repetir a mesma chave e os mesmos dados retorna o movimento original, enquanto
reutilizá-la com dados diferentes retorna conflito.

Para validar isolamento, histórico, rejeição de saldo negativo e concorrência,
mantenha PostgreSQL ativo, prepare a base dedicada `fdc_backend_test` e
configure as variáveis de aplicação conforme `.env.example`:

```bash
TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test \
DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test \
cargo test --locked --test inventory_api
```

O Ciclo 7 adiciona o cadastro de categorias e matérias-primas em
`/api/v1/admin/materials`, o catálogo fixo de unidades e conversões
permitidas por material. Unidades `unit`, `g`/`kg`, `cm`/`m` e `ml`/`l`
pertencem, respectivamente, às dimensões contagem, massa, comprimento e
volume. A unidade-base é imutável; conversões entre dimensões diferentes são
rejeitadas e fatores são canônicos. Quantidades são strings decimais exatas,
com até seis casas significativas; o backend rejeita precisão excedente sem
arredondar.

O saldo físico de matérias-primas e seus movimentos pertencem a Inventory e
ficam em rotas separadas das variantes: `/api/v1/admin/inventory/materials/{material_id}/stock`
e `/movements`. Movimentos registram quantidade e unidade informadas e o delta
convertido para a unidade-base; saldo negativo não é permitido. As permissões
`materials.read`/`materials.manage` são distintas de
`inventory.stock.read`/`inventory.stock.adjust`. O contrato está em
[`docs/openapi-admin-materials.yaml`](docs/openapi-admin-materials.yaml) e as
decisões em
[`docs/decisions/ADR-007-materias-primas-e-unidades.md`](docs/decisions/ADR-007-materias-primas-e-unidades.md).

Para validar as constraints de tenant, dimensão e precisão no PostgreSQL,
execute o teste de migration em schema isolado:

```bash
TEST_DATABASE_URL=postgres://DB_USER:DB_PASSWORD@127.0.0.1:5432/fdc_backend_test \
cargo test --locked --test migrations materials_constraints_enforce_tenant_scope_dimensions_and_precision -- --exact
```

O teste `inventory_api` também exercita o fluxo HTTP de categorias, materiais,
conversões, movimentos idempotentes, isolamento entre tenants, autorização,
concorrência e rejeição de saldo negativo.

O Ciclo 8 adiciona fornecedores e pedidos de compra em
`/api/v1/admin/procurement`. Pedidos em rascunho precisam ser aprovados antes
do recebimento; recebimentos parciais mantêm o saldo aberto e geram movimentos
`purchase_receipt` de matéria-prima em Inventory na mesma transação. Chaves
idempotentes são únicas por tenant, e cancelar um pedido parcial preserva os
recebimentos já registrados. Valores usam BRL e decimais exatos: quantidades
com até seis casas, custos unitários/componentes com até duas e extensões/totais
com até oito casas, sem arredondamento.

O papel `procurement_manager` recebe `materials.read` e `inventory.stock.adjust`
para selecionar materiais e receber compras; essa permissão também permite
ajustes manuais dos demais estoques de Inventory. A política e os limites do
ciclo estão em
[`docs/decisions/ADR-008-fornecedores-compras-recebimentos.md`](docs/decisions/ADR-008-fornecedores-compras-recebimentos.md)
e o contrato HTTP em
[`docs/openapi-admin-procurement.yaml`](docs/openapi-admin-procurement.yaml).

Para validar fornecedores, tenant scope, autorização HTTP (incluindo a rejeição
de recebimento por um `inventory_manager` sem permissão de Procurement),
aprovação, recebimentos parciais, idempotência, histórico, concorrência,
rollback transacional e cancelamento com PostgreSQL local, configure
`DATABASE_URL` e `TEST_DATABASE_URL` para a base dedicada `fdc_backend_test`
e execute:

```bash
TEST_DATABASE_URL=postgres://DB_USER:DB_PASSWORD@127.0.0.1:5432/fdc_backend_test \
DATABASE_URL=postgres://DB_USER:DB_PASSWORD@127.0.0.1:5432/fdc_backend_test \
cargo test --locked --test procurement_api
```

O teste usa identificadores exclusivos e remove os registros criados; não
aponta para a base principal.

As constraints de Procurement também são exercitadas em schema isolado no
PostgreSQL, incluindo FKs cross-tenant, total inconsistente, precisão de
quantidade e unicidade da chave idempotente por tenant:

```bash
TEST_DATABASE_URL=postgres://DB_USER:DB_PASSWORD@127.0.0.1:5432/fdc_backend_test \
cargo test --locked --test migrations procurement_constraints_enforce_tenant_scope_amounts_and_precision -- --exact
```

O Ciclo 9 adiciona o perfil administrativo de clientes em
`/api/v1/admin/customers`. O perfil contém nome, contatos opcionais de e-mail
ou telefone e endereços postais opcionais. Listagens retornam somente ID, nome
e estado; contatos/endereço aparecem apenas na consulta individual. Busca por
nome/contato e filtros de estado usam paginação, e as operações exigem
`customers.read` ou `customers.manage`.

O `PUT` substitui o perfil completo em uma transação. E-mails são únicos por
tenant sem distinção entre maiúsculas/minúsculas. Anonimização é manual e
explícita: preserva ID/estado, troca o nome por um valor genérico e remove
contatos/endereço, sem reescrever snapshots de pedidos; não existe exclusão
automática por prazo. A política está em
[`docs/decisions/ADR-009-clientes-administrativos.md`](docs/decisions/ADR-009-clientes-administrativos.md)
e o contrato HTTP em
[`docs/openapi-admin-customers.yaml`](docs/openapi-admin-customers.yaml).

Para validar o fluxo HTTP ponta a ponta com PostgreSQL local — incluindo busca
por contato, paginação, leitura resumida sem PII, autorização, isolamento na
busca e nos detalhes, e-mail duplicado, rollback de uma correção conflitante,
substituição do perfil, anonimização idempotente e reutilização do e-mail —
configure `DATABASE_URL` e `TEST_DATABASE_URL` para uma base dedicada, além das
configurações locais da aplicação, e execute:

```bash
TEST_DATABASE_URL=******127.0.0.1:5432/fdc_backend_test \
DATABASE_URL=******127.0.0.1:5432/fdc_backend_test \
cargo test --locked --test customer_api
```

O teste cria dados com IDs exclusivos e os remove ao terminar. As constraints
de tenant e contatos também são exercitadas em schema PostgreSQL isolado:

```bash
TEST_DATABASE_URL=******127.0.0.1:5432/fdc_backend_test \
cargo test --locked --test migrations customers_constraints_enforce_tenant_scope_and_email_uniqueness -- --exact
```

O Ciclo 10 adiciona a gestão de cupons em `/api/v1/admin/coupons` e a inbox
em `/api/v1/admin/notifications`. Cupons aceitam desconto percentual ou valor
fixo em BRL; o código normalizado é único por tenant e `DELETE` arquiva sem
liberar o código. Maior prioridade vem primeiro, seguida pela criação mais
recente. Limites de resgate são configuração futura: validar/contar resgates no
checkout e aplicar a regra de não acumular cupons ficam para a Parte 2.
`owner` e `administrator` podem gerir cupons; `auditor` pode consultá-los.
Todos os membros recebem cópias independentes de notificações de baixo estoque
e recebimentos, e podem consultar/marcar como lida somente a própria inbox.
Nenhum envio externo é realizado.

Os limiares opcionais de baixo estoque são configurados nas rotas
`/api/v1/admin/inventory/variants/{variant_id}/low-stock-threshold` e
`/api/v1/admin/inventory/materials/{material_id}/low-stock-threshold`, com
permissão `inventory.stock.adjust`. A unidade de produto acabado é inteira; a
de matéria-prima usa a unidade-base e decimal exato de até seis casas. Saldo
agregado menor ou igual ao limiar gera alerta na transição para baixo estoque;
saldo acima do limiar rearma o alerta. Configurar um limiar para item já abaixo
dele notifica imediatamente. Contratos completos:
[`docs/openapi-admin-promotions.yaml`](docs/openapi-admin-promotions.yaml),
[`docs/openapi-admin-notifications.yaml`](docs/openapi-admin-notifications.yaml)
e [`docs/openapi-admin-inventory.yaml`](docs/openapi-admin-inventory.yaml).
As decisões e os limites de escopo estão em
[`docs/decisions/ADR-010-cupons-notificacoes-internas.md`](docs/decisions/ADR-010-cupons-notificacoes-internas.md).

Para executar o teste HTTP integrado do ciclo, mantenha PostgreSQL local ativo,
crie/use uma base de teste dedicada chamada `fdc_backend_cycle10_test` e
configure `DATABASE_URL` e `TEST_DATABASE_URL` para essa base. Configure também
as variáveis locais da aplicação conforme `.env.example`; o teste aplica
migrations, cria registros com IDs exclusivos e remove as fixtures ao final:

```bash
cargo test --locked --test promotions_notifications_api
```

O Ciclo 11 adiciona filtros por status às listagens de produtos e matérias-
primas, consultas paginadas de baixo estoque e compras aguardando recebimento,
além da leitura tenant-scoped da auditoria. As respostas de baixo estoque não
incluem nomes de catálogo/materiais; consulte os contratos dos contextos donos.
Auditoria exige `audit.read` e não retorna o motivo livre nem payloads/PII.
Consulte
[`docs/openapi-admin-catalog.yaml`](docs/openapi-admin-catalog.yaml),
[`docs/openapi-admin-materials.yaml`](docs/openapi-admin-materials.yaml),
[`docs/openapi-admin-identity.yaml`](docs/openapi-admin-identity.yaml),
[`docs/openapi-admin-inventory.yaml`](docs/openapi-admin-inventory.yaml),
[`docs/openapi-admin-procurement.yaml`](docs/openapi-admin-procurement.yaml) e
[`docs/decisions/ADR-011-consultas-operacionais-e-fronteiras.md`](docs/decisions/ADR-011-consultas-operacionais-e-fronteiras.md).

Para executar os testes de integração e de fronteiras do ciclo, mantenha
PostgreSQL local ativo, crie/use a base dedicada `fdc_backend_cycle11_test` e
configure `DATABASE_URL` e `TEST_DATABASE_URL` para essa base. Configure as
demais variáveis da aplicação conforme `.env.example`. O teste aplica as
migrations, cria fixtures com IDs exclusivos e remove os registros criados:

```bash
cargo test --locked --test operations_api --test architecture_boundaries
```

A Parte 2, Ciclo 1, prepara e publica o conteúdo da vitrine em
`/api/v1/admin/storefront/*` (informações da loja, páginas, banners, coleções,
homepage, configurações e domínios; migration `0037_storefront_content.sql`).
O contrato está em
[`docs/openapi-admin-storefront.yaml`](docs/openapi-admin-storefront.yaml) e as
decisões em
[`docs/decisions/ADR-028-conteudo-e-identidade-publica-da-vitrine.md`](docs/decisions/ADR-028-conteudo-e-identidade-publica-da-vitrine.md).
Os testes precisam só do PostgreSQL local, de uma base dedicada (nunca a
principal) e das variáveis de `.env.example`; criam registros com IDs
exclusivos e os removem ao final:

```bash
export TEST_DATABASE_URL=postgres://DB_USER:DB_PASSWORD@127.0.0.1:5432/fdc_backend_test
export DATABASE_URL=$TEST_DATABASE_URL
cargo test --locked --test storefront_admin_api
cargo test --locked --test migrations -- storefront
```

A Parte 2, Ciclo 2, acrescenta a imagem do banner e o logo da loja (migration
`0038_content_images.sql`) e a leitura pública, sem autenticação, em
`/api/v1/public/stores/{store_slug}/*`. O contrato público está em
[`docs/openapi-public-storefront.yaml`](docs/openapi-public-storefront.yaml) e as
decisões em
[`docs/decisions/ADR-029-midia-e-leitura-publica-da-vitrine.md`](docs/decisions/ADR-029-midia-e-leitura-publica-da-vitrine.md).
Os testes abaixo usam as mesmas variáveis do bloco anterior; o de imagens exige
também o SeaweedFS local e cria e remove um bucket temporário:

```bash
cargo test --locked --test storefront_public_api
cargo test --locked --test migrations -- content_images
TEST_S3_ENDPOINT=http://127.0.0.1:8333 \
TEST_S3_ACCESS_KEY_ID=fdc-local-access-key \
TEST_S3_SECRET_ACCESS_KEY=fdc-local-secret-key \
cargo test --locked --test storefront_admin_api content_images_are_stored_in_object_storage -- --ignored
```

A Parte 2, Ciclo 3, acrescenta a publicação de produto na vitrine (migration
`0039_storefront_product_publications.sql`, que cria também a extensão
`unaccent`) e o catálogo público: categorias, produtos, detalhe e fotos. Produto
só aparece ao público quando publicado **e** `active` no Catalog; a migration
não publica nada, então homepage e coleções ficam sem produtos até a publicação
por `/api/v1/admin/storefront/products`. As decisões estão em
[`docs/decisions/ADR-030-catalogo-publico-e-publicacao-de-produto.md`](docs/decisions/ADR-030-catalogo-publico-e-publicacao-de-produto.md).
Os testes usam as variáveis dos blocos anteriores; o de fotos exige o SeaweedFS
local e cria e remove um bucket temporário:

```bash
cargo test --locked --lib storefront::
cargo test --locked --test migrations -- product_publications
cargo test --locked --test storefront_admin_api -- product_publication
cargo test --locked --test storefront_public_api
TEST_S3_ENDPOINT=http://127.0.0.1:8333 \
TEST_S3_ACCESS_KEY_ID=fdc-local-access-key \
TEST_S3_SECRET_ACCESS_KEY=fdc-local-secret-key \
cargo test --locked --test storefront_public_api public_catalog_photos_are_served_from_object_storage -- --ignored
```

A Parte 2, Ciclo 4, acrescenta a conta do consumidor (migration
`0040_consumer_accounts.sql`): registro, login, sessão por token bearer, perfil,
endereços de entrega e recuperação de acesso em
`/api/v1/public/stores/{store_slug}/account`. O e-mail de recuperação só é
enviado em `APP_ENV=local`, ao MailCatcher; fora dele o pedido responde `503`.
As decisões estão em
[`docs/decisions/ADR-031-identidade-e-conta-do-consumidor.md`](docs/decisions/ADR-031-identidade-e-conta-do-consumidor.md).
Com as variáveis dos blocos anteriores e, no último comando, o MailCatcher do
Compose ativo:

```bash
cargo test --locked --lib consumers
cargo test --locked --test consumer_account_api
cargo test --locked --test rate_limit_api --test customer_api
cargo test --locked --test consumer_account_api consumer_password_reset_flows_through_local_mailcatcher -- --ignored
```

A Parte 2, Ciclo 5, acrescenta o carrinho por loja e o registro de uso de cupons
(migration `0041_sales_carts_coupon_redemptions.sql`): rotas em
`/api/v1/public/stores/{store_slug}/cart`, para convidado (`X-Cart-Token`) ou
consumidor autenticado, com preço, disponibilidade e desconto recalculados no
servidor. `POST /cart` e `PUT /cart/coupon` usam o limite por IP de
`AUTH_RATE_LIMIT_PER_MINUTE`. O resgate de cupom é operação interna, sem rota.
As decisões estão em
[`docs/decisions/ADR-032-carrinho-e-cupons.md`](docs/decisions/ADR-032-carrinho-e-cupons.md).
Com as variáveis dos blocos anteriores:

```bash
cargo test --locked --lib sales
cargo test --locked --lib promotions
cargo test --locked --test cart_api
cargo test --locked --test coupon_redemption
cargo test --locked --test promotions_notifications_api --test architecture_boundaries
cargo test --locked --test rate_limit_api cart_creation_and_coupon_attempts_are_limited_per_address
```

Frete e estimativa de entrega
([ADR-033](docs/decisions/ADR-033-frete-e-estimativa-de-entrega.md)): o Admin
configura em `GET`/`PUT /api/v1/admin/shipping/settings`
([contrato](docs/openapi-admin-shipping.yaml)) e a loja cota em
`POST /api/v1/public/stores/{store_slug}/cart/shipping-quote`. A loja pode cotar
pelo SuperFrete
([ADR-039](docs/decisions/ADR-039-frete-pelo-superfrete-com-tabela-de-reserva.md)),
em `/api/v1/admin/shipping/carrier`; se ele falhar, vale a tabela por região. Exige
`SUPERFRETE_USER_AGENT` e `SUPERFRETE_CREDENTIALS_KEY`: sem elas, só a tabela é
usada. A loja cola o token da conta dela em
`PUT /api/v1/admin/shipping/carrier/token`; com as outras três variáveis, também
pode se conectar por OAuth. Fora de `APP_ENV=production`, o endereço é o do sandbox. Os testes
usam um SuperFrete falso local, nunca o real. Os testes HTTP + PostgreSQL usam as mesmas
variáveis dos testes do carrinho (`DATABASE_URL` e `TEST_DATABASE_URL` na base
dedicada, `APP_ENV=local` e as demais de `.env.example`), com o PostgreSQL do
Compose:

```bash
cargo test --locked --test shipping_api
```

Checkout e pedidos sem pagamento
([ADR-034](docs/decisions/ADR-034-checkout-pedidos-e-reservas.md)):
`POST /api/v1/public/stores/{store_slug}/checkout` e as rotas `/orders`
([contrato](docs/openapi-public-storefront.yaml)). Nenhum pagamento é cobrado; o
pedido expira em 72 horas. Os testes usam só o PostgreSQL do Compose, com as mesmas
variáveis dos testes do carrinho:

```bash
cargo test --locked --test checkout_api
```

Operação de pedidos, expedição e indicadores no Admin
([ADR-035](docs/decisions/ADR-035-operacao-de-pedidos-expedicao-e-indicadores.md)):
`/api/v1/admin/orders` e `GET /api/v1/admin/sales/metrics`
([contrato](docs/openapi-admin-orders.yaml)). A cobrança continua fora da
plataforma. Os testes HTTP + PostgreSQL usam as mesmas variáveis:

```bash
cargo test --locked --test order_admin_api
```

Proteção, contratos e saída da loja
([ADR-036](docs/decisions/ADR-036-protecao-da-loja-publica-e-saida-da-parte-2.md),
[relatório](docs/saida-parte-2-loja.md)). Toda rota pública da loja tem cota por
endereço: `STORE_READ_RATE_LIMIT_PER_MINUTE` (opcional, padrão `600`) e
`STORE_WRITE_RATE_LIMIT_PER_MINUTE` (opcional, padrão `120`) valem para o que não
tem cota própria; como `AUTH_RATE_LIMIT_PER_MINUTE`, só passam do padrão em
`APP_ENV=local`. As suítes que dividem `127.0.0.1` usam `100000`, como a CI:

```bash
cargo test --locked --test store_isolation_api
cargo test --locked --test order_consistency_api
cargo test --locked --test store_journey_api
python -m unittest discover -s tests/scripts
```

`order_consistency_api` e `store_journey_api` criam e removem um banco próprio no
servidor de `TEST_DATABASE_URL`; o usuário precisa de permissão para criar bancos.

Para verificar localmente os healthchecks e a persistência de PostgreSQL e S3
através de reinicialização, execute o smoke test Compose. Ele cria um projeto e
volumes temporários isolados e os remove ao terminar; não reinicia os serviços
nem apaga os dados do projeto principal. Requer Docker Compose v2 e acesso ao
Docker Hub; a imagem oficial AWS CLI `docker.io/amazon/aws-cli:2.33.0` é
declarada no Compose e não precisa estar instalada no host:

```bash
bash scripts/test-compose-persistence.sh
```

Para validar readiness com PostgreSQL e SeaweedFS reais, mantenha os serviços
locais ativos e use a base de teste dedicada criada para os testes de integração:

```bash
TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test \
TEST_S3_ENDPOINT=http://127.0.0.1:8333 \
cargo test --lib readiness_returns_ok_with_postgres_and_seaweedfs -- --ignored
```

Para validar localmente o fluxo completo de recuperação (PostgreSQL, endpoints
HTTP, SMTP, MailCatcher e revogação da sessão), crie uma base dedicada uma vez:

```bash
docker compose exec -T postgres createdb -U fdc fdc_backend_test
```

Com Postgres e MailCatcher ativos via Compose, execute o teste ignorado por
padrão:

```bash
TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test \
cargo test --lib password_reset_flows_through_local_mailcatcher -- --ignored
```

O teste cria um usuário aleatório e o remove ao terminar; migrations ficam
registradas somente nessa base de teste. Ele também confere o assunto e o corpo
em português e o link `http://localhost:5173/redefinir-senha?token=...` do
e-mail (ADR-026). O e-mail capturado fica visível em `http://localhost:1080`.

Para validar o fluxo HTTP de convite, papéis, auditoria e isolamento entre dois
tenants, mantenha PostgreSQL e MailCatcher locais ativos. Configure as demais
variáveis de aplicação no `.env` e direcione ambas as URLs de banco para a base
dedicada:

```bash
TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test \
DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test \
cargo test --locked --test team_management -- --ignored
```

O teste cria tenants/usuários com IDs exclusivos e remove seus registros ao
terminar. O CI provisiona MailCatcher e executa este alvo explicitamente.

O PostgreSQL fica disponível em `localhost:5432`. O SeaweedFS oferece a API S3
em `http://localhost:8333`; o MailCatcher captura e-mails locais em
`http://localhost:1080` e recebe SMTP em `localhost:1025`. As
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

### Simplificação do modelo (ADR-027)

A refatoração descrita em
[`docs/plano_simplificacao.md`](docs/plano_simplificacao.md) removeu os
contextos de recursos produtivos, ficha técnica e roteiro, custeio e ordens de
produção (Ciclos 17 a 22), o papel `production_manager` e a disponibilidade por
material. A migration `0029_remove_industrial_contexts.sql` apaga as tabelas e
os dados desses contextos. A migration
`0030_remove_stock_valuation_add_material_unit_cost.sql` remove a valorização do
estoque do Ciclo 16 (custo médio, valorização do saldo, reavaliação, `unit_cost`
nos movimentos e a permissão `inventory.costs.read`) e cria o custo unitário do
material: `unit_cost` em BRL por unidade-base, atualizado por cada recebimento
de compra com o último preço rateado e editável em
`PUT /api/v1/admin/materials/{material_id}/unit-cost` (`materials.manage`). As
mudanças de contrato para o frontend estão em
[`docs/frontend_simplificacao.md`](docs/frontend_simplificacao.md).

Para verificar a remoção do esquema e das rotas em uma base dedicada de testes:

```bash
TEST_DATABASE_URL=postgres://DB_USER:DB_PASSWORD@127.0.0.1:5432/fdc_backend_test \
DATABASE_URL=postgres://DB_USER:DB_PASSWORD@127.0.0.1:5432/fdc_backend_test \
cargo test --locked --test migrations simplification \
  && cargo test --locked --test catalog_api removed_industrial_routes
```

A migration `0031_product_price_description_variant_name.sql` leva o preço do
contexto Pricing para o Catalog: o produto ganha descrição e preço, a variante
ganha nome e preço próprio opcional, e a rota de preço por variante sai. Para
verificar a conversão dos dados antigos em schema isolado:

```bash
TEST_DATABASE_URL=postgres://DB_USER:DB_PASSWORD@127.0.0.1:5432/fdc_backend_test \
cargo test --locked --test migrations simplification_moves_prices_into_the_catalog -- --exact
```

O ciclo R4 permite editar o estoque da variante pela quantidade desejada em
`PUT /api/v1/admin/inventory/variants/{variant_id}/stock` (com
`Idempotency-Key` e `inventory.stock.adjust`). O Inventory grava um ajuste
`inventory_count` com a diferença, e a listagem de variantes do catálogo traz
`stock_quantity`. A migration `0032_inventory_stock_set_requests.sql` registra
os pedidos para a repetição idempotente. Para verificar o fluxo, inclusive os
pedidos concorrentes:

```bash
TEST_DATABASE_URL=postgres://DB_USER:DB_PASSWORD@127.0.0.1:5432/fdc_backend_test \
DATABASE_URL=postgres://DB_USER:DB_PASSWORD@127.0.0.1:5432/fdc_backend_test \
cargo test --locked --test inventory_api variant_stock_is_set_to_a_desired_quantity
```

O ciclo R5 dá a cada variante uma lista de materiais e os custos de mão de obra,
máquina e perda em `GET`/`PUT /api/v1/admin/catalog/variants/{variant_id}/costs`.
O backend calcula o custo total e a margem a partir do custo unitário atual de
cada material. A migration `0033_variant_materials_and_costs.sql` cria a ficha.
Para verificar o cálculo e o isolamento entre tenants:

```bash
TEST_DATABASE_URL=postgres://DB_USER:DB_PASSWORD@127.0.0.1:5432/fdc_backend_test \
DATABASE_URL=postgres://DB_USER:DB_PASSWORD@127.0.0.1:5432/fdc_backend_test \
cargo test --locked --test catalog_api variant_costs_are_calculated_from_material_costs
```

O ciclo R6 guarda as fotos da variante no object storage S3, em
`/api/v1/admin/catalog/variants/{variant_id}/photos`. São aceitos JPEG, PNG e
WebP até 5 MiB e até 20 fotos por variante, e a primeira foto é a principal. A
migration `0034_catalog_variant_photos.sql` cria o registro das fotos. O teste
é opt-in: exige PostgreSQL e SeaweedFS do Compose (com as mesmas variáveis
`TEST_S3_*` do teste de readiness) e cria um bucket temporário, removido ao
final junto com os registros, mesmo quando uma asserção falha.

```bash
docker compose up -d postgres seaweedfs
TEST_DATABASE_URL=postgres://DB_USER:DB_PASSWORD@127.0.0.1:5432/fdc_backend_test \
DATABASE_URL=postgres://DB_USER:DB_PASSWORD@127.0.0.1:5432/fdc_backend_test \
cargo test --locked --test catalog_api variant_photos_are_stored_in_object_storage -- --ignored
```

O ciclo R8 dá a cada material e a cada produto uma foto opcional, em
`/api/v1/admin/materials/{material_id}/photo` e
`/api/v1/admin/catalog/products/{product_id}/photo` (`PUT` envia ou troca,
`GET` devolve a imagem, `DELETE` remove), com as mesmas regras de formato e
tamanho. As migrations `0035_material_photo.sql` e
`0036_catalog_product_photo.sql` guardam os metadados no próprio registro. Os
testes também são opt-in, com os mesmos serviços e variáveis, e removem o
bucket temporário e os registros mesmo quando uma asserção falha:

```bash
docker compose up -d postgres seaweedfs
TEST_DATABASE_URL=postgres://DB_USER:DB_PASSWORD@127.0.0.1:5432/fdc_backend_test \
DATABASE_URL=postgres://DB_USER:DB_PASSWORD@127.0.0.1:5432/fdc_backend_test \
cargo test --locked --test materials_api material_photo_is_stored_in_object_storage -- --ignored
TEST_DATABASE_URL=postgres://DB_USER:DB_PASSWORD@127.0.0.1:5432/fdc_backend_test \
DATABASE_URL=postgres://DB_USER:DB_PASSWORD@127.0.0.1:5432/fdc_backend_test \
cargo test --locked --test catalog_api product_photo_is_stored_in_object_storage -- --ignored
```

Para verificar o custo unitário do material atualizado pelo recebimento real, a
edição manual e a recusa de `unit_cost` nos movimentos:

```bash
TEST_DATABASE_URL=postgres://DB_USER:DB_PASSWORD@127.0.0.1:5432/fdc_backend_test \
DATABASE_URL=postgres://DB_USER:DB_PASSWORD@127.0.0.1:5432/fdc_backend_test \
cargo test --locked --test procurement_api --test inventory_api
```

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

Decisões de fundação e identidade estão registradas em
[ADR-001](docs/decisions/ADR-001-fundacao-e-ambiente-local.md) e
[ADR-002](docs/decisions/ADR-002-identidade-administrativa-autenticacao.md).

O relatório de saída da Parte 1 resume as APIs administrativas disponíveis,
permissões, evidências de segurança, validações e checklist de handoff para o
frontend Admin: [Relatório de saída da Parte 1](docs/saida-parte-1-admin.md).

Para repetir os testes do limitador, mantenha PostgreSQL ativo, crie uma base
dedicada e configure `.env` conforme `.env.example`. `DATABASE_URL` e
`TEST_DATABASE_URL` devem apontar para essa mesma base; o teste aplica
migrations e limpa os registros que cria:

```bash
DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test \
TEST_DATABASE_URL=postgres://fdc:fdc_local_password@127.0.0.1:5432/fdc_backend_test \
cargo test --locked --test rate_limit_api
```
