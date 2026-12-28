# Feature Specification: Conta e perfil de consumidor (Parte 2 — Ciclo 4)

**Feature Branch**: `feat/parte-2-ciclo-4-conta-consumidor`

**Created**: 2026-12-28

**Status**: Draft

**Input**: User description: "Ciclo 4 da Parte 2 do plano (docs/backend_parte_2_loja.md): P2-16 a P2-20 — definir identidade e sessão do consumidor separadas do `User` administrativo, com ADR que explicite login, sessão, associação opcional ao CRM e proteção de dados pessoais; migrations e modelo de conta de consumidor e endereço com constraints e índices tenant-scoped, sem permissões administrativas; registro, login, logout e sessão do consumidor com hash seguro, expiração/revogação e respostas contra enumeração; atualização de perfil e endereços autorizada ao próprio cliente, preservando snapshots imutáveis de pedidos futuros; recuperação de acesso por token de uso único com porta de notificação, token que expira e não é logado, entrega externa delegada à Parte 3 sem revelar se a conta existe."

## Contexto

Os Ciclos 1 a 3 da Parte 2 ([ADR-028](../../docs/decisions/ADR-028-conteudo-e-identidade-publica-da-vitrine.md), [ADR-029](../../docs/decisions/ADR-029-midia-e-leitura-publica-da-vitrine.md), [ADR-030](../../docs/decisions/ADR-030-catalogo-publico-e-publicacao-de-produto.md)) entregaram a resolução pública da loja pelo slug (loja precisa estar aberta; loja ausente, fechada ou pendente são indistinguíveis), as rotas públicas `/api/v1/public/stores/{store_slug}/…` e o catálogo público.

A Parte 1 entregou a identidade administrativa ([ADR-002](../../docs/decisions/ADR-002-identidade-administrativa-autenticacao.md), [ADR-014](../../docs/decisions/ADR-014-sessao-renovavel-refresh-cookie.md), [ADR-012](../../docs/decisions/ADR-012-limitacao-autenticacao.md), [ADR-015](../../docs/decisions/ADR-015-endurecimento-seguranca-admin.md), [ADR-026](../../docs/decisions/ADR-026-email-de-recuperacao-com-link-em-portugues.md)): `User` global com senha Argon2id, sessões persistidas e revogáveis, refresh rotativo em cookie, limites de tentativa por IP e por conta, redefinição de senha por token de uso único guardado como hash, sem enumeração. Também entregou o CRM administrativo (`Customers`, [ADR-009](../../docs/decisions/ADR-009-clientes-administrativos.md)): perfil do cliente por tenant, com contatos e endereços, anonimização explícita e a regra de que pedidos guardam snapshots próprios.

A arquitetura (§5.1, §5.14, §5.15) e a Parte 2 estabelecem: usuário da plataforma não se confunde com usuário de uma loja; o CRM continua dono do perfil de cliente; a autenticação de consumidor é uma identidade separada, vinculável ao perfil do CRM segundo regra explícita; dados pessoais têm acesso restrito e tratamento compatível com a LGPD; o pedido guarda snapshot dos dados de entrega.

Este ciclo entrega:

1. ADR da identidade e sessão do consumidor: login, sessão, associação opcional ao CRM e proteção de dados pessoais (P2-16);
2. modelo persistido de conta de consumidor, sessão, endereço e token de recuperação, tenant-scoped e sem qualquer vínculo com papéis ou permissões administrativas (P2-17);
3. registro, login, logout e consulta da sessão do consumidor numa loja (P2-18);
4. leitura e atualização do próprio perfil e gestão dos próprios endereços (P2-19);
5. recuperação de acesso por token de uso único e porta de notificação, sem revelar se a conta existe (P2-20).

Fora de escopo: carrinho e seu vínculo à conta (Ciclo 5), checkout, pedidos e seus snapshots (Ciclo 7), envio real de e-mail fora do ambiente local e provedor de e-mail (Parte 3, P3-31), revisão final de rate limit das rotas públicas (P2-42), login social, verificação de e-mail, exclusão de conta pelo próprio consumidor, telas e frontend, pagamento.

## Clarifications

### Session 2026-12-28

- Q: Como o consumidor da loja carrega a sessão? → A: Token opaco bearer: 256 bits aleatórios, guardado só como hash, validade absoluta de 30 dias, revogável no logout, enviado em `Authorization: Bearer`. O frontend da loja guarda o token como quiser (por exemplo, cookie HttpOnly do próprio servidor); a API não emite cookie nem exige CSRF.
- Q: No registro, o que responder quando o e-mail já tem conta naquela loja? → A: `409 email_already_registered`. A enumeração no registro é aceita e mitigada por limite por IP e por e-mail; login e recuperação continuam sem enumeração. Registrado no ADR.
- Q: Como a conta do consumidor se associa ao perfil de cliente do CRM? → A: O registro cria um cliente no CRM (Customers) pela porta do Customers, na mesma transação, e a conta guarda a referência a ele.
- Q: Como entregar o token de recuperação neste ciclo? → A: Porta de notificação do consumidor com adapter SMTP pelo MailCatcher só em `APP_ENV=local`; fora do local o entregador é indisponível e o pedido responde `503` genérico, sem revelar a conta. E-mail em português com o token.
- Q: Quem é dono do nome, telefone e endereços do consumidor? → A: O CRM é dono de tudo: nome, telefone e endereços ficam no perfil do cliente no CRM e são lidos e gravados pela porta do Customers. O endereço do CRM ganha destinatário, número, bairro e marca de padrão, o que altera o contrato administrativo de clientes e o ADR-009. A conta do consumidor guarda só credenciais, loja e a referência ao cliente.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Consumidor cria conta e entra na loja (Priority: P1)

Um visitante da loja pública cria uma conta com e-mail e senha naquela loja, entra com essas credenciais, consulta quem está autenticado e sai. A conta vale só para a loja em que foi criada e nunca dá acesso ao painel administrativo.

**Why this priority**: sem conta e sessão não há perfil, endereço nem recuperação; é o núcleo do gate do ciclo ("login de consumidor funciona isolado do painel").

**Independent Test**: numa loja aberta, registrar uma conta, fazer login, consultar a sessão, fazer logout e confirmar que a credencial deixa de valer; confirmar que a credencial do consumidor é recusada nas rotas administrativas e em outra loja.

**Acceptance Scenarios**:

1. **Given** uma loja aberta e um e-mail sem conta nela, **When** o visitante se registra com nome, e-mail e senha válidos, **Then** a conta é criada naquela loja com a senha guardada apenas como hash seguro, um cliente é criado no CRM da loja com o nome e o e-mail e vinculado à conta na mesma transação, e o visitante recebe uma sessão autenticada (`201`).
1a. **Given** um e-mail que já tem conta naquela loja (sem diferenciar maiúsculas), **When** o visitante tenta se registrar, **Then** a resposta é `409 email_already_registered`, nada é criado e o limite de tentativas por IP e por e-mail se aplica.
2. **Given** uma conta existente, **When** o consumidor faz login com e-mail (sem diferenciar maiúsculas) e senha corretos, **Then** recebe uma credencial de sessão com instante de expiração explícito.
3. **Given** e-mail inexistente ou senha errada, **When** o consumidor tenta entrar, **Then** a resposta é a mesma nos dois casos (mesmo status e mesmo corpo), sem revelar se a conta existe; o tempo fica comparável porque a verificação de hash Argon2id é executada nos dois casos (verificado por teste de aplicação, sem teste de cronometragem).
4. **Given** uma sessão ativa, **When** o consumidor faz logout, **Then** a sessão é revogada imediatamente e a credencial passa a ser recusada.
5. **Given** uma sessão expirada ou revogada, **When** é usada, **Then** a resposta é `401` sem detalhes.
6. **Given** uma credencial de consumidor válida, **When** é apresentada a qualquer rota administrativa, **Then** é recusada como não autenticada; **and** uma credencial administrativa é recusada nas rotas de conta do consumidor.
7. **Given** uma conta criada na loja A, **When** a credencial ou o e-mail/senha são usados na loja B, **Then** a sessão é recusada e o login falha como credencial inválida; o mesmo e-mail pode ter uma conta independente na loja B.
8. **Given** uma loja inexistente, fechada ou com domínio pendente, **When** qualquer rota de conta é chamada, **Then** a resposta é o mesmo `404` indistinguível das demais rotas públicas.

---

### User Story 2 - Consumidor mantém perfil e endereços (Priority: P2)

O consumidor autenticado consulta e corrige seus dados de perfil e cadastra, edita, remove e escolhe o endereço padrão que usará em compras futuras. Esses dados pertencem ao perfil do cliente no CRM da loja; o lojista os vê e corrige pelas APIs administrativas de clientes.

**Why this priority**: o perfil e os endereços alimentam checkout e frete dos ciclos seguintes, mas dependem da sessão (US1).

**Independent Test**: com uma sessão, ler o perfil, alterar nome e telefone, criar dois endereços, marcar um como padrão, editar e remover; com a sessão de outro consumidor, tentar ler/alterar esses endereços e receber `404`.

**Acceptance Scenarios**:

1. **Given** uma sessão ativa, **When** o consumidor lê o perfil, **Then** recebe apenas seus próprios dados (nome, e-mail, telefone opcional) e nada de outra conta, da loja ou administrativo.
2. **Given** uma sessão ativa, **When** o consumidor atualiza nome e telefone com valores válidos, **Then** os dados são gravados no perfil do cliente no CRM vinculado à conta e aparecem na leitura administrativa do cliente; valores inválidos ou acima dos limites são recusados com `422` e nada muda.
3. **Given** uma sessão ativa, **When** o consumidor cria um endereço válido, **Then** ele é gravado no perfil do CRM vinculado à conta, na loja da sessão; o primeiro endereço passa a ser o padrão.
4. **Given** dois endereços, **When** o consumidor marca outro como padrão, **Then** existe exatamente um padrão por perfil, mesmo com requisições concorrentes.
5. **Given** um endereço de outro consumidor (da mesma loja ou de outra), **When** o consumidor tenta lê-lo, alterá-lo ou removê-lo pelo ID, **Then** a resposta é `404`, sem revelar que existe.
6. **Given** o limite de endereços por conta atingido, **When** o consumidor tenta criar outro, **Then** a operação é recusada com erro específico.
7. **Given** o endereço padrão removido, **When** restam outros endereços, **Then** nenhum é promovido automaticamente e o perfil fica sem padrão até o consumidor escolher (comportamento documentado).
8. **Given** o cliente vinculado à conta foi anonimizado pelo lojista, **When** o consumidor usa a sessão ou tenta entrar, **Then** a conta, suas sessões e tokens já foram apagados na mesma transação da anonimização: a sessão responde `401`, o login falha como credencial inválida e o e-mail fica livre para novo registro.
9. **Given** pedidos futuros (Ciclo 7), **When** perfil ou endereço mudam, **Then** os pedidos já criados não mudam: o modelo da conta não oferece referência que o pedido precise seguir e o ADR registra que o pedido copia os dados no checkout.

---

### User Story 3 - Consumidor recupera o acesso (Priority: P3)

O consumidor que esqueceu a senha pede a recuperação informando o e-mail; se a conta existir na loja, um token de uso único com validade curta é gerado e entregue por uma porta de notificação. Com o token, ele define nova senha, e as sessões anteriores são encerradas.

**Why this priority**: necessária ao fluxo completo de conta, mas a entrega externa só chega na Parte 3; o núcleo (token, expiração, uso único, sem enumeração) é testável com um entregador de teste.

**Independent Test**: pedir recuperação para e-mail existente e inexistente e comparar as respostas (iguais); com o token capturado pelo entregador de teste, redefinir a senha, confirmar que as sessões antigas foram revogadas, que o token não serve de novo e que um token expirado é recusado.

**Acceptance Scenarios**:

1. **Given** uma conta existente na loja, **When** o pedido de recuperação é feito, **Then** um token aleatório é gerado, guardado apenas como hash com validade limitada, entregue à porta de notificação fora do caminho da resposta, e a resposta é genérica.
2. **Given** um e-mail sem conta na loja, **When** o pedido de recuperação é feito, **Then** a resposta é idêntica à do caso de conta existente (status e corpo), e a entrega nunca ocorre no caminho da resposta.
3. **Given** um token válido, **When** o consumidor envia o token e uma nova senha válida, **Then** a senha é trocada, o token é consumido e todas as sessões da conta são revogadas.
4. **Given** um token já usado, expirado, de outra loja ou inexistente, **When** é apresentado, **Then** a redefinição é recusada com a mesma resposta genérica de token inválido.
5. **Given** um novo pedido de recuperação, **When** já havia token pendente, **Then** o anterior deixa de valer.
6. **Given** qualquer etapa da recuperação, **When** há logs, erros ou respostas, **Then** o token, o hash e a senha nunca aparecem neles.
7. **Given** a entrega de notificação indisponível ou com falha, **When** o pedido é feito, **Then** a resposta não revela se a conta existe e o token não entregue não permanece válido.

---

### Edge Cases

- Registro com e-mail já existente na mesma loja (inclusive com maiúsculas diferentes).
- Duas requisições de registro simultâneas com o mesmo e-mail na mesma loja: no máximo uma conta é criada.
- Senha fora dos limites (curta demais ou longa demais) no registro e na redefinição.
- Corpo acima do limite em rotas que leem o e-mail para limitar tentativas.
- Rajada de tentativas de login, registro ou recuperação por IP ou por conta: limite e `429` com `Retry-After`.
- Loja fechada depois de sessões emitidas: as rotas de conta respondem `404` enquanto a loja estiver fechada.
- Sessão de consumidor usada com o slug de outra loja.
- Remoção do tenant: contas, sessões, endereços e tokens da loja são removidos junto (cascata já usada pelas tabelas tenant-scoped).
- Endereço com CEP mal formatado, UF inexistente ou campos vazios.
- Atualização concorrente do endereço padrão.
- Logout com credencial já revogada ou ausente.
- Registro com e-mail que já existe como contato de um cliente criado pelo lojista no CRM (sem conta de consumidor): a conta não assume esse cliente por e-mail não verificado; um novo cliente do CRM é criado sem contato de e-mail, a resposta não revela o cliente existente e a regra é registrada no ADR.
- Lojista substitui o perfil do cliente (`PUT` administrativo) enquanto o consumidor edita endereços: a última escrita vence dentro de transações atômicas, sem estado parcial.
- Lojista anonimiza o cliente vinculado a uma conta.

## Requirements *(mandatory)*

### Functional Requirements

**Identidade e ADR (P2-16)**

- **FR-001**: O sistema MUST manter a conta de consumidor como identidade própria, separada de `User`, `Membership`, papéis e permissões administrativas; nenhuma conta de consumidor pode receber ou herdar permissão administrativa e nenhuma credencial de uma identidade é aceita pela outra.
- **FR-002**: A conta de consumidor MUST pertencer a exatamente uma loja (tenant); o e-mail é único por loja sem diferenciar maiúsculas e o mesmo e-mail pode ter contas independentes em lojas diferentes.
- **FR-003**: A loja MUST ser resolvida pelo slug público pelo mesmo resolvedor das demais rotas públicas (loja aberta; ausente, fechada ou pendente indistinguíveis); nenhuma rota aceita ID de tenant.
- **FR-004**: Um ADR MUST registrar o modelo de login, a sessão (token opaco bearer de 30 dias, guardado como hash, revogação), a regra de associação ao CRM (cliente criado no registro; sem vínculo por e-mail não verificado; efeito da anonimização), os dados pessoais coletados, sua minimização, retenção e o que nunca é logado ou devolvido, e a alteração do ADR-009.

**Modelo persistido (P2-17)**

- **FR-005**: O modelo MUST persistir conta (credenciais, loja e referência obrigatória ao cliente do CRM), sessão e token de recuperação com `tenant_id` obrigatório, chaves compostas por tenant que impedem referência cruzada entre lojas e índices iniciados por `tenant_id` nas consultas por loja.
- **FR-006**: O modelo MUST NOT ter qualquer coluna, tabela de junção ou chave estrangeira que ligue conta de consumidor a papéis, permissões, memberships ou sessões administrativas.

**Registro, login, logout e sessão (P2-18)**

- **FR-007**: O registro MUST exigir nome, e-mail e senha, validar formato e limites, guardar a senha apenas como hash Argon2id e criar, numa única transação, o cliente no CRM (pela porta do Customers) e a conta vinculada a ele na loja resolvida; e-mail já registrado responde `409 email_already_registered` sem criar nada.
- **FR-008**: O login MUST validar as credenciais contra a conta da loja resolvida, executar verificação de hash também quando a conta não existe (tempo comparável) e responder de forma idêntica para e-mail inexistente e senha errada.
- **FR-009**: A sessão MUST ser um token opaco bearer de 256 bits, guardado apenas como hash, com validade absoluta de 30 dias sem renovação, ser persistida e verificada a cada requisição autenticada (revogação imediata) e estar vinculada à conta e à loja; uma sessão apresentada com o slug de outra loja é recusada.
- **FR-010**: O logout MUST revogar a sessão corrente imediatamente.
- **FR-011**: Uma rota MUST permitir ao consumidor autenticado consultar a própria sessão/conta (ID da conta, nome, e-mail, expiração da sessão).
- **FR-012**: Login, registro e pedido de recuperação MUST ter limite de tentativas por IP e por e-mail normalizado com o mesmo armazenamento e comportamento de `429`/`Retry-After` da identidade administrativa, em operações próprias do consumidor; a confirmação da recuperação MUST ter limite por IP.
- **FR-013**: Credenciais, senhas, hashes e tokens MUST NOT aparecer em logs, mensagens de erro ou respostas, exceto a emissão da própria credencial de sessão.

**Perfil e endereços (P2-19)**

- **FR-014**: O consumidor autenticado MUST poder ler e atualizar apenas o próprio perfil (nome e telefone opcional), gravado no cliente do CRM vinculado à conta pela porta do Customers; o e-mail não é alterado neste ciclo.
- **FR-015**: O consumidor autenticado MUST poder listar, criar, ler, atualizar e remover apenas os endereços do cliente do CRM vinculado à conta, e marcar um como padrão; existe no máximo um padrão por cliente, garantido pelo banco.
- **FR-016**: Endereço gravado pelo consumidor MUST conter rótulo, nome do destinatário, CEP (8 dígitos), logradouro, número, complemento opcional, bairro, cidade e UF brasileira válida, com país Brasil. O endereço do CRM MUST ganhar destinatário, número, bairro e marca de padrão, opcionais para endereços gravados pelo lojista para não quebrar o contrato administrativo existente, e o contrato administrativo de clientes (OpenAPI e ADR-009) MUST ser atualizado.
- **FR-017**: O consumidor MUST poder manter no máximo 10 endereços; o 11º é recusado com erro específico.
- **FR-018**: Recurso de outra conta ou outra loja MUST responder `404` indistinguível de inexistente; ID de endereço que não é UUID também responde `404`.
- **FR-019**: O ADR MUST registrar que pedidos futuros copiam nome, contato e endereço no checkout e não referenciam dados mutáveis da conta para exibição histórica.

**Recuperação de acesso (P2-20)**

- **FR-020**: O pedido de recuperação MUST gerar, quando a conta existir na loja, um token aleatório de pelo menos 256 bits, guardado apenas como hash, com validade de uma hora e uso único; um novo pedido invalida os tokens pendentes da conta.
- **FR-021**: A resposta do pedido de recuperação MUST ser idêntica para conta existente e inexistente, e a entrega MUST ocorrer fora do caminho da resposta, por uma porta de notificação do consumidor.
- **FR-022**: Falha na entrega MUST invalidar o token não entregue e ser registrada sem e-mail nem token.
- **FR-023**: A confirmação MUST trocar a senha, consumir o token e revogar todas as sessões da conta atomicamente; token inválido, usado, expirado ou de outra loja recebe a mesma resposta genérica.
- **FR-024**: A entrega externa real (provedor de e-mail, templates finais, retry) MUST permanecer fora deste ciclo e documentada como dependência da Parte 3.

**Contrato**

- **FR-025**: As rotas MUST ficar sob `/api/v1/public/stores/{store_slug}/…`, documentadas em OpenAPI pública com status, erros e exemplos, e respostas com `Cache-Control: no-store`.
- **FR-026**: A porta de notificação do consumidor MUST ter adapter SMTP pelo MailCatcher apenas em `APP_ENV=local`; fora dele, sem entregador, o pedido de recuperação responde `503` genérico, igual para conta existente e inexistente. O e-mail é em português e traz o token.
- **FR-027**: A leitura administrativa do cliente MUST mostrar nome, telefone e endereços gravados pelo consumidor, e a conta de consumidor MUST NOT ser exposta pelas APIs administrativas neste ciclo além do que o CRM já mostra.

### Key Entities *(include if feature involves data)*

- **Conta de consumidor**: identidade de um comprador numa loja; e-mail normalizado único por loja, hash da senha, instantes de criação e atualização e referência obrigatória ao cliente do CRM criado no registro. Não guarda nome, telefone nem endereços.
- **Cliente do CRM (existente, Customers)**: dono do nome, telefone (contato) e endereços do consumidor; ganha nos endereços destinatário, número, bairro e marca de padrão.
- **Sessão de consumidor**: credencial persistida de uma conta numa loja, com validade absoluta, revogação e instante de criação; nunca associada a memberships ou permissões.
- **Endereço do consumidor**: endereço do cliente do CRM gravado pelo consumidor, brasileiro e completo para entrega; no máximo um padrão por cliente.
- **Token de recuperação do consumidor**: hash de token de uso único com expiração, vinculado a uma conta e loja.
- **Porta de notificação do consumidor**: contrato de entrega de mensagens de conta (recuperação), sem provedor externo neste ciclo.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: 100% dos testes da matriz de isolamento do ciclo passam: credencial de consumidor recusada em todas as rotas administrativas testadas, credencial administrativa recusada nas rotas de conta, sessão e recursos de uma loja/conta inacessíveis por outra.
- **SC-002**: Para login e pedido de recuperação, as respostas para conta existente e inexistente são idênticas em status e corpo em 100% dos casos testados.
- **SC-003**: Um token de recuperação é aceito no máximo uma vez e nunca depois de uma hora; nenhum log capturado nos testes contém token, hash ou senha.
- **SC-004**: Após logout ou redefinição de senha, 100% das credenciais revogadas são recusadas na requisição seguinte.
- **SC-005**: Um consumidor consegue registrar-se, entrar, cadastrar um endereço padrão e sair em até 5 chamadas de API.
- **SC-006**: Requisições concorrentes de registro com o mesmo e-mail criam no máximo uma conta, e marcações concorrentes de padrão deixam exatamente um endereço padrão.

## Assumptions

- A conta é por loja (tenant), não global: o produto é SaaS multi-loja e cada loja é uma marca independente para o consumidor.
- Política de senha igual à administrativa (12 a 1024 bytes, Argon2id).
- Verificação de e-mail no registro fica fora deste ciclo, porque não há provedor de e-mail fora do ambiente local até a Parte 3; a consequência (contas com e-mail não verificado) é registrada no ADR.
- O limite de tentativas usa os valores já configurados para a identidade administrativa (por IP configurável, 10 por minuto por conta); a revisão de abuso de todas as rotas públicas continua no P2-42.
- O telefone é texto livre de até 50 caracteres (limite do contato do CRM), sem validação de formato além do tamanho e caracteres de controle.
- Exclusão de conta pelo consumidor e anonimização ficam para decisão futura; o ADR registra a lacuna e que a remoção do tenant remove os dados da loja.
- Endereço é só brasileiro (país BR), alinhado à operação inicial e ao frete do Ciclo 6.
