# ADR-012: Limitação de requisições de autenticação

## Status

Accepted. Identificação do cliente atrás de proxy, limite por conta e segredo
do hash alterados pelo [ADR-015](ADR-015-endurecimento-seguranca-admin.md)
(Ciclo 14): `TRUSTED_PROXIES` habilita `X-Forwarded-For` somente a partir de
proxies confiáveis, login e redefinição têm limite por e-mail e o hash usa
`RATE_LIMIT_SECRET`. O ADR-015 também define que os incrementos usam commit
assíncrono (`synchronous_commit = off` só na transação do contador).
O [ADR-020](ADR-020-limite-autenticacao-configuravel-local.md) torna o limite
por IP configurável por `AUTH_RATE_LIMIT_PER_MINUTE` (padrão 30), só podendo
ser aumentado em `APP_ENV=local`.

> Nota ([ADR-031](ADR-031-identidade-e-conta-do-consumidor.md)): o mesmo
> limitador cobre as rotas de credencial do consumidor, com operações
> `consumer_*`; a cota por e-mail também é separada por loja.

Ampliado pelo [ADR-036](ADR-036-protecao-da-loja-publica-e-saida-da-parte-2.md): todas as rotas públicas da loja têm cota por endereço.

## Contexto

O Ciclo 12 precisa limitar abuso das operações públicas que verificam
credenciais. O backend é acessado por conexão direta, sem proxy reverso, e pode
ter mais de uma instância. A seleção de tenant e as permissões continuam sendo
responsabilidade de Identity, independentemente do limite.

## Decisão

- `POST /api/v1/auth/login`, `POST /api/v1/auth/password-reset`,
  `POST /api/v1/auth/password-reset/confirm` e
  `POST /api/v1/identity/invitations/accept` têm limites independentes de
  30 requisições por minuto por endereço IP da conexão direta. Requisições
  inválidas também contam. A janela fixa começa na primeira requisição.
- Exceder o limite retorna `429`, erro `rate_limit_exceeded` e `Retry-After`
  em segundos. Origens CORS autorizadas podem ler esse cabeçalho.
- O endereço vem exclusivamente do socket; `Forwarded` e `X-Forwarded-For`
  são ignorados. Não implantar atrás de proxy, balanceador ou NAT compartilhado
  presumindo que o limite identifique cada cliente: nesses casos é necessária
  uma decisão explícita sobre proxies confiáveis e endereços de origem.
- Contadores são compartilhados no PostgreSQL e atualizados atomicamente,
  inclusive sob concorrência entre instâncias. Ausência do endereço ou
  indisponibilidade do banco retorna `503`, sem executar a operação protegida.
- O banco armazena um hash derivado do IP e de `JWT_SECRET`, não o IP literal.
  Todas as instâncias precisam usar o mesmo segredo; sua rotação reinicia
  efetivamente os contadores. Linhas antigas são removidas oportunisticamente
  em lotes durante requisições posteriores; sem tráfego não há limpeza
  imediata. O hash é pseudônimo e deve ser tratado como dado potencialmente
  pessoal.
- O limite não é um mecanismo por conta nem uma proteção completa contra
  ataques distribuídos. NATs com muitos usuários podem atingir o limite em
  conjunto. A política deve ser reavaliada antes de exposição pública,
  inclusive considerando TLS e controles de borda.

## Consequências

- Uma instância adicional não amplia a cota do mesmo IP.
- O armazenamento é transitório, mas limpeza depende de tráfego. A operação
  deve monitorar crescimento da tabela `auth_rate_limits`.
- A aplicação local ainda escuta em `127.0.0.1`; este ADR não autoriza
  exposição pública em HTTP nem define terminação TLS.
