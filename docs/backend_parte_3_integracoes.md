# Backend — Parte 3: Pagamentos e Integrações Externas

> **Objetivo:** conectar o fluxo das Partes 1 e 2 a gateways e serviços externos necessários, mantendo domínio e casos de uso independentes dos provedores.
> **Ritmo:** sessões de 30–60 minutos, com divisão de tarefas que excedam o limite.
> **Estimativa:** 40 sessões (8 ciclos de 5).
> **Pré-requisitos:** gates das Partes 1 e 2 aprovados; pedidos podem ser criados e consultados sem pagamento.

## Resultado e fronteira

Ao final, o tenant poderá conectar sua própria conta Mercado Pago pelo mecanismo oficial aprovado, cobrar pedidos, consultar estado e tratar estornos suportados. Webhooks autenticados, persistidos e idempotentes serão a fonte de atualização financeira. Integrações de e-mail para recuperação de acesso/notificações podem ser adicionadas por adaptador. Um adaptador de transportadora só será incluído se a decisão de produto e o provedor forem confirmados.

A Parte 3 não inclui Platform Payments, cobrança de assinatura SaaS, split/comissão da plataforma, frontends ou implantação de infraestrutura cloud. OAuth, contas conectadas e split são capacidades diferentes: não presumir sua disponibilidade. Não solicitar API key ao lojista como substituto silencioso para OAuth. Credenciais da conta do tenant são isoladas e nunca compartilhadas com credenciais da plataforma.

## Critérios de saída

- Portas e estados internos de pagamento são agnósticos; implementação inicial somente do Mercado Pago autorizado.
- OAuth/callback/state, armazenamento/rotação de credenciais e desconexão são seguros e testados.
- Criar/cancelar/estornar pagamento é idempotente, associado à conta correta e recuperável em falha.
- Webhooks são autenticados conforme contrato vigente do provedor, persistidos antes do processamento e toleram duplicidade/atraso/reordenação.
- Estado do pagamento não é inferido pelo redirect do navegador nem confundido com estado do pedido.
- Notificações externas e integrações opcionais usam portas/adaptadores e não bloqueiam transações locais longas.
- Credenciais de sandbox/staging/produção vêm de configuração/secret store apropriado, nunca do repositório, API ou logs.
- Documentação, testes de sandbox e checklist de operação estão completos; nenhum frontend é entregue.

## Regras para agentes

1. Não iniciar trabalho de gateway antes dos gates das Partes 1 e 2.
2. Antes de editar, ler as decisões e contratos de `Tenant Payments`, pedido e outbox; propor hipótese, scope e teste focado.
3. Consultar documentação oficial vigente e capacidades aprovadas. Se o modelo de conta conectada não estiver liberado, parar e solicitar decisão.
4. Domínio/aplicação usam contratos próprios; SDK/tipos/HTTP do provedor ficam na infraestrutura.
5. Chamadas externas ocorrem fora de transações longas; persistir intenção, correlacionar, reconciliar e tratar retry explicitamente.
6. Não registrar tokens, segredos, cartões, payloads sensíveis ou PII desnecessária. Nunca armazenar dados completos de cartão quando o provedor tokeniza.
7. Marcar `[x]` apenas após testes e aceite; reportar limitações, capacidades não suportadas e requisitos operacionais.

## Entregas diárias

### Ciclo 1 — Decisões de integração e threat model (P3-01 a P3-05)

| Status    | Entrega                                                                                                                   | Aceite                                                                                                          |
| --------- | ------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------- |
| [ ] P3-01 | Inventariar integração Mercado Pago, e-mail e possível transportadora; confirmar necessidade e provedor para cada uma.    | Lista diferencia obrigatório, opcional e fora do MVP; sem escolher provedor de frete sem validação do usuário.  |
| [ ] P3-02 | Consultar documentação oficial e confirmar OAuth/contas conectadas, cobrança, webhook, estorno e aprovação da plataforma. | Matriz de capacidades e evidência registradas; OAuth/split/subcontas não são tratados como sinônimos.           |
| [ ] P3-03 | Definir modelo de ameaça para callback, webhook, credenciais e associação tenant-conta.                                   | ADR cobre state, redirect, assinatura, replay, vazamento, revogação e isolamento.                               |
| [ ] P3-04 | Definir estados internos de Payment/Attempt/Refund e transições em relação ao pedido.                                     | Diagrama cobre pendente, aprovado, recusado, cancelado, estorno parcial/total quando suportado e reconciliação. |
| [ ] P3-05 | Definir idempotência, timeout, retry, reconciliação e operação manual de incidentes.                                      | Chaves e escopos documentados; nenhum retry pode duplicar cobrança ou baixar estoque novamente.                 |

**Gate:** aprovação/capacidades do Mercado Pago e políticas essenciais estão confirmadas; se não, interromper gateway e solicitar decisão, mantendo o backend das Partes 1–2 válido.

### Ciclo 2 — Contratos provider-agnostic e credenciais (P3-06 a P3-10)

| Status    | Entrega                                                                                                           | Aceite                                                                                                          |
| --------- | ----------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------- |
| [ ] P3-06 | Definir portas `PaymentProvider`/`TenantPaymentAccount` para conexão, cobrança, consulta, cancelamento e estorno. | Portas representam capacidades opcionais; domínio/aplicação não importam SDK do Mercado Pago.                   |
| [ ] P3-07 | Modelar conexão do tenant, tentativas, referências externas e estado de autorização.                              | Dados são tenant-scoped; tokens não pertencem ao agregado de pedido.                                            |
| [ ] P3-08 | Definir porta de criptografia/secret store e rotação de chaves.                                                   | Segredo cifrado por mecanismo suportado; chave mestra vem de ambiente/secret manager, não do banco/repositório. |
| [ ] P3-09 | Criar migrations e constraints para conexão, tentativa e registro de evento externo.                              | Unicidade/idempotência e associação com tenant são protegidas por constraints.                                  |
| [ ] P3-10 | Implementar fake determinístico de provider para testes de aplicação.                                             | Testes de casos de uso não dependem de rede nem fingem aprovação de integração real.                            |

**Gate:** interfaces de aplicação e persistência permitem testar sem acoplar produto a um fornecedor.

### Ciclo 3 — Conexão Mercado Pago (P3-11 a P3-15)

| Status    | Entrega                                                                                               | Aceite                                                                                                |
| --------- | ----------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------- |
| [ ] P3-11 | Implementar adaptador de infraestrutura Mercado Pago e configuração sandbox.                          | SDK fica isolado; capacidades não suportadas retornam resultado explícito, não sucesso vazio.         |
| [ ] P3-12 | Gerar state OAuth criptograficamente forte, de uso único, expirável e ligado a usuário/tenant/sessão. | Testes rejeitam state ausente, expirado, repetido ou trocado entre tenants/sessões.                   |
| [ ] P3-13 | Expor início do fluxo de conexão e redirect permitido.                                                | Redirect URI é allowlisted; endpoint requer autenticação/permissão administrativa correta.            |
| [ ] P3-14 | Implementar callback: validar state e trocar código no backend.                                       | Código/state são usados uma vez; erros não revelam credenciais nem deixam conexão ativa parcialmente. |
| [ ] P3-15 | Persistir credenciais e identidade da conta; renovar/desconectar/revogar quando suportado.            | Segredo cifrado, nunca enviado ao frontend/log; revogação preserva histórico de pagamentos.           |

**Gate:** conta de teste conecta-se com fluxo oficial aprovado; se OAuth indisponível, não trocar por API key sem decisão explícita.

### Ciclo 4 — Criação e consulta de pagamentos (P3-16 a P3-20)

| Status    | Entrega                                                                                   | Aceite                                                                                                     |
| --------- | ----------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------- |
| [ ] P3-16 | Definir comando de pagamento a partir de pedido elegível e conexão ativa do mesmo tenant. | Pedido/tenant/conta são validados; pedido cancelado ou já pago não gera nova tentativa indevida.           |
| [ ] P3-17 | Criar tentativa local e chave idempotente antes da chamada externa.                       | Repetição usa mesma intenção; chamada externa fica fora da transação do banco.                             |
| [ ] P3-18 | Implementar criação do pagamento pelo adaptador e persistir referência/retorno seguro.    | Dados sensíveis minimizados; timeout deixa estado reconciliável, não cria resultado falso.                 |
| [ ] P3-19 | Implementar consulta/reconciliação de pagamento pelo identificador externo.               | Estado interno é atualizado por transição válida; evento tardio não reabre estado terminal incorretamente. |
| [ ] P3-20 | Expor APIs administrativas para estado/tentativas e resposta apropriada ao checkout.      | Tokens e dados de cartão nunca são retornados; permissões e tenant são verificados.                        |

**Gate:** pagamento é criado e consultado no sandbox, sem tratar retorno do navegador como confirmação.

### Ciclo 5 — Webhooks e reconciliação (P3-21 a P3-25)

| Status    | Entrega                                                                                       | Aceite                                                                                             |
| --------- | --------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------- |
| [ ] P3-21 | Implementar endpoint de entrada com validação de autenticidade conforme documentação vigente. | Assinatura/origem/headers exigidos são verificados; request forjado é rejeitado.                   |
| [ ] P3-22 | Persistir evento recebido e responder ao provedor no tempo/forma exigidos.                    | Evento é durável antes de processamento; payload sensível é minimizado/redigido.                   |
| [ ] P3-23 | Resolver conexão/tenant/pagamento por dados validados no servidor.                            | Payload não escolhe tenant; associação indevida ou inexistente é rejeitada e auditável.            |
| [ ] P3-24 | Processar eventos de forma idempotente e tolerar duplicidade, atraso e reordenação.           | Evento duplicado não duplica transição/efeito; falha pode ser reprocessada com segurança.          |
| [ ] P3-25 | Integrar atualização de estado de pagamento com evento interno para Sales.                    | Pedido só muda por contrato/caso de uso; estado financeiro e estado do pedido continuam separados. |

**Gate:** webhook autenticado de sandbox atualiza pagamento/pedido; redirect não altera status financeiro.

### Ciclo 6 — Cancelamentos e estornos (P3-26 a P3-30)

| Status    | Entrega                                                                           | Aceite                                                                                                   |
| --------- | --------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------- |
| [ ] P3-26 | Implementar política aprovada para cancelar pedido/pagamento e expirar tentativa. | Transições e efeitos sobre reservas definidos; falha externa não é tratada como cancelamento confirmado. |
| [ ] P3-27 | Implementar estorno total conforme capacidade do provedor.                        | Autorização, chave idempotente, vínculo ao pagamento e registro de resultado corretos.                   |
| [ ] P3-28 | Implementar estorno parcial somente se API, produto e política permitirem.        | Limite cumulativo não excede valor pago; snapshot e moeda preservados.                                   |
| [ ] P3-29 | Tratar timeout/falha/retry e reconciliar resultado de estorno.                    | Estado pendente não é apresentado como concluído; operações repetidas não duplicam estorno.              |
| [ ] P3-30 | Expor APIs administrativas e trilha de auditoria para cancelamento/estorno.       | Ação requer permissão, motivo quando exigido, tenant correto e histórico imutável.                       |

**Gate:** cancelamento/estorno são auditáveis, idempotentes e coerentes com capacidades reais.

### Ciclo 7 — Serviços externos adicionais (P3-31 a P3-35)

| Status    | Entrega                                                                                                | Aceite                                                                                                            |
| --------- | ------------------------------------------------------------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------- |
| [ ] P3-31 | Definir adaptador de envio de e-mail para recuperação de conta e notificações necessárias.             | Templates/idioma/PII minimizados; provider escolhido e requisitos de entrega documentados.                        |
| [ ] P3-32 | Implementar envio assíncrono via outbox/porta e política de retry.                                     | Falha de e-mail não desfaz pedido; retry é limitado/idempotente e observável.                                     |
| [ ] P3-33 | Integrar eventos de pedido/pagamento com notificações ao consumidor/admin autorizadas.                 | Conteúdo não inclui segredo/cartão; evento duplicado não envia repetidamente fora da política.                    |
| [x] P3-34 | Se aprovado, implementar porta e adaptador para cotação/contratação de uma transportadora selecionada. | Sem provedor aprovado, encerrar como contrato documentado; não adicionar SDK genérico ou integração especulativa. |
| [ ] P3-35 | Validar configuração de segredo, URLs, timeouts e callbacks por ambiente.                              | Local/sandbox/staging/prod são isolados; produção falha fechada quando credencial/configuração obrigatória falta. |

P3-34 foi antecipada a pedido do responsável pelo produto, com o SuperFrete como provedor
([ADR-039](decisions/ADR-039-frete-pelo-superfrete-com-tabela-de-reserva.md)); não depende dos Ciclos
1 a 6. Entregue: cotação, conexão da loja por token ou OAuth e tabela por região de reserva. Contratação de
etiqueta fica fora. Pendente fora do código: credenciais OAuth do SuperFrete (opcionais) e validação no sandbox deles.

**Gate:** serviços adicionais são opcionais e versionados; ausência deles não interrompe pagamentos nem operação local.

### Ciclo 8 — Segurança, E2E e release do backend completo (P3-36 a P3-40)

| Status    | Entrega                                                                                             | Aceite                                                                                                                                  |
| --------- | --------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------- |
| [ ] P3-36 | Testar isolamento de conexões, pagamentos, eventos e estornos entre dois tenants.                   | Cross-tenant falha sem revelar conta, cobrança ou estado de terceiros.                                                                  |
| [ ] P3-37 | Testar sandbox de ponta a ponta: conectar conta, criar cobrança e receber webhook.                  | Correlação ponta a ponta registrada sem segredo/PII indevida; idempotência repetida comprovada.                                         |
| [ ] P3-38 | Exercitar recusas, timeout, webhook duplicado/fora de ordem, revogação e indisponibilidade externa. | Estados recuperáveis e runbook descrevem reconciliação/manual intervention.                                                             |
| [ ] P3-39 | Completar OpenAPI, runbook de credenciais, rotação, webhooks e troubleshooting.                     | Configuração e operação de staging/prod documentadas sem publicar segredo.                                                              |
| [ ] P3-40 | Rodar CI e jornada final das Partes 1–3; preparar handoff para frontend futuro.                     | Catálogo→checkout→pedido→pagamento→webhook→Admin passa; limitações/aprovações pendentes ficam explícitas; nenhum frontend foi incluído. |

## Handoff final

As três partes entregam backend/API; a construção dos frontends Admin e Storefront não está planejada neste documento. Depois do aceite desta parte, o frontend poderá ser planejado separadamente sobre OpenAPI e contratos estáveis. `Platform Payments` (assinaturas SaaS da plataforma) e novos gateways além do primeiro adaptador continuam fora do MVP até decisão explícita. Produção e custeio industrial foram trazidos para a Parte 1 (Ciclos 16 a 22, ADR-017) e depois removidos pela simplificação do [ADR-027](decisions/ADR-027-simplificacao-do-modelo.md).
