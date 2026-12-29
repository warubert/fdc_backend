# ADR-020: Limite de autenticação por IP configurável em ambiente local

## Status

Accepted. Altera o [ADR-012](ADR-012-limitacao-autenticacao.md) apenas no valor
do limite por endereço IP; identificação do cliente, limite por conta, segredo
do hash e armazenamento seguem o ADR-012 e o
[ADR-015](ADR-015-endurecimento-seguranca-admin.md).

Ampliado pelo [ADR-036](ADR-036-protecao-da-loja-publica-e-saida-da-parte-2.md): a mesma
regra vale para as cotas gerais de leitura e escrita da loja.

## Contexto

O ADR-012 fixa 30 requisições por minuto por endereço IP em cada operação
pública de credencial. As suítes de integração (`cargo test` e os testes
opt-in da CI) rodam vários fluxos em paralelo contra a mesma base, quase todos
a partir de `127.0.0.1`. Como o contador vive no PostgreSQL e é compartilhado
entre binários de teste, a soma de logins de fluxos independentes estoura o
limite e produz `429` intermitentes, dependentes da ordem e da velocidade de
execução (observado no PR do Ciclo 17 em `team_management` e localmente em
`inventory_api`). O mesmo ocorre no uso manual local com scripts.

Desligar o limitador em `APP_ENV=local` foi descartado: a CI roda como `local`
e deixaria de exercitar o middleware de produção, e um `APP_ENV=local`
configurado por engano removeria a proteção contra força bruta sem aviso.

## Decisão

- A variável opcional `AUTH_RATE_LIMIT_PER_MINUTE` define o limite por
  endereço IP de cada operação limitada pelo ADR-012. Ausente ou vazia, vale
  `30`.
- O valor deve ser um inteiro entre `1` e `100000`. Fora disso, a aplicação
  não inicia.
- Fora de `APP_ENV=local` (staging e produção), valores acima de `30` são
  recusados na inicialização; o limite só pode ser mantido ou reduzido.
- O limite por conta (10 por minuto por e-mail normalizado, ADR-015) não muda
  e não é configurável.
- `.env.example` e a CI usam `1000`. Os testes do limitador
  (`tests/integration/rate_limit_api.rs`) fixam explicitamente o padrão de 30,
  independentemente do ambiente, e um teste cobre um limite configurado.
- Testes HTTP continuam preferindo um `x-forwarded-for` exclusivo por fixture
  (com loopback como proxy confiável), para não depender do valor configurado.

## Consequências

- O limitador continua ativo em todos os ambientes; os testes de integração
  passam pelo mesmo middleware usado em produção.
- Em `local`, a proteção contra força bruta por IP fica mais fraca quando o
  valor é aumentado. Isso é aceitável porque a aplicação local escuta em
  `127.0.0.1` (ADR-012) e não deve ser exposta.
- Uma configuração de staging ou produção copiada de `.env.example` falha na
  inicialização em vez de subir com o limite afrouxado, assim como ocorre com
  os segredos de exemplo (ADR-015).
