# ADR-031: Identidade, sessão e conta do consumidor

## Status

Accepted em 28/12/2026 (Parte 2, Ciclo 4; P2-16 a P2-20). Altera o
[ADR-009](ADR-009-clientes-administrativos.md) e acrescenta operações aos limites
do [ADR-012](ADR-012-limitacao-autenticacao.md) e do
[ADR-015](ADR-015-endurecimento-seguranca-admin.md).

A revisão de abuso, pendente aqui, está no [ADR-036](ADR-036-protecao-da-loja-publica-e-saida-da-parte-2.md), que também apaga sessões e
tokens vencidos.

## Contexto

A vitrine pública (ADR-028 a ADR-030) resolve a loja pelo slug. Os ciclos de
carrinho e pedido precisam que o comprador tenha uma conta, perfil e endereços.
A arquitetura (§5.1, §5.14) exige que usuário da plataforma não se confunda com
usuário de loja e que o CRM continue dono do perfil. Não há provedor de e-mail
fora do ambiente local até a Parte 3.

## Decisões

### Contexto e identidade

- Um contexto próprio, `consumers`, é dono de conta, sessão e token de
  recuperação (migration `0040`). Não importa `identity::application`, papéis
  nem permissões e não lê tabelas de outros contextos; nenhuma tabela dele tem
  ligação com `users`, `memberships` ou `auth_sessions`.
- A conta é por loja: e-mail único por `(tenant_id, lower(email))`, o mesmo
  e-mail pode ter contas independentes em outras lojas e o tenant vem só do slug.
- Senha com Argon2id e a mesma política da identidade administrativa (12 a 1024
  bytes). Hash, verificação, geração de token e SHA-256 ficam em
  `src/credentials.rs`, usado pelas duas identidades. O Argon2 roda fora de
  transações.

### Sessão

- Token opaco bearer de 256 bits em `Authorization: Bearer`, guardado só como
  SHA-256, com validade absoluta de 30 dias, sem renovação, verificado a cada
  requisição e revogável. A API não emite cookie nem exige CSRF, o que funciona
  também para lojas com domínio próprio (cross-site com a API).
- A sessão só vale na loja em que foi emitida. A loja é resolvida antes da
  autenticação: loja fechada responde `404` mesmo com token válido.
- O JWT administrativo e o token do consumidor não são aceitos um no lugar do
  outro.
- A sessão só é criada se o hash verificado ainda for o da conta, para que um
  login concorrente com uma redefinição não sobreviva a ela.

### Registro e CRM

- O registro cria, numa transação, um cliente no CRM (adapter do Customers), a
  conta vinculada por FK composta e a primeira sessão.
- A conta **nunca** assume um cliente existente por e-mail não verificado. Se o
  e-mail já é contato de outro cliente da loja, o novo cliente fica sem esse
  contato e a resposta não revela o existente. O lojista pode ver dois registros
  para a mesma pessoa.
- E-mail já registrado responde `409 email_already_registered`. Essa enumeração
  é aceita (não há verificação de e-mail) e mitigada pelos limites de tentativa.
  Login e recuperação não enumeram: mesma resposta, verificação Argon2id também
  para conta inexistente e entrega fora do caminho da resposta.

### Perfil e endereços

- Nome, telefone e endereços pertencem ao CRM. A conta guarda só e-mail, hash e
  a referência ao cliente. O `consumers` usa casos de uso do Customers, sempre
  com o `customer_id` da sessão.
- O telefone do perfil é o contato de telefone principal; `null` remove só ele.
- O endereço do CRM ganha destinatário, número, bairro e marca de padrão (um
  por cliente, garantido por índice único parcial). O endereço gravado pelo
  consumidor exige todos eles, CEP de 8 dígitos, UF válida e país `BR`; no
  máximo 10; o primeiro vira padrão; remover o padrão não promove outro.
- As escritas do perfil travam a linha do cliente (`FOR UPDATE`).
- Os endereços gravados pelo lojista continuam com os campos novos opcionais. O
  `PUT` administrativo continua substituindo o perfil: os IDs dos endereços
  mudam e campos omitidos são apagados.

### Recuperação de acesso

- Token de uso único de 256 bits, guardado como hash, com validade de uma hora;
  um novo pedido invalida o anterior; falha de entrega remove o token.
- A confirmação troca a senha, consome o token e revoga todas as sessões da
  conta na mesma transação. Token inválido, usado, expirado ou de outra loja
  responde `401`.
- Porta `ConsumerAccountNotifier`; o adapter SMTP (MailCatcher) existe só em
  `APP_ENV=local`. Sem entregador o pedido responde `503`, igual para qualquer
  e-mail. A mensagem é em português e traz o token, sem link.

### Limites de tentativa

Registro, login, pedido e confirmação de recuperação têm limite por IP
(`consumer_register`, `consumer_login`, `consumer_password_reset`,
`consumer_password_reset_confirm`); os três primeiros também têm 10 por minuto
por e-mail e loja (operações `*_account`), com corpo de até 16 KiB.

### Dados pessoais (LGPD)

- Coletados: e-mail, nome, telefone opcional e endereços de entrega. Nada de
  CPF, data de nascimento, preferências ou consentimentos.
- Retenção até a anonimização pelo lojista ou a remoção do tenant. A
  anonimização apaga, na mesma transação, a conta, as sessões e os tokens, e
  libera o e-mail.
- Nunca vão para logs, erros ou respostas: senha, hash, token de recuperação,
  cabeçalho de autorização e o token de sessão (exceto na emissão). As respostas
  não expõem IDs de cliente nem de tenant e usam `Cache-Control: no-store`.

### Pedidos futuros

O pedido (Ciclo 7) copia nome, contato e endereço no checkout. Não referencia a
conta nem o perfil para exibir histórico: correção ou anonimização não reescreve
pedidos.

## Consequências e lacunas

- Contas com e-mail não verificado; verificação fica para quando houver provedor.
- O consumidor não exclui a própria conta nem troca o e-mail.
- E-mail de recuperação sem link e sem envio fora do local; provedor, templates
  e retry são da Parte 3 (P3-31).
- Sessões e tokens expirados não são removidos periodicamente.
- A revisão de abuso de todas as rotas públicas continua no P2-42.
- **Altura do cliente (requisito novo, pendente da P2-31):** na compra, o cliente
  informa a altura, que poderia ficar salva no perfil para sugerir o valor nas
  próximas compras. Este ciclo não coleta altura. O ADR da P2-31 decide: se a
  altura é de quem compra ou de quem vai usar (presente), e portanto se fica no
  pedido/item como snapshot e o perfil só sugere; se vale para todo produto ou
  só para os marcados como "exige altura"; unidade, faixa e obrigatoriedade
  (por exemplo, centímetros inteiros); se o lojista vê e edita no CRM. Por ser
  dado pessoal novo, exige finalidade e minimização registradas (ADR-009).

## Alternativas consideradas

- Reutilizar `users`: rejeitado (ADR-002, ADR-009).
- JWT com refresh em cookie: rejeitado por exigir same-site.
- Vincular a conta a um cliente existente pelo e-mail: rejeitado por expor dados
  de outra pessoa sem verificação.
- Desativar a conta na anonimização mantendo o e-mail: rejeitado por reter dado
  pessoal.
