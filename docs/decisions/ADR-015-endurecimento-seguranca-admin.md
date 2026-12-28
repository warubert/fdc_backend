# ADR-015: Endurecimento de segurança da API administrativa

## Status

Accepted. O limite por IP do ADR-012 passou a ser configurável em ambiente
local pelo [ADR-020](ADR-020-limite-autenticacao-configuravel-local.md); o
limite por conta definido aqui não muda.

> Nota ([ADR-031](ADR-031-identidade-e-conta-do-consumidor.md)): o mesmo
> limitador cobre as rotas de credencial do consumidor, com operações
> `consumer_*`; a cota por e-mail também é separada por loja.

## Contexto

Uma revisão de segurança posterior ao Ciclo 13 não encontrou falhas críticas
(injeção SQL, IDOR entre tenants ou rotas administrativas sem autenticação), mas
apontou lacunas de operação e configuração:

1. o limite de autenticação do ADR-012 usa somente o endereço do socket; atrás
   de proxy reverso todos os clientes compartilham um contador, e não há limite
   por conta;
2. não existe forma de retirar o acesso de um membro da equipe;
3. o `JWT_SECRET` de exemplo é aceito fora do ambiente local;
4. a solicitação de redefinição de senha permite enumerar contas pelo tempo de
   resposta e pelo `503` em falha de entrega;
5. `offset` de paginação não tem teto;
6. o hash do limite de autenticação reutiliza o `JWT_SECRET`;
7. `GET /api/v1/health/ready` é público;
8. respostas não carregam cabeçalhos de segurança HTTP.

Este ADR altera o ADR-012 (itens 1 e 6) e complementa o ADR-003 (item 2).

## Decisões

### Endereço do cliente atrás de proxies confiáveis

- `TRUSTED_PROXIES` é uma lista opcional de IPs ou blocos CIDR separados por
  vírgula. Vazia (padrão) mantém o comportamento do ADR-012: somente o endereço
  do socket é usado e `X-Forwarded-For` é ignorado.
- Quando o par TCP pertence a um proxy confiável, o cliente é o endereço mais à
  direita de `X-Forwarded-For` que não pertença a um proxy confiável. Cabeçalhos
  repetidos são lidos em ordem. Se o cabeçalho estiver ausente, contiver um
  valor inválido ou só listar proxies confiáveis, usa-se o endereço do socket:
  um valor forjado nunca substitui o par direto não confiável.
- `Forwarded` (RFC 7239) continua ignorado.

### Limite por conta

- `POST /api/v1/auth/login` e `POST /api/v1/auth/password-reset` também têm
  limite de 10 requisições por minuto por e-mail normalizado (aparado e em
  minúsculas), além do limite por IP. O contador por conta usa o mesmo
  armazenamento e janela fixa do ADR-012, com operações `login_account` e
  `password_reset_account`.
- O limite por IP é verificado primeiro; requisições rejeitadas por IP não
  consomem a cota da conta. Corpos sem e-mail legível seguem para o handler,
  que responde com erro de validação.
- Os corpos dessas rotas são lidos pelo limitador até 16 KiB; acima disso a
  resposta é `413` com erro `payload_too_large`.
- Consequência aceita: um terceiro pode impedir o login de uma conta específica
  por até um minuto de cada vez. A alternativa sem limite por conta não contém
  força bruta distribuída.

### Segredo próprio para o limitador

- `RATE_LIMIT_SECRET` é obrigatório, tem pelo menos 32 bytes e precisa ser
  diferente de `JWT_SECRET`. Os hashes de IP e de conta são derivados dele.
  Todas as instâncias usam o mesmo valor; sua rotação reinicia os contadores.

### Durabilidade dos contadores do limitador

- Cada incremento do limite de autenticação (por IP e por conta) roda em uma
  transação com `SET LOCAL synchronous_commit = off`: o commit libera a linha do
  contador sem esperar o flush durável do WAL. A configuração vale só para essa
  transação e não altera a durabilidade das demais escritas.
- Motivo: requisições concorrentes da mesma chave disputam a mesma linha de
  `auth_rate_limits`. Com commit síncrono, cada uma segurava a linha durante o
  fsync da anterior; com armazenamento lento a fila ocupava todas as conexões
  do pool por mais que o `acquire_timeout` de 2 s, e as requisições excedentes,
  inclusive de outras rotas, recebiam `503`.
- Consequência aceita: após uma queda do PostgreSQL, incrementos confirmados nos
  últimos instantes (até cerca de três vezes `wal_writer_delay`) podem se perder,
  concedendo poucas tentativas extras dentro da janela. A atomicidade da
  contagem entre instâncias e o `503` em falha do banco não mudam.

### Segredos de exemplo

- Fora de `APP_ENV=local`, a configuração recusa `JWT_SECRET`,
  `RATE_LIMIT_SECRET` e `HEALTH_READY_TOKEN` com o prefixo `replace-this-`,
  usado pelos valores de exemplo versionados em `.env.example`.
- `TRUSTED_PROXIES` inválido, ou com prefixo `/0`, impede a inicialização.

### Remoção de membro

- O proprietário remove um membro com
  `DELETE /api/v1/identity/team/{user_id}`, que responde `204`. A operação exige
  `team.manage` e é confirmada como proprietário na mesma transação, como as
  demais operações de equipe.
- A membership é desativada logicamente (`memberships.removed_at`), sem apagar
  linhas: cupons, convites e auditoria continuam referenciando o membro. O
  proprietário não pode ser removido; o banco também impede isso.
- Na mesma transação, sessões do usuário com a loja ativa perdem a loja ativa e
  a auditoria registra `team.member.removed` (tipo `membership`, ID do usuário).
  Como permissões são lidas a cada requisição, o acesso cessa imediatamente.
  Sessões e acesso a outras lojas do usuário não são afetados.
- Memberships removidas não aparecem na equipe, não concedem permissões, não
  permitem selecionar a loja e não recebem notificações internas. Um novo
  convite aceito reativa a membership com o papel convidado.
- Alvo inexistente, já removido ou de outro tenant responde `403`, como na
  alteração de papel.

### Redefinição de senha sem enumeração

- Com sender configurado, `POST /api/v1/auth/password-reset` responde `202`
  depois de validar o formato do e-mail e persistir o token (quando a conta
  existe). O envio ocorre em segundo plano; falha de entrega remove o token e é
  registrada em log sem e-mail nem token. A resposta não varia entre conta
  existente e inexistente. Sem sender, a resposta continua `503`.

### Paginação

- Todas as listagens administrativas recusam `offset` acima de 10.000 com erro
  de validação. Paginação por cursor fica para quando houver necessidade de
  percorrer volumes maiores.

### Readiness

- `HEALTH_READY_TOKEN` (pelo menos 32 bytes) é obrigatório fora do ambiente
  local e opcional no local. Quando definido, `GET /api/v1/health/ready` exige o
  cabeçalho `x-health-token` com o valor exato, comparado em tempo constante;
  sem ele, responde `404`. `GET /api/v1/health/live` permanece público.

### Cabeçalhos de segurança

- Toda resposta inclui `X-Content-Type-Options: nosniff`,
  `X-Frame-Options: DENY`, `Referrer-Policy: no-referrer`,
  `Content-Security-Policy: default-src 'none'; frame-ancestors 'none'` e
  `Cache-Control: no-store`. Fora do ambiente local, também
  `Strict-Transport-Security: max-age=31536000; includeSubDomains`.

## Consequências

- Implantações atrás de proxy passam a identificar o cliente apenas se
  `TRUSTED_PROXIES` listar exatamente os proxies da borda; uma lista ampla demais
  permite forjar endereços.
- Rajadas da mesma chave no limitador não ficam mais limitadas pela latência
  de fsync do armazenamento; a perda de incrementos recentes em queda do banco
  é aceita.
- Novas variáveis obrigatórias: `RATE_LIMIT_SECRET` em todos os ambientes e
  `HEALTH_READY_TOKEN` fora do local. Healthchecks de orquestradores precisam
  enviar o cabeçalho.
- Remoção é reversível por novo convite; transferência de propriedade e
  desativação global de usuário continuam fora do escopo.

## Alternativas consideradas

- Manter o commit síncrono nos contadores e aumentar o `acquire_timeout` ou o
  pool: rejeitado; apenas adia a exaustão do pool sob rajada da mesma chave e
  atrasa o `503` das demais rotas.

- Apagar a membership: rejeitado por quebrar o histórico referenciado por
  cupons, convites e auditoria.
- Revogar todas as sessões do usuário ao removê-lo: rejeitado; afetaria o acesso
  a outras lojas sem necessidade, já que a autorização é avaliada por loja.
- Limite por conta de 5 por 15 minutos: rejeitado pelo bloqueio mais longo que
  terceiros poderiam impor.
- Expor readiness em porta interna separada: adiado; exigiria um segundo
  listener e decisão de topologia.
