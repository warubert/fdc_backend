# Research — Conta e perfil de consumidor (Parte 2, Ciclo 4)

Decisões técnicas que resolvem o Technical Context do [plan.md](plan.md). As decisões de produto vieram do clarify (spec, seção Clarifications). Cada item vira uma seção do ADR-031.

## R1 — Novo contexto `consumers` (identidade do consumidor)

- **Decision**: criar o bounded context `src/consumers` (domínio `src/consumers.rs`, `consumers/application.rs`, `consumers/infrastructure.rs`, `consumers/recovery.rs` e `consumers/recovery/smtp.rs`), dono de conta, sessão e token de recuperação do consumidor. Rotas em `src/presentation/consumer_account.rs`.
- **Rationale**: arquitetura §5.1 ("não confundir usuário da plataforma com usuário de uma loja") e ADR-002/ADR-009 rejeitam reutilizar `users`. Um contexto separado torna verificável (teste arquitetural) que o consumidor não importa `identity::application`, papéis nem permissões.
- **Alternatives**: submódulo de `identity` (mistura identidades e facilita herdar permissões por engano); submódulo de `customers` (o CRM é perfil, não credencial; o ADR-009 separa os dois).

## R2 — Primitivas de credencial compartilhadas (`src/credentials.rs`)

- **Decision**: extrair para `src/credentials.rs` as funções puras/síncronas hoje privadas em `identity::application` e `identity::recovery`: `hash_password` (Argon2id com os parâmetros atuais), `verify_password`, `dummy_password_hash` (verificação em tempo comparável), `validate_password` (12 a 1024 bytes), `random_token_hex` (32 bytes do `SysRng`, 64 hex) e `token_hash` (SHA-256). `identity` passa a chamar essas funções sem mudar comportamento; `consumers` também.
- **Rationale**: as duas identidades precisam de parâmetros de hash idênticos e auditados num só lugar; duplicar código criptográfico é risco maior que um módulo pequeno e coeso. Não é um `shared` genérico: só primitivas de credencial, sem tipos de domínio.
- **Alternatives**: duplicar no `consumers` (divergência silenciosa de parâmetros); `consumers` importar `identity::application` (viola a separação que o teste arquitetural precisa garantir).

## R3 — Sessão: token opaco bearer (clarify Q1)

- **Decision**: login e registro emitem `access_token` = 64 hex (256 bits), `token_type = "Bearer"`, `expires_at` (segundos Unix). Persistido em `consumer_sessions` só como SHA-256 (32 bytes), com `tenant_id`, `account_id`, `expires_at = now() + 30 dias`, `revoked_at`. Sem renovação nem extensão. Cada requisição autenticada: resolver a loja pelo slug, extrair o bearer, calcular o hash e buscar sessão não revogada, não expirada, **do mesmo `tenant_id` resolvido**; senão `401 unauthenticated`.
- **Rationale**: independe da topologia de domínios (lojas com domínio próprio são cross-site com a API), não há cookie, logo não há CSRF; revogação imediata como no admin.
- **Isolamento das credenciais**: o admin só aceita JWT assinado com `JWT_SECRET` e `jti` de `auth_sessions`; o token do consumidor não é JWT e falha no parse (`401`). Um JWT admin apresentado às rotas de consumidor não tem hash em `consumer_sessions` (`401`). Testes HTTP cobrem os dois sentidos.
- **Alternatives**: JWT + refresh em cookie (quebra com domínio próprio); cookie de sessão (CSRF).

## R4 — Registro atômico com cliente do CRM (clarify Q2, Q3, Q5)

- **Decision**: `POST …/account/register` com `name`, `email`, `password`. Aplicação valida formato (nome 1–160 aparado, e-mail normalizado como no admin, senha por `validate_password`), calcula o hash Argon2id **fora da transação** e chama `ConsumerAccountRepository::register`. A infraestrutura, numa transação: (1) cria o cliente no CRM pelo adapter `customers::infrastructure::create_customer_for_consumer_on_connection(tx, tenant, customer_id, name, email)`; (2) insere a conta (`consumer_accounts`, `UNIQUE (tenant_id, lower(email))`); (3) cria a sessão. Violação da unicidade da conta → rollback de tudo → `409 email_already_registered`. Resposta `201` com `account` e `session`.
- **Colisão de e-mail no CRM**: se outro cliente do CRM (criado pelo lojista, sem conta) já tem esse e-mail como contato, o adapter cria o cliente **sem** o contato de e-mail (`INSERT … ON CONFLICT (tenant_id, lower(value)) WHERE contact_kind = 'email' DO NOTHING`). A conta nunca assume um cliente existente por e-mail não verificado (privacidade: o consumidor não passa a ver dados do CRM de outra pessoa) e a resposta não revela a existência do cliente do CRM. Registrado em `decisoes-autonomas.md`.
- **Concorrência**: dois registros simultâneos com o mesmo e-mail → um commit, o outro falha na unicidade e desfaz o cliente criado.
- **Rationale**: atomicidade exigida (nenhum cliente órfão nem conta sem cliente); FK composta garante o vínculo no banco.

## R5 — Perfil e endereços pertencem ao CRM (clarify Q5)

- **Decision**: a conta guarda só `email`, `password_hash`, `customer_id`. Perfil (nome, telefone) e endereços são lidos e gravados por novos casos de uso **do Customers** voltados ao consumidor, chamados pelo `consumers` através de uma porta definida no `consumers::application` (`CustomerProfilePort`) e implementada por um adapter de infraestrutura que delega ao `CustomersService`:
  - `consumer_profile(tenant, customer_id)` → nome, telefone principal, endereços;
  - `update_consumer_profile(tenant, customer_id, name, phone: Option)` → renomeia e substitui o contato de telefone **principal** (cria, altera ou remove só ele; outros contatos do CRM ficam intactos);
  - `add_consumer_address`, `update_consumer_address`, `remove_consumer_address`, `set_default_consumer_address` (todos com `customer_id` vindo da sessão, nunca do cliente HTTP).
- Cada caso de uso trava a linha do cliente (`FOR UPDATE`) e recusa cliente não `active` como `NotFound`. Endereço de outro cliente/loja → `NotFound` (404).
- **Limite de 10 endereços** e "primeiro endereço vira padrão" ficam nos casos de uso do consumidor no Customers; o `PUT` administrativo não tem limite novo.
- **Rationale**: o CRM é dono do perfil (escolha do usuário); a validação de endereço fica no domínio do Customers; o `consumers` não lê tabelas `customers_*`.
- **Alternatives**: `consumers` gravando direto em `customers_addresses` (quebra ownership).

## R6 — Extensão do endereço do CRM e marca de padrão

- **Decision**: migration `0040` acrescenta a `customers_addresses`: `recipient_name TEXT NULL` (≤120), `number TEXT NULL` (≤20), `district TEXT NULL` (≤120), `is_default BOOLEAN NOT NULL DEFAULT false`, com `CREATE UNIQUE INDEX customers_addresses_one_default ON customers_addresses (tenant_id, customer_id) WHERE is_default`. No domínio, `CustomerAddress` ganha esses campos (opcionais) e um construtor de **endereço de entrega** (`CustomerAddress::delivery`) que exige destinatário, número, bairro, CEP de 8 dígitos (aceita `00000-000`, grava só dígitos), UF entre as 27 siglas e país `BR`.
- **Contrato administrativo**: `GET`/`POST`/`PUT` de clientes passam a aceitar e devolver `recipient_name`, `number`, `district` (opcionais) e `is_default` (padrão `false`; no máximo um `true` por requisição, senão `422`). O `PUT` continua substituindo todos os endereços (novos IDs), como no ADR-009; consequência documentada: o ID de um endereço do consumidor muda depois de um `PUT` administrativo, e campos omitidos pelo lojista são apagados (semântica de substituição já existente).
- **Rationale**: compatível com o contrato atual (campos novos opcionais), garante um padrão por cliente no banco.

## R7 — Anonimização remove a conta do consumidor

- **Decision**: `consumer_accounts` tem FK composta `(tenant_id, customer_id) → customers (tenant_id, id) ON DELETE CASCADE`, e a anonimização do Customers (que não apaga a linha do cliente) chama, na mesma transação, o adapter `consumers::infrastructure::delete_account_for_customer_on_connection(tx, tenant, customer)`, que apaga a conta; sessões e tokens caem por cascata. A sessão passa a responder `401`, o login falha como credencial inválida e o e-mail fica livre para novo registro.
- **Rationale**: a anonimização (ADR-009) remove dados pessoais; manter e-mail e hash de senha na conta contrariaria isso. Adapter `*_on_connection` entre contextos é o padrão já usado (ADR-028).
- **Alternatives**: verificar o status do cliente a cada requisição (consulta extra e dado pessoal retido); desativar a conta mantendo e-mail (retém PII).

## R8 — Login sem enumeração

- **Decision**: e-mail inválido de formato ou vazio → `422`; conta inexistente → `verify_password` contra `dummy_password_hash` e `401 unauthenticated`; senha errada → `401 unauthenticated` com o mesmo corpo. Senha vazia ou acima de 1024 bytes → `401` sem hash (igual ao admin).

## R9 — Limite de tentativas

- **Decision**: o middleware `limit_auth_requests` passa a reconhecer, além dos caminhos atuais, `POST /api/v1/public/stores/{slug}/account/{register|login|password-reset|password-reset/confirm}` por casamento de segmentos. Operações por IP: `consumer_register`, `consumer_login`, `consumer_password_reset`, `consumer_password_reset_confirm` (limite configurável `AUTH_RATE_LIMIT_PER_MINUTE`). Por conta (10/min, corpo até 16 KiB, `413` acima): `consumer_register_account`, `consumer_login_account`, `consumer_password_reset_account`, com hash `"{secret}:consumer:{slug}:{email}"` para separar lojas. Mesma tabela `auth_rate_limits`, mesmo `429` + `Retry-After`.
- **Rationale**: aceite de P2-18 (contra enumeração) e Q2 (409 mitigado por limite). P2-42 revisará os demais endpoints públicos.

## R10 — Recuperação de acesso (clarify Q4)

- **Decision**: `consumer_password_reset_tokens` (`tenant_id`, `account_id`, `token_hash` 32 bytes único, `expires_at = now() + 1 h`, `used_at`). `POST …/account/password-reset {email}`:
  1. sem entregador configurado → `503 service_unavailable` antes de olhar a conta (igual para todos);
  2. valida formato do e-mail (`422`);
  3. se a conta existe na loja: marca tokens pendentes como usados e grava o novo hash;
  4. responde `202` sem corpo em ambos os casos; a entrega roda em `tokio::spawn`; falha remove o token e registra aviso sem e-mail nem token.
- `POST …/account/password-reset/confirm {token, new_password}`: senha validada (`422`); numa transação, token com `FOR UPDATE`, da loja resolvida, não usado e não expirado → troca o hash, marca usado, revoga todas as sessões da conta; senão `401 unauthenticated` (mesmo contrato do admin). `204` no sucesso.
- **Porta**: `ConsumerAccountNotifier` (`is_available`, `send_password_reset(email, store_slug, token)`), adapter `SmtpConsumerAccountNotifier` construído só quando `local_smtp` existe (já é exclusivo de `APP_ENV=local` em `config.rs`). Texto por função pura `consumer_password_reset_email(store_slug, token)`: assunto "Redefinição de senha da sua conta", corpo em português com o slug da loja, o token em linha própria, validade de uma hora, uso único, invalidação do anterior e orientação para ignorar. Sem link (URL da loja é decisão da Parte 3).
- `Debug` dos tipos que carregam token é redigido.

## R11 — Erros e contrato

- `401 unauthenticated`: credencial inválida, sessão ausente/expirada/revogada/de outra loja, token de recuperação inválido.
- `404 not_found`: loja não resolvida; endereço de outra conta.
- `409 email_already_registered` (refinado); `409 address_limit_reached` (refinado).
- `422 validation_error`; `429 rate_limit_exceeded`; `503 service_unavailable`.
- `Cache-Control: no-store` em todas as respostas de conta (já é o padrão dos cabeçalhos de segurança; as rotas de conta não o sobrescrevem).
- OpenAPI: rotas em `docs/openapi-public-storefront.yaml` com `securitySchemes.consumerBearer`; campos de endereço novos em `docs/openapi-admin-customers.yaml`.

## R12 — Testes e infraestrutura local

- Domínio/unitários em `tests/unit/` espelhando `src/` (`credentials.rs`, `consumers.rs`, `consumers/application.rs`, `consumers/recovery.rs`, `customers.rs`), com `#[cfg(test)] #[path] mod tests;` nos fontes.
- Integração com PostgreSQL real em `tests/integration/consumer_account_api.rs` (registrado em `Cargo.toml`), cobrindo migration, registro/login/logout, isolamento admin↔consumidor e entre lojas, perfil/endereços, concorrência de registro e de padrão, anonimização, recuperação com entregador de teste e captura de logs.
- `consumer_password_reset_flows_through_local_mailcatcher` (`#[ignore]`, MailCatcher local) adicionado ao workflow de CI ao lado dos testes `--ignored` existentes.
- `tests/integration/migrations.rs` e `tests/integration/architecture_boundaries.rs` estendidos.
