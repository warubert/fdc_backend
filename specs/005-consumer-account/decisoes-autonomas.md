# Decisões autônomas — Conta e perfil de consumidor (Parte 2, Ciclo 4)

Decisões tomadas sem consulta ao usuário depois do clarify, com fase, contexto, opções, escolha e justificativa.

## D1 — Fase 4 (plan): contexto próprio `consumers`
- **Contexto**: onde fica a identidade do consumidor.
- **Opções**: submódulo de `identity`; submódulo de `customers`; contexto novo.
- **Escolha**: contexto novo `src/consumers`.
- **Justificativa**: arquitetura §5.1 e ADR-002/ADR-009 separam as identidades; um contexto próprio permite teste arquitetural que impede herdar permissões administrativas.

## D2 — Fase 4: primitivas de credencial em `src/credentials.rs`
- **Contexto**: Argon2id, hash de token e geração aleatória estão privados em `identity`.
- **Opções**: duplicar no `consumers`; importar `identity::application`; extrair módulo pequeno.
- **Escolha**: extrair `src/credentials.rs`; `identity` passa a usá-lo sem mudar comportamento.
- **Justificativa**: parâmetros criptográficos idênticos num só lugar; importar `identity` quebraria a separação.

## D3 — Fase 4: e-mail do registro já usado por cliente do CRM sem conta
- **Contexto**: o CRM exige e-mail único por loja; um cliente criado pelo lojista pode já ter o e-mail com que o consumidor se registra.
- **Opções**: vincular a conta ao cliente existente; recusar o registro; criar novo cliente sem o contato de e-mail.
- **Escolha**: criar novo cliente do CRM sem contato de e-mail (o e-mail de login fica na conta); resposta não revela o cliente existente.
- **Justificativa**: sem verificação de e-mail, vincular exporia dados do CRM de outra pessoa (rejeitado também no clarify); recusar enumeraria clientes do CRM e bloquearia o cadastro. Custo: o lojista pode ver dois clientes para a mesma pessoa.

## D4 — Fase 4: anonimização do cliente apaga a conta do consumidor
- **Contexto**: o ADR-009 anonimiza removendo dados pessoais; a conta guarda e-mail e hash de senha.
- **Opções**: checar status do cliente a cada requisição; desativar mantendo o e-mail; apagar a conta (sessões e tokens em cascata) na transação da anonimização.
- **Escolha**: apagar a conta pelo adapter `consumers::infrastructure::delete_account_for_customer_on_connection` chamado pela anonimização.
- **Justificativa**: não retém dado pessoal; revogação imediata; padrão de adapter entre contextos já usado (ADR-028).

## D5 — Fase 4: `PUT` administrativo de cliente continua substituindo endereços
- **Contexto**: endereços do consumidor agora vivem no CRM, cujo `PUT` recria todos os endereços com IDs novos.
- **Opções**: mudar o `PUT` para preservar IDs (contrato novo); manter semântica e documentar.
- **Escolha**: manter a substituição; campos novos opcionais no contrato admin; no máximo um `is_default` por requisição; consequência documentada no ADR-031 (IDs mudam, campos omitidos são apagados).
- **Justificativa**: menor mudança coerente, compatível com o contrato existente.

## D6 — Fase 4: telefone do perfil é o contato de telefone principal do CRM
- **Contexto**: o CRM aceita vários contatos de telefone.
- **Escolha**: o consumidor lê e grava só o telefone principal; `null` remove só ele; demais contatos ficam intactos.
- **Justificativa**: não apaga dados que o lojista cadastrou.

## D7 — Fase 4: e-mail de recuperação sem link
- **Contexto**: a URL pública da loja (slug ou domínio próprio) para a tela de redefinição não está definida.
- **Escolha**: e-mail em português só com o token e o slug da loja; link fica para a Parte 3 (P3-31).
- **Justificativa**: evitar inventar configuração de URL de vitrine; o ADR-026 usou o mesmo caminho antes de existir URL.

## D8 — Fase 4: limites de tentativa no próprio ciclo
- **Contexto**: o P2-42 revisa rate limit depois, mas o aceite do P2-18 e a resposta Q2 dependem de mitigação de enumeração.
- **Escolha**: aplicar já os limites por IP e por e-mail às quatro rotas de credencial do consumidor, com operações próprias e hash de conta que inclui o slug.
- **Justificativa**: sem isso, o `409` do registro e o login ficam sem a mitigação aprovada.

## D9 — Fase 6 (analyze): tempo comparável verificado pelo mecanismo, não por cronometragem
- **Contexto**: US1-3 e US3-2 pediam "tempo comparável", não mensurável de forma estável em teste.
- **Escolha**: o requisito passa a ser verificado pelo mecanismo (hash Argon2id executado nos dois casos no login; entrega fora do caminho da resposta na recuperação), por testes de aplicação.
- **Justificativa**: testes de cronometragem são instáveis; o mesmo critério já foi aceito no ADR-015.

## D10 — Fase 6: item LOW remanescente
- **Item**: o edge case "lojista substitui o perfil (`PUT` admin) enquanto o consumidor edita endereços" não tem teste concorrente dedicado.
- **Escolha**: aceitar; os dois caminhos travam a linha do cliente com `FOR UPDATE`, o que serializa as escritas (última vence, sem estado parcial).
- **Justificativa**: risco baixo, sem dinheiro nem estoque envolvidos; analyze encerrado em 3 rodadas (rodada 1: 7 itens 0C/1H/4M/2L; rodada 2: 2 itens 0C/0H/1M/1L; rodada 3: 0 C/H/M).


## D11 — Fase 7 (implement): e-mail de login segue também as regras do contato do CRM
- **Contexto**: o registro grava o e-mail no CRM, que recusa dois `@` e domínio começando ou terminando em ponto; o `User` administrativo aceita.
- **Opções**: regra só do admin (registro falharia depois, no CRM); regra combinada.
- **Escolha**: `ConsumerEmail` recusa o que o admin recusa, o que o CRM recusa e caracteres de controle (`422`).
- **Justificativa**: erro de entrada no lugar de falha interna.

## D12 — Fase 7: casos de uso do consumidor no Customers antes do serviço de conta
- **Contexto**: `GET /account` (US1) precisa de nome e telefone, que só o Customers entrega (T023/T027, previstas na US2).
- **Escolha**: implementar T023/T027 antes de T018; o resto da ordem foi mantido.
- **Justificativa**: evita um caso de uso provisório.

## D13 — Fase 7: endereço do lojista sem campos de entrega
- **Contexto**: o consumidor vê os endereços do CRM, inclusive os gravados pelo lojista sem destinatário, número ou bairro, ou fora do Brasil.
- **Opções**: omitir da lista; preencher com texto vazio; devolver como gravado.
- **Escolha**: devolver como gravado, com `recipient_name`, `number` e `district` anuláveis no OpenAPI; a edição pelo consumidor exige o endereço completo.
- **Justificativa**: não esconde nem inventa dados do CRM.

## D14 — Fase 7: `argon2` e `blake2` otimizados no perfil `dev`
- **Contexto**: em debug cada hash Argon2id passa de um segundo; a rajada de registros do teste de concorrência estourou o `acquire_timeout` e respondeu `503`.
- **Opções**: reduzir a concorrência do teste; mover o hash para `spawn_blocking`; otimizar os dois pacotes em `dev`, como já é feito com o SCRAM do sqlx.
- **Escolha**: `opt-level = 3` para `argon2` e `blake2` em `[profile.dev.package]`.
- **Justificativa**: não muda código, parâmetros nem dependências, e não afeta `release`.

## D15 — Fase 7: `build_app_with_consumer_notifier`
- **Contexto**: os testes HTTP de recuperação precisam capturar o token com um entregador de teste.
- **Escolha**: função pública no `bootstrap`; `build_app` a chama com o SMTP local quando configurado.
- **Justificativa**: composição explícita, sem variável de ambiente nem código de teste em produção.

## D16 — Fase 7: token de recuperação malformado responde `401`
- **Contexto**: a identidade administrativa responde `422` para formato inválido; o contrato do consumidor diz `401` para token inválido.
- **Escolha**: `401`, depois de validar a senha (`422`).
- **Justificativa**: segue o contrato aprovado e não distingue tipos de token inválido.

## D17 — Fase 7: limitador decodifica o slug
- **Contexto**: `%6C` e `l` resolvem a mesma loja, mas dariam cotas por e-mail separadas.
- **Escolha**: decodificar `%XX`, aparar e minusculizar o slug antes do hash da conta.
- **Justificativa**: fecha o contorno do limite; sem dependência nova.

## D18 — Fase 7: endereços lidos em ordem de criação
- **Contexto**: a leitura ordenava por UUID aleatório; o contrato do consumidor pede ordem de criação.
- **Escolha**: `ORDER BY created_at, id` (vale também para a leitura administrativa) e `created_at = clock_timestamp()` na inserção.
- **Justificativa**: mudança compatível; a ordem anterior não tinha significado.

## D19 — Fase 7: sessão criada só se o hash verificado ainda for o da conta
- **Contexto**: um login com a senha antiga poderia criar sessão depois que uma redefinição já revogou todas.
- **Escolha**: `INSERT … SELECT … WHERE password_hash = <verificado> FOR SHARE`; e a redefinição e o pedido travam a conta antes do token.
- **Justificativa**: mantém SC-004 sob concorrência, sem deadlock.

## D20 — Fase 7: `phone` é obrigatório no corpo do `PUT /account/profile`
- **Contexto**: `null` remove o telefone; um campo omitido por engano não deveria apagá-lo.
- **Escolha**: omitir `phone` responde `422`.
- **Justificativa**: opção conservadora para um `PUT` de substituição.
