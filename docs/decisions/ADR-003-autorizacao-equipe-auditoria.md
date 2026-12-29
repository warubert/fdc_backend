# ADR-003: Autorização, equipe e auditoria administrativa

## Status

Alterado pelo [ADR-035](ADR-035-operacao-de-pedidos-expedicao-e-indicadores.md): permissões `sales.orders.read` e `sales.orders.manage` e
ações de auditoria de pedidos.

**Alterado pelo [ADR-027](ADR-027-simplificacao-do-modelo.md) em 26/12/2026.**
O ciclo R1 removeu o papel `production_manager` e as permissões `resources.*`,
`engineering.*`, `costing.*` e `production.*`; o ciclo R2 removeu
`inventory.costs.read` e as ações de auditoria de valorização. As menções
abaixo ficam como histórico.

Accepted. Remoção de membro por desativação lógica adicionada pelo
[ADR-015](ADR-015-endurecimento-seguranca-admin.md) (Ciclo 14), auditada como
`team.member.removed`.
Permissão `inventory.costs.read` adicionada pelo
[ADR-018](ADR-018-valorizacao-estoque.md) (Ciclo 16) para `owner`,
`administrator`, `auditor`, `inventory_manager` e `procurement_manager`.
Permissões `resources.read`, `resources.manage`, `resources.employees.read` e
`resources.employees.manage` e papel `production_manager` adicionados pelo
[ADR-019](ADR-019-recursos-produtivos.md) (Ciclo 17): `owner` e `administrator`
recebem as quatro; `production_manager` recebe as quatro,
`inventory.costs.read` e `notifications.read`; `auditor` recebe só
`resources.read`.
Permissões `engineering.read` e `engineering.manage` adicionadas pelo
[ADR-021](ADR-021-engenharia-do-produto.md) (Ciclo 18): `owner`,
`administrator` e `production_manager` recebem ambas; `auditor` recebe só
`engineering.read`.
Permissões `costing.read` e `costing.manage` adicionadas pelo
[ADR-022](ADR-022-custeio.md) (Ciclo 19): `owner`, `administrator` e
`production_manager` recebem ambas; `auditor` recebe só `costing.read`; todo
papel com `costing.read` também tem `inventory.costs.read` e `resources.read`.
Permissões `production.read` e `production.manage` adicionadas pelo
[ADR-023](ADR-023-producao.md) (Ciclo 20): `owner`, `administrator` e
`production_manager` recebem ambas; `auditor` recebe só `production.read`;
nenhum outro papel recebe.
`production_manager` também recebe `catalog.read`, `materials.read` e
`inventory.read` (Ciclo 23, P1-111) para selecionar variantes e materiais e
exibir seus nomes nas telas de ficha técnica e produção, que retornam apenas
IDs. Não recebe `catalog.write`, `materials.manage` nem
`inventory.stock.adjust`.
`inventory_manager` também recebe `catalog.products.read` (Ciclo 24, P1-112)
para localizar e identificar a variante (produto, SKU e opções) cujo saldo
consulta ou movimenta, porque as rotas de Inventory recebem e retornam apenas
`variant_id`. Não recebe `catalog.products.write`. `procurement_manager` não
recebe `catalog.products.read` nem `inventory.stock.read`: compra somente
materiais (ADR-008) e mantém `inventory.stock.adjust` apenas para registrar
recebimentos.

**Alterado pelo [ADR-028](ADR-028-conteudo-e-identidade-publica-da-vitrine.md)
em 27/12/2026**: permissões `storefront.content.read`,
`storefront.content.manage` e `storefront.settings.manage`. `owner` e
`administrator` recebem as três; `catalog_manager`, leitura e gestão de
conteúdo; `auditor`, só leitura; os demais papéis, nenhuma.

## Contexto

O Ciclo 4 adiciona permissões por tenant, gestão de membros e auditoria. O
Ciclo 3 persiste uma membership por usuário/tenant e marca o proprietário com
`is_owner`; ainda não há papéis, convites ou autorização por capacidade. A
identidade é autenticada por bearer token e mantém o tenant ativo na sessão.

## Decisões

### Permissões e papéis

- A autorização é baseada em permissões estáveis verificadas no backend. O
  plano SaaS/entitlement é uma verificação separada e não concede permissões.
- Cada membership tem exatamente um papel. Os papéis e suas permissões são
  definidos no código; o cliente não envia permissões arbitrárias e valores
  desconhecidos são rejeitados.
- As permissões deste ciclo são `team.read`, `team.manage`,
  `catalog.products.read`, `catalog.products.write`, `inventory.stock.read`,
  `inventory.stock.adjust`, `procurement.orders.read`,
  `procurement.orders.manage`, `customers.read`, `customers.manage` e
  `audit.read`.
- `owner` tem todas as permissões e é reservado à membership criada pelo
  bootstrap operacional. A API não pode atribuir, remover ou rebaixar esse
  papel.
- `administrator` tem todas as permissões operacionais e `team.read`, mas não
  `team.manage`; apenas o proprietário pode gerir membros e papéis neste ciclo.
- `catalog_manager`, `inventory_manager`, `procurement_manager` e
  `customer_manager` recebem leitura e escrita somente de sua capacidade.
- `procurement_manager` também recebe `materials.read` para selecionar itens
  de compra e `inventory.stock.adjust` para registrar recebimentos. Essa última
  permissão inclui os demais ajustes de Inventory, inclusive de produtos
  acabados; separar a capacidade de recebimento exigirá uma decisão posterior.
- `production_manager` recebe, pelo mesmo motivo de seleção, `catalog.read`,
  `materials.read` e `inventory.read`, sem permissões de escrita nesses
  contextos.
- `inventory_manager` recebe `catalog.products.read`, sem
  `catalog.products.write`, para localizar a variante pelo catálogo antes de
  consultar ou movimentar seu saldo. A permissão também libera a leitura do
  preço de venda (não de custo, que segue em `inventory.costs.read`). Uma
  consulta de localização própria do Inventory foi rejeitada: duplicaria a
  leitura de produto e variante, que pertence ao Catalog (ADR-006), e criaria
  contrato novo sem reduzir de forma relevante o que o papel enxerga.
- `procurement_manager` não recebe leitura de catálogo nem de saldos; a
  permissão de ajuste que possui existe para o recebimento de compras de
  materiais, não para operar estoque de produtos acabados.
- `auditor` recebe leitura das capacidades listadas, `team.read` e
  `audit.read`, sem permissões de escrita.
- Custos/margens, produção, vendas, storefront e permissões da plataforma SaaS
  não são concedidos por estes papéis. Suas permissões devem ser definidas
  quando os respectivos contextos e APIs forem planejados.
- Toda decisão de autorização considera a membership do tenant ativo da sessão.
  Operações de equipe não aceitam `tenant_id` do cliente; o repositório também
  confirma ator, alvo e tenant na mesma operação transacional.

### Onboarding da equipe

- O cadastro público continua desabilitado. Um proprietário pode convidar um
  endereço de e-mail para um tenant e escolher qualquer papel exceto `owner`.
- O token de convite contém 32 bytes aleatórios, é armazenado somente como hash
  SHA-256, expira em 24 horas e só pode ser consumido uma vez.
- A aceitação de um convite para um e-mail ainda não cadastrado cria a identidade
  com senha definida pelo convidado e a membership na mesma transação. Um usuário
  existente precisa autenticar-se e o e-mail da sessão precisa corresponder ao
  convite.
- O token não é retornado pela API nem gravado em logs. O convite é enviado pela
  porta de e-mail existente; MailCatcher é o único adapter habilitado neste
  ciclo e apenas em ambiente local. Staging/produção sem sender aprovado não
  enviam convites e respondem com indisponibilidade genérica.
- A persistência do convite precede o envio SMTP, que ocorre fora da transação.
  Falha de envio revoga o convite para que nenhum token não entregue permaneça
  utilizável.

### Auditoria

- Mudanças de equipe que alteram estado registram ator, tenant, ação, tipo e ID
  da entidade afetada, instante UTC e motivo opcional.
- Criação/aceitação/falha de entrega de convite e alteração de papel são
  registradas. O evento não contém e-mail, token, senha ou outro segredo.
- O evento de auditoria é gravado na mesma transação da alteração de estado;
  eventos são append-only para a aplicação. A leitura da trilha será exposta
  somente em item posterior do plano.

## Consequências

- A matriz pode ser auditada e testada sem permissões editáveis pelo cliente.
- Gestão de equipe é intencionalmente restrita ao proprietário até que uma
  política de delegação seja aprovada.
- Convites reais ficam indisponíveis fora do ambiente local enquanto um provedor
  de e-mail não for aprovado; não há dependência de credenciais externas para CI.
- O e-mail do convite comprova posse do endereço para novas identidades; contas
  existentes também precisam autenticar-se antes de aceitar.
- A auditoria não substitui logs operacionais e não registra payloads sensíveis.

## Alternativas consideradas

- Papéis com permissões arbitrárias editáveis no banco: rejeitados neste MVP por
  aumentar a superfície de escalada e dificultar a revisão da matriz.
- Atribuição de `owner` por API: rejeitada; transferência de propriedade exige
  uma política separada.
- Cadastro público ou inclusão de membro sem convite: rejeitados por conflitar
  com a decisão de onboarding do ADR-002.
- Envio por provedor real: adiado até decisão explícita de provedor e operação.