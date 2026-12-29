# ADR-010: Cupons administrativos e notificações internas

## Status

Accepted. Alterado pelo [ADR-032](ADR-032-carrinho-e-cupons.md) (contagem de usos e
resgate de cupons) e pelo [ADR-035](ADR-035-operacao-de-pedidos-expedicao-e-indicadores.md) (avisos de pedido
novo e cancelado).

## Contexto

O Ciclo 10 da Parte 1 adiciona gestão administrativa de cupons e uma inbox
interna. O resgate de cupons pertence ao checkout da Parte 2; envio por e-mail,
SMS ou outro provedor externo permanece fora deste ciclo.

## Decisões

### Cupons

- `Promotions` é dono dos cupons. O código é aparado, convertido para maiúsculas
  ASCII e aceita somente letras, números, hífen e sublinhado. A unicidade é por
  tenant e permanece reservada quando o cupom é arquivado.
- São aceitos descontos percentuais positivos até 100%, ou valores fixos
  positivos em BRL. Valores usam decimal exato e no máximo duas casas.
- Vigência aceita início e fim opcionais como segundos Unix em UTC; quando ambos
  existem, o fim deve ser posterior ao início. Valores devem caber no intervalo
  de timestamps de 0001 a 9999.
- Limite global e limite por consumidor são opcionais, positivos e limitados ao
  intervalo de `INTEGER` do PostgreSQL. Este ciclo persiste configuração, mas
  não conta usos nem valida/resgata cupons.
- `status` pode ser `draft`, `active`, `inactive` ou `archived`. `DELETE`
  arquiva; não remove fisicamente nem libera o código. Criação e atualização
  não aceitam `archived`; somente a operação de arquivamento faz essa transição.
- Não há combinação de cupons: no máximo um cupom por pedido, sem acumular com
  outras promoções. A prioridade numérica maior precede a menor; em empate, a
  criação mais recente vem primeiro e o ID desempata. O cálculo/seleção ocorre
  somente quando o checkout da Parte 2 for implementado.
- `owner` e `administrator` recebem `promotions.manage`; `auditor` recebe
  `promotions.read`. A autenticação usa o tenant ativo da sessão e nenhuma
  mutação aceita tenant fornecido pelo cliente.
- Criação, atualização e arquivamento gravam auditoria na mesma transação do
  estado do cupom. A auditoria registra ator, tenant, ação e ID, sem copiar
  valores do cupom.

### Inbox e eventos

- `Notifications` é dono dos eventos da inbox e das entradas por destinatário.
  A inbox é interna e não envia e-mail/SMS.
- Todos os membros atualmente associados ao tenant recebem uma cópia
  independente do evento. `notifications.read` é concedida a todos os papéis
  administrativos existentes; listagem e leitura são sempre limitadas ao
  tenant ativo e ao próprio usuário.
- Eventos possuem chave idempotente única por tenant. Cada cópia possui
  unicidade por tenant, evento e destinatário. Eventos e notificações são
  persistidos junto à operação de origem na mesma transação PostgreSQL por um
  adapter explícito de integração entre contextos.
- O inbox recebe `inventory.low_stock` e `procurement.receipt_recorded`.
  Recebimentos são publicados uma vez por recebimento persistido.
- Limiar de baixo estoque é opcional por variante de produto acabado e por
  matéria-prima, na unidade-base. A comparação usa o saldo agregado do tenant
  nas localizações existentes. Saldo menor ou igual ao limiar é considerado
  baixo.
- Configurar um limiar quando o saldo já está baixo gera uma notificação
  imediatamente. Uma nova notificação de baixo estoque é gerada somente na
  transição de não-baixo para baixo; recuperar saldo acima do limiar rearma o
  alerta. Repetir uma configuração sem mudança não duplica o evento.
- Configurar/remover limiares exige `inventory.stock.adjust`; essas alterações
  também são auditadas. Não há limiar padrão implícito.
- Marcar como lida é idempotente e altera somente a cópia do destinatário.

## Consequências

- O contrato administrativo de cupons não antecipa regras de resgate ou
  dependências do checkout.
- Limites de uso estão disponíveis para o checkout futuro, mas não prometem
  controle de consumo até a Parte 2.
- A gravação transacional dos eventos evita notificações órfãs ou perdidas em
  falhas entre a persistência de estoque/recebimento e a criação da inbox.
- A integração de baixo estoque considera todos os tipos de estoque
  administrados por Inventory sem transferir a propriedade de saldo para
  Promotions ou Notifications.

## Alternativas consideradas

- Acumular cupons: adiado porque a ordem de cálculo, tetos de desconto e
  interação com campanhas ainda não fazem parte do checkout.
- Excluir cupons fisicamente: rejeitado para preservar identidade e auditoria
  e evitar reutilização ambígua do código.
- Enviar aviso externo: adiado até decisão de provedor e adapter na Parte 3.
- Alertar em cada movimento enquanto abaixo do limiar: rejeitado por gerar
  duplicidade; alertas são transições de estado rearmeáveis.
