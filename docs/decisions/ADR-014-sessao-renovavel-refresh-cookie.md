# ADR-014: Sessão administrativa renovável com refresh token em cookie HttpOnly

## Status

Accepted. Altera o ADR-002 nos pontos de validade do JWT, renovação, cookie e CSRF.

## Contexto

O ADR-002 emitiu um JWT bearer de 30 dias sem renovação, e o frontend Admin guarda
esse token somente em memória. Assim, recarregar a página ou abrir uma nova aba exige
novo login. Guardar o bearer em `localStorage`/`sessionStorage` o exporia a qualquer
script injetado na página (XSS), e o ADR-002 adiou expressamente o par
"JWT curto + refresh token rotacionável". O Ciclo 13 da Parte 1 implementa essa
alternativa para permitir sessão contínua sem expor credenciais de longa duração ao
JavaScript do navegador.

O ADR-013 pertence ao frontend (estado com Redux), por isso este registro usa o número
seguinte.

## Decisão

- **Dois artefatos por sessão.** O login cria a sessão em `auth_sessions` (validade
  absoluta de 30 dias a partir do login, como antes) e devolve:
  - no corpo, o JWT bearer de acesso (`access_token`, `expires_at`), válido por
    **15 minutos** e nunca além da validade da sessão. O contrato do corpo não muda;
  - no cabeçalho `Set-Cookie`, o refresh token opaco (32 bytes aleatórios em
    hexadecimal), que nunca aparece em corpo de resposta.
- **Cookie.** `fdc_admin_refresh=<token>; HttpOnly; SameSite=Strict; Path=/api/v1/auth;
  Max-Age=<segundos restantes da sessão>`, com `Secure` fora de `APP_ENV=local`. O
  caminho restringe o envio às rotas de autenticação, e o cookie não serve como
  credencial das rotas de negócio, que continuam exigindo bearer.
- **Renovação.** `POST /api/v1/auth/refresh` troca o refresh token por outro e emite um
  novo JWT de acesso para a **mesma sessão** (`jti`), preservando a loja ativa. A
  renovação não estende a validade absoluta da sessão.
- **Rotação com detecção de reuso.** Cada refresh token é de uso único e persistido
  somente como hash SHA-256 em `auth_refresh_tokens`. A troca é atômica (transação com
  `FOR UPDATE` no token e na sessão). Apresentar um token já substituído indica vazamento
  ou corrida: a sessão inteira é revogada e o cookie é limpo. Renovações concorrentes do
  mesmo token são serializadas, e a segunda é tratada como reuso. O cliente deve, portanto,
  renovar de forma serializada (single-flight) **entre todas as abas** do navegador, pois
  elas compartilham o mesmo cookie (por exemplo, com a Web Locks API
  `navigator.locks.request`).
- **Login atômico.** A sessão e seu primeiro refresh token são gravados na mesma
  transação: um login nunca deixa sessão sem token renovável.
- **CSRF.** Toda requisição que usa o cookie (refresh e logout por cookie) exige o
  cabeçalho `Origin` igual a uma das origens exatas de `CORS_ALLOWED_ORIGINS`. Origem
  ausente ou diferente retorna `403`. `SameSite=Strict` é a segunda barreira. Rotas
  autenticadas por bearer continuam fora do alcance de CSRF.
- **CORS.** As respostas passam a incluir `Access-Control-Allow-Credentials: true`
  para as origens exatas configuradas (não há wildcard). O navegador só grava e envia o
  cookie em chamadas com `credentials: 'include'`.
- **Logout.** `POST /api/v1/auth/logout` revoga a sessão pelo bearer ou, sem bearer
  válido, pelo cookie com `Origin` autorizada, e sempre limpa o cookie. Sem nenhum dos dois
  retorna `401`. Revogar a sessão invalida o JWT e o refresh token, assim como a
  redefinição de senha, que já revoga todas as sessões do usuário.
- **Topologia.** Frontend e API precisam ser *same-site* (mesmo domínio registrável e
  mesmo esquema) para o cookie `SameSite=Strict` ser enviado em `fetch` entre origens. No
  ambiente local, use `http://localhost:<porta>` nos dois lados; `localhost` e
  `127.0.0.1` são sites diferentes. Em staging e produção, use subdomínios do mesmo
  domínio sob HTTPS (por exemplo, `admin.exemplo.com` e `api.exemplo.com`).
- **Limitação.** A renovação não entra nos limites do ADR-012: o token tem 256 bits
  aleatórios e o cliente renova a cada poucos minutos e a cada recarga. A política deve
  ser reavaliada com a de borda antes da exposição pública.

## Consequências

- Recarregar a página ou abrir uma nova aba restaura a sessão sem nova senha enquanto a
  sessão de 30 dias estiver ativa. O JWT de acesso continua somente em memória no
  frontend.
- Um script injetado não consegue ler o refresh token (HttpOnly). Enquanto a página está
  aberta, porém, ele ainda pode agir com a sessão: a proteção contra XSS continua
  dependendo de não executar conteúdo não confiável.
- Duas abas que renovam exatamente ao mesmo tempo (por exemplo, ao restaurar várias abas
  na abertura do navegador) disparam a detecção de reuso e encerram a sessão. Por isso o
  frontend coordena as renovações entre abas com um lock do navegador, renova antes da
  expiração e, ao receber `401` do refresh, refaz o login. Uma janela de tolerância no
  backend só será considerada se o problema aparecer apesar dessa coordenação.
- Cada request autenticada continua consultando a sessão no banco; a revogação segue
  imediata.
- A tabela `auth_refresh_tokens` mantém os tokens substituídos até a sessão ser
  removida, para detectar reuso. Um expurgo de sessões expiradas pode ser feito por
  operação futura, sem mudar o contrato.
- O contrato do corpo de login não muda, mas `expires_at` passa a indicar a expiração do
  JWT de 15 minutos, não a da sessão. Clientes que não renovam precisam fazer novo login
  a cada 15 minutos.

## Alternativas consideradas

- Bearer em `localStorage`/`sessionStorage`: rejeitado; exporia a credencial a XSS e
  contraria a regra do frontend de credenciais somente em memória.
- Sessão inteira em cookie HttpOnly (sem bearer): rejeitado; tornaria todas as rotas
  sujeitas a CSRF e mudaria a autenticação de todos os contratos já publicados.
- Refresh token no corpo da resposta: rejeitado; o frontend teria de persisti-lo em
  armazenamento acessível a scripts.
- Proxy no servidor Next.js para tornar a API *same-origin*: adiado; a API veria o IP
  do proxy, o que invalidaria a limitação por IP do ADR-012 sem uma decisão sobre
  proxies confiáveis.
- Rotação sem detecção de reuso: rejeitada; perderia o sinal de vazamento do token.
