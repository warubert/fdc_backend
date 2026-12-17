# Arquitetura e Plano de Desenvolvimento

## Plataforma SaaS de comércio, gestão e produção --- foco inicial em moda

> **Status:** documento-base de arquitetura e diretrizes\
> **Objetivo:** orientar decisões técnicas, modelagem de domínio,
> implementação e agentes de desenvolvimento\
> **Abordagem:** DDD pragmático + Clean Architecture + SOLID + monólito
> modular multi-tenant

---

## 1. Propósito e visão do produto

Construir uma plataforma de gestão e comércio eletrônico para marcas e
lojas, começando pelo nicho de moda. A solução deve atender tanto à
operação interna da empresa quanto à experiência de compra do
consumidor.

O produto terá, desde o início, duas superfícies principais:

1.  **Loja pública (Storefront):** catálogo publicado, categorias,
    coleções, páginas, banners, promoções, carrinho e checkout.
2.  **Painel administrativo (Admin):** gestão de catálogo, clientes,
    vendas, estoque, compras, produção, custos, conteúdo, marketing,
    configurações e relatórios.

A plataforma será inicialmente utilizada por uma única operação, mas sua
arquitetura deve permitir evoluir para um **SaaS multi-tenant**, no qual
diferentes empresas tenham seus próprios usuários, dados, configurações,
catálogo, estoque, pedidos e operação.

A primeira especialização será moda, incluindo necessidades como
tamanhos, cores, variantes, fichas técnicas, consumo de tecidos e
aviamentos, produção, mão de obra, máquinas, perdas e custos por
variante. Entretanto, o núcleo da plataforma não deve pressupor que todo
negócio fabrica roupas. A expansão para outros segmentos deve ocorrer
por capacidades e módulos de domínio, não por condicionais espalhadas
pelo sistema.

### 1.1 Objetivos

- Disponibilizar uma loja virtual administrável por cada empresa.
- Gerenciar produtos, categorias, variantes, preços e conteúdo da
  vitrine.
- Controlar matérias-primas, insumos, produtos acabados e movimentos
  de estoque.
- Gerenciar compras, fornecedores e recebimento.
- Planejar e registrar ordens de produção.
- Calcular custos estimados e reais, com detalhamento e histórico.
- Gerenciar clientes, pedidos, pagamentos e expedição.
- Oferecer isolamento entre tenants e recursos/limites por plano SaaS.
- Manter uma base extensível, testável e compreensível para humanos e
  agentes.

### 1.2 Fora do objetivo inicial

Evitar começar com microserviços, Kubernetes, mensageria distribuída ou
abstrações genéricas para todo tipo de indústria. A arquitetura deve
permitir evolução, mas não pagar antecipadamente o custo operacional
dessa evolução.

---

## 2. Princípios arquiteturais

### 2.1 Monólito modular primeiro

Começar com um único backend implantável, organizado em módulos de
domínio com limites explícitos.

- Um processo de aplicação e uma base PostgreSQL.
- Módulos internos independentes por contexto de negócio.
- Comunicação entre contextos por interfaces internas, casos de uso,
  eventos e projeções.
- Sem acesso arbitrário às tabelas internas de outro contexto.
- Sem dependência entre módulos baseada em detalhes de implementação.
- Extrair um módulo para serviço separado somente quando houver
  necessidade real, fronteira estável e benefício operacional claro.

**Monólito modular não significa código acoplado:** significa
implantação única com modularidade interna rigorosa.

### 2.2 DDD pragmático

Usar Domain-Driven Design para organizar o modelo em torno das regras de
negócio:

- **Bounded Context:** fronteira de responsabilidade e linguagem de um
  domínio.
- **Aggregate:** unidade de consistência transacional e de alteração
  do estado.
- **Entity:** objeto com identidade e ciclo de vida.
- **Value Object:** conceito definido por seus valores, sem identidade
  própria.
- **Domain Service:** regra de domínio que não pertence naturalmente a
  uma entidade específica.
- **Repository:** abstração de persistência de agregados.
- **Domain Event:** fato relevante que ocorreu dentro de um contexto.
- **Integration Event:** fato publicado para outros contextos.

Não criar agregados, eventos ou serviços apenas por formalismo. O modelo
deve representar regras reais e proteger invariantes.

### 2.3 Clean Architecture

Organizar cada contexto em camadas:

1.  **Domain:** entidades, agregados, value objects, regras e eventos de
    domínio. Não conhece frameworks, banco, HTTP ou serviços externos.
2.  **Application:** casos de uso, comandos, queries, portas/interfaces,
    coordenação de transações e autorização de operações.
3.  **Infrastructure:** implementações concretas de persistência,
    integrações, armazenamento de arquivos, filas e serviços externos.
4.  **Presentation:** handlers Axum, rotas, DTOs, autenticação HTTP,
    validação de entrada e serialização de respostas.

Direção das dependências:

```text
Presentation ───────► Application ───────► Domain
Infrastructure ────► Application/Domain (implementa portas definidas internamente)
```

O domínio nunca deve importar Axum, SQLx, tipos HTTP, DTOs, JWT ou tipos
de infraestrutura.

### 2.4 SOLID na prática

- **S --- Single Responsibility:** cada módulo, tipo e função deve ter
  uma responsabilidade coesa.
- **O --- Open/Closed:** adicionar comportamentos por extensões bem
  definidas, sem criar grandes blocos de condicionais por segmento ou
  tenant.
- **L --- Liskov Substitution:** implementações de uma interface devem
  respeitar seu contrato e suas invariantes.
- **I --- Interface Segregation:** preferir traits pequenas e
  específicas a interfaces genéricas enormes.
- **D --- Dependency Inversion:** casos de uso dependem de portas;
  infraestrutura implementa essas portas.

SOLID não é justificativa para criar uma trait para cada struct.
Abstrair quando houver uma fronteira real, necessidade de substituição,
teste ou isolamento de tecnologia.

---

## 3. Tecnologias e decisões iniciais

---

Área Tecnologia / decisão Observações

---

Backend Rust Linguagem principal do
backend

HTTP/API Axum Rotas, handlers e
middleware

Persistência PostgreSQL Banco relacional
principal

Acesso a dados SQLx Queries explícitas e
verificáveis

Frontend React Loja pública e painel
administrativo

API REST, versionada Prefixo inicial
`/api/v1`

Contratos OpenAPI Documentar endpoints e
DTOs

Identificadores UUID IDs não sequenciais
expostos externamente

Datas UTC no armazenamento Converter para fuso da
loja na apresentação

Arquivos Storage compatível com Banco guarda URL/chave
S3 e metadados, não
binários

Testes Unitários, integração e Cobrir invariantes e
arquitetura limites dos contextos

Observabilidade Logs estruturados e Correlation/request ID
tracing

Migrações SQL versionado Alterações revisáveis e
reproduzíveis

---

### 3.1 Diretrizes para Rust

- Usar `Result` para erros recuperáveis; não usar `panic!` como fluxo
  normal.
- Usar tipos próprios para conceitos importantes do domínio, em vez de
  strings e números sem significado.
- Preferir `Decimal`/`NUMERIC` para valores monetários e quantidades
  que exigem precisão; não usar `f32`/`f64` para dinheiro.
- Definir políticas explícitas de arredondamento.
- Manter `async` nas fronteiras de I/O; não tornar todo método de
  domínio assíncrono sem necessidade.
- Evitar `clone()` indiscriminado para contornar ownership; entender o
  ciclo de vida dos dados.
- Não expor `sqlx::Transaction` diretamente aos casos de uso.
- Usar traits de repositório específicas por agregado ou necessidade
  de consulta.
- Manter `main.rs` pequeno; composição de dependências em `bootstrap`.
- Não transformar `shared` em um depósito de qualquer código
  reutilizável.

### 3.2 Diretrizes para PostgreSQL e SQLx

- Usar migrations versionadas.
- Preferir constraints, FKs, índices e transações para proteger
  integridade.
- Usar `NUMERIC` para dinheiro e quantidades fracionárias relevantes.
- Armazenar timestamps em UTC (`timestamptz`).
- Criar índices considerando `tenant_id` nas tabelas multi-tenant.
- Garantir que consultas de negócio sejam sempre limitadas ao tenant
  autorizado.
- Usar transações para operações que alteram múltiplos registros
  relacionados.
- Implementar idempotência em operações suscetíveis a repetição,
  especialmente checkout, webhooks e comandos de integração.
- Não depender apenas da validação no frontend ou na aplicação para
  integridade referencial.

### 3.3 Frontend

Manter aplicações/superfícies claramente separadas, mesmo que
compartilhem componentes:

- **Storefront:** experiência pública e de compra.
- **Admin:** operação da empresa/tenant.
- **Platform Admin:** administração da plataforma SaaS, quando
  necessário.

O frontend não é fonte de verdade para permissões, preços,
disponibilidade, custos ou tenant. O backend valida todas as regras.

---

## 4. Multi-tenancy e estratégia SaaS

### 4.1 Conceito de tenant

Um tenant representa uma empresa/loja que utiliza a plataforma. Dados
operacionais pertencem a um tenant, incluindo catálogo, clientes,
pedidos, estoque, produção, custos, conteúdo e configurações.

Usuários são identidades que podem pertencer a um ou mais tenants por
meio de memberships, com papéis e permissões apropriados.

### 4.2 Resolução e segurança do tenant

- O tenant ativo deve ser resolvido no backend a partir da identidade
  autenticada e da membership/autorização.
- Nunca confiar em um `tenant_id` enviado livremente pelo frontend.
- Validar se o usuário pertence ao tenant e se possui permissão para a
  operação.
- Propagar um contexto autenticado de tenant para os casos de uso.
- Não aceitar que um handler escolha arbitrariamente o tenant apenas
  com base em um parâmetro da URL.

### 4.3 Persistência multi-tenant

Estratégia inicial: banco compartilhado, tabelas compartilhadas e
`tenant_id` nas entidades de negócio.

- Usar `tenant_id` em tabelas pertencentes a tenants.
- Criar FKs compostas (`tenant_id`, `id`) quando necessário para
  impedir referências cruzadas.
- Incluir `tenant_id` nos índices de consultas multi-tenant.
- Fazer repositórios receberem o contexto/escopo de tenant, sem
  permitir consultas desprotegidas.
- Considerar PostgreSQL Row-Level Security como defesa adicional, não
  como substituto de autorização e desenho correto.
- Testar explicitamente que um tenant não consegue ler, alterar ou
  referenciar dados de outro tenant.

Tabelas globais da plataforma, como catálogo de planos SaaS, podem não
pertencer a um tenant. Diferenciar claramente dados globais, dados do
tenant e dados de usuário.

### 4.4 Configurações e extensibilidade por segmento

Não colocar `if tenant.industry == "fashion"` em todos os módulos.

Preferir: - Capacidades habilitadas por plano/tenant. - Módulos
opcionais, como produção/manufatura. - Configurações específicas do
tenant com schema e validação. - Extensões de domínio isoladas quando
houver diferenças reais. - Catálogo de atributos e opções configuráveis
quando o conceito for genuinamente variável.

Não transformar o domínio em um conjunto de campos JSON genéricos. Dados
centrais e regras que exigem integridade devem continuar tipados e
relacionais.

A plataforma deve oferecer um **núcleo comercial comum** e capacidades
especializadas. Moda é a primeira especialização, não uma regra global
imposta a todos os futuros segmentos.

---

## 5. Mapa de domínios e Bounded Contexts

Os contextos abaixo representam fronteiras de responsabilidade. A
divisão física em crates ou serviços não é necessária no início.

### 5.1 Identity & Tenancy

**Responsabilidade:** identidade, autenticação, memberships, papéis,
permissões e contexto do tenant.

Principais conceitos: - User - Tenant - Membership - Role - Permission -
Session / Credential (conforme estratégia de autenticação)

Casos de uso: - Criar usuário e tenant. - Convidar usuário para
tenant. - Aceitar convite. - Definir ou alterar papel. - Selecionar
tenant ativo. - Autenticar e encerrar sessão.

Regras: - Um usuário pode pertencer a mais de um tenant. - A membership
determina o vínculo e o papel do usuário. - Toda operação administrativa
deve verificar identidade, tenant e permissão. - Não confundir usuário
da plataforma com usuário de uma loja.

### 5.2 Catalog

**Responsabilidade:** definição comercial dos produtos, categorias e
variantes.

Principais conceitos: - Product - ProductVariant - Category -
ProductAttribute / AttributeValue, quando aplicável - ProductMedia

Casos de uso: - Criar/editar produto. - Criar variantes. - Associar
produto a categorias. - Gerenciar atributos e imagens. - Ativar/inativar
produto.

Regras: - Produto é a definição comercial; variante é a unidade
específica que pode ser precificada, estocada, vendida e produzida. -
Uma variante pode representar combinações como tamanho e cor. - SKU deve
ter política de unicidade definida por tenant. - Não misturar publicação
na vitrine com existência do produto no catálogo. - Não expor custo
interno no contrato da loja pública.

### 5.3 Storefront

**Responsabilidade:** controlar o que aparece na loja pública e como a
vitrine é organizada.

Principais conceitos: - StorePublication - StoreCollection -
StorefrontSection - FeaturedProduct / merchandising rules

Casos de uso: - Publicar e retirar produto da vitrine. - Destacar
produto. - Criar coleção. - Adicionar/remover/reordenar produtos em
coleção. - Criar/reordenar seções da página inicial. - Configurar
composição da homepage.

Regras: - Produto cadastrado não está automaticamente publicado. - A
publicação não altera o cadastro-base do produto. - A vitrine só pode
expor produtos/variantes válidos e publicáveis. - A ordem de exibição é
responsabilidade da vitrine, não do catálogo. - Coleções de
merchandising não devem ser confundidas com categorias taxonômicas.

### 5.4 Content Management

**Responsabilidade:** conteúdo institucional e editorial da loja.

Principais conceitos: - Banner - ContentPage - StoreInformation - SEO
metadata - Media reference

Casos de uso: - Criar/editar/agendar/publicar banner. -
Criar/editar/publicar página institucional. - Atualizar nome, logo,
descrição, contatos, endereço e redes sociais. - Gerenciar metadados
SEO.

Regras: - Banners podem ter período de publicação e status. - Validar
URL de destino e referências de mídia. - Imagens ficam no storage; o
banco guarda referência e metadados. - Conteúdo publicado deve ser
separado de rascunho. - StoreInformation pertence ao tenant.

### 5.5 Promotions

**Responsabilidade:** campanhas, descontos, cupons e regras
promocionais.

Principais conceitos: - Promotion - Coupon - PromotionCondition -
DiscountRule - Redemption / usage tracking

Casos de uso: - Criar, agendar, ativar e desativar promoção. - Criar
cupom. - Validar cupom. - Calcular descontos elegíveis. - Registrar
utilização e limites.

Regras: - Promoção não altera permanentemente o preço-base do produto. -
Definir datas de início/fim, elegibilidade, limites de uso e
cumulatividade. - Determinar prioridade e conflito entre promoções. -
Validar no backend no momento apropriado do checkout. - Registrar o
desconto aplicado no pedido como snapshot histórico. - Evitar que duas
requisições concorrentes ultrapassem limites de uso.

### 5.6 Materials

**Responsabilidade:** cadastro e definição dos insumos usados pela
operação.

Principais conceitos: - Material - MaterialCategory - UnitOfMeasure -
UnitConversion

Casos de uso: - Cadastrar/editar material. - Definir unidade-base. -
Configurar conversões válidas. - Desativar material.

Regras: - Materials define o que é o insumo; não é o responsável pelo
saldo físico. - Unidade de medida deve ser explícita (m, cm, kg, g,
unidade etc.). - Conversões precisam ser válidas e controladas; não
assumir conversão entre unidades incompatíveis. - Na moda, exemplos
incluem tecidos, linhas, botões, zíperes, etiquetas e aviamentos.

### 5.7 Procurement

**Responsabilidade:** fornecedores, pedidos de compra e recebimento de
mercadorias.

Principais conceitos: - Supplier - PurchaseOrder - PurchaseOrderItem -
GoodsReceipt - SupplierInvoice (se necessário)

Casos de uso: - Cadastrar fornecedor. - Criar/aprovar pedido de
compra. - Registrar recebimento total ou parcial. - Registrar
divergências. - Registrar frete, descontos e custos adicionais de
aquisição.

Regras: - Pedido de compra não representa estoque disponível. - O
recebimento físico deve gerar movimento de entrada no Inventory. -
Recebimentos parciais devem ser suportados. - Registrar custo de
aquisição e componentes relevantes, como frete e descontos. - Definir
política de custo de estoque; recomendação inicial: custo médio
ponderado móvel. - Evitar atualizar saldo de estoque diretamente no
Procurement.

### 5.8 Inventory

**Responsabilidade:** saldos, reservas, localizações e movimentos
físicos de estoque.

Principais conceitos: - StockItem / StockBalance (projeção ou saldo
controlado) - StockMovement - StockReservation - Warehouse /
StockLocation - Lot / Batch (se necessário ao negócio)

Casos de uso: - Registrar entrada/saída/ajuste. - Consultar
disponibilidade. - Reservar/liberar estoque. - Transferir entre
locais. - Registrar consumo de matéria-prima. - Registrar entrada de
produto acabado.

Regras: - Inventory controla quantidades e movimentos; Materials define
a identidade do insumo. - Toda alteração de saldo deve ser rastreável
por movimento. - Reserva não é baixa física: disponibilidade considera
saldo menos reservas aplicáveis. - Concorrência deve ser tratada por
transação, locks ou estratégia equivalente para evitar reserva/venda
excessiva. - Ajustes exigem motivo e trilha de auditoria. - Recebimento
de compra e conclusão de produção devem solicitar movimentos ao
Inventory, não editar tabelas de saldo por fora. - Definir política de
estoque negativo; padrão recomendado é não permitir, salvo decisão
explícita por operação.

Reservas de materiais para ordens de produção e disponibilidade (saldo
físico − reservas ativas, podendo ficar negativa quando movimentos
existentes reduzem o saldo): [ADR-023](decisions/ADR-023-producao.md)
(Ciclo 20).

### 5.9 Product Engineering

**Responsabilidade:** engenharia do produto e especificação de
fabricação.

Principais conceitos: - BillOfMaterials (BOM) - BOMVersion - BOMItem -
Routing / ManufacturingOperation - VariantSpecification

Casos de uso: - Criar ficha técnica. - Definir materiais e quantidades
por variante. - Definir operações e sequência de fabricação. - Revisar,
aprovar e publicar versão de BOM. - Consultar BOM aplicável a uma ordem.

Regras: - BOM deve ser versionada. - BOM aprovada não deve ser alterada
retroativamente; criar nova revisão. - Uma ordem de produção deve
referenciar a versão exata usada. - O consumo pode variar por variante,
por exemplo tecido por tamanho. - Distinguir quantidade planejada,
quantidade efetivamente consumida e perda. - A ficha técnica define
necessidade; Inventory registra a movimentação física do consumo. - Uma
variante pode ser vendável sem fabricação interna; não exigir BOM para
todos os produtos.

Decisões do Ciclo 18 (versões por variante com ficha técnica e roteiro
juntos, estados rascunho → aprovada → obsoleta, itens, operações, cópia
entre variantes, embalagem de fabricação e permissões) registradas no
[ADR-021](decisions/ADR-021-engenharia-do-produto.md).

### 5.10 Resources

**Responsabilidade:** recursos produtivos e parâmetros de
capacidade/custo.

Principais conceitos: - Employee - WorkCenter - Machine - LaborRate -
MachineRate - Shift / Availability (conforme evolução)

Casos de uso: - Cadastrar colaboradores e funções. - Cadastrar centros
de trabalho e máquinas. - Definir taxas de mão de obra e máquina. -
Registrar disponibilidade e capacidade, se necessário.

Regras: - Resources descreve recursos e parâmetros; Production registra
sua utilização. - Definir unidade das taxas (por hora, minuto, operação
etc.). - Custo de máquina pode incluir depreciação, energia e manutenção
conforme política documentada. - Evitar contabilizar o mesmo custo em
máquina e overhead simultaneamente. - Restringir acesso a dados pessoais
e informações de colaboradores conforme necessidade.

### 5.11 Production

**Responsabilidade:** planejamento e execução da fabricação.

Principais conceitos: - ProductionOrder - ProductionOperation -
MaterialConsumption - LaborRecord - MachineUsage - ProductionOutput -
Scrap / WasteRecord

Casos de uso: - Criar ordem de produção. - Planejar quantidade e
prazo. - Reservar materiais. - Iniciar, pausar e retomar produção. -
Registrar consumo, mão de obra e uso de máquinas. - Registrar
perdas/refugos. - Registrar produção concluída. - Encerrar ordem.

Fluxo típico:

```text
Planejar ordem
    ↓
Validar BOM e capacidade
    ↓
Reservar materiais
    ↓
Iniciar produção
    ↓
Registrar consumo, mão de obra, máquinas e perdas
    ↓
Registrar produtos acabados
    ↓
Apurar custo real
    ↓
Encerrar ordem
```

Regras: - Uma ordem referencia produto/variante, quantidade e versão de
BOM. - Não alterar silenciosamente a especificação de uma ordem já
iniciada. - Registrar consumo real, não apenas o consumo teórico da
BOM. - Registrar perdas e retrabalho conforme política. - A conclusão
deve gerar entrada de produtos acabados no Inventory. - A ordem deve
manter histórico suficiente para auditoria e reprocessamento de
custos. - Separar estado da ordem, estado de cada operação e situação do
estoque.

Decisões dos estados da ordem e das operações, do snapshot congelado no
planejamento, da reserva na liberação, do cancelamento, da conclusão
parcial, de refugo e retrabalho, da idempotência dos apontamentos, da
valorização da entrada de acabado e das permissões
`production.read`/`production.manage`:
[ADR-023](decisions/ADR-023-producao.md) (Ciclo 20).

### 5.12 Costing

**Responsabilidade:** cálculo, composição, histórico e análise dos
custos.

Decisões do custo estimado, do custo padrão, da política de overhead
(taxa por loja em BRL por hora de mão de obra direta) e das permissões
`costing.read`/`costing.manage`: [ADR-022](decisions/ADR-022-custeio.md)
(Ciclo 19).

Principais conceitos: - CostEstimate - ActualCost - CostComponent -
CostingPolicy - OverheadAllocation - CostSnapshot

Componentes mínimos: 1. Materiais diretos. 2. Mão de obra. 3. Máquinas. 4. Overhead/custos indiretos. 5. Embalagem.

Casos de uso: - Estimar custo de variante. - Calcular custo planejado de
ordem. - Apurar custo real de produção. - Alocar custos indiretos. -
Comparar estimado versus realizado. - Consultar histórico e composição
do custo.

Regras: - Custo deve poder variar por variante. - Distinguir custo
estimado, custo padrão e custo real. - Preservar snapshots de custos e
taxas usados em cada apuração. - Definir critérios explícitos de rateio
de overhead. - Considerar perdas, refugos e retrabalho conforme
política. - Distinguir embalagem consumida na fabricação da embalagem de
expedição. - Não contabilizar energia/manutenção/depreciação duas
vezes. - Usar precisão decimal e política de arredondamento explícita. -
Costing não deve ser confundido com Pricing: custo é quanto custa
operar/produzir; preço é quanto cobrar. - A apuração deve ser auditável,
explicando de onde veio cada componente.

### 5.13 Pricing

**Responsabilidade:** formação e administração de preços de venda.

Principais conceitos: - PriceList - ProductPrice - PricingPolicy -
Markup / Margin rules

Casos de uso: - Definir preço por variante. - Criar tabela de preços. -
Calcular sugestão com base em custo e política comercial. - Programar
vigência de preço. - Consultar histórico de preços.

Regras: - Preço de venda não é custo de produção. - Distinguir markup de
margem. - Definir vigência e moeda. - Alterações futuras não podem mudar
o preço histórico de pedidos já realizados. - O pedido deve guardar
snapshot do preço aplicado.

### 5.14 Customers

**Responsabilidade:** cadastro e perfil do cliente, dados de contato e
relacionamento.

Principais conceitos: - Customer - CustomerAddress - CustomerContact -
CustomerPreferences (quando necessário)

Casos de uso: - Criar/atualizar cliente. - Gerenciar endereços. -
Consultar histórico permitido. - Solicitar atualização/correção de
dados.

Regras: - Definir claramente a propriedade do cadastro do cliente para
evitar duplicidade entre Sales e Customers. - Customers é responsável
pelo perfil; Sales referencia `CustomerId`. - O pedido guarda snapshots
dos dados necessários à transação, como nome/endereço de entrega no
momento da compra. - Dados pessoais devem ter acesso restrito, retenção
e tratamento compatíveis com a LGPD.

### 5.15 Sales

**Responsabilidade:** carrinho, checkout, pedidos e ciclo comercial.

Principais conceitos: - Cart - Order - OrderItem - OrderStatus -
CheckoutAttempt

Casos de uso: - Adicionar/remover itens do carrinho. - Calcular resumo
de compra. - Iniciar checkout. - Criar pedido. - Cancelar pedido
conforme regras. - Consultar pedidos.

Regras: - Validar preço, promoção e disponibilidade no backend. -
Checkout deve ser idempotente. - O pedido deve preservar snapshots de
nome/SKU/variante/preço/desconto e dados de entrega relevantes. - A
reserva de estoque deve ocorrer de forma coordenada e
concorrente-segura. - Não confiar em totais enviados pelo frontend. -
Definir transições válidas de status; não permitir mudanças
arbitrárias. - Separar pedido, pagamento e expedição em contextos
próprios.

### 5.16 Tenant Payments

**Responsabilidade:** processar e acompanhar os pagamentos realizados
pelos consumidores finais nas lojas dos tenants. Este contexto não
gerencia a mensalidade paga pelo lojista à plataforma.

**Modelo de integração escolhido:** cada tenant conecta sua própria conta
em um provedor de pagamentos por meio de um fluxo de autorização (OAuth ou
mecanismo equivalente oferecido e aprovado pelo provedor). A plataforma
não recebe centralizadamente o dinheiro das vendas para depois repassá-lo
aos lojistas.

A experiência desejada no painel administrativo é simples: em
`Configurações > Formas de pagamento`, o lojista escolhe um provedor e
aciona, por exemplo, **Conectar Mercado Pago**. Ele é direcionado ao
provedor, autentica-se na própria conta, concede as permissões solicitadas
e retorna à plataforma. A conexão só é considerada ativa depois que o
backend valida e persiste a resposta do fluxo.

**Primeiro provedor a integrar no MVP:** Mercado Pago, priorizando o
fluxo OAuth e os recursos de contas conectadas compatíveis com o modelo
operacional e aprovados pelo provedor. A implementação deve ser agnóstica
a gateway nas camadas de domínio e aplicação, com adaptadores de
infraestrutura e capacidades explícitas por provedor. Asaas pode ser
avaliado como alternativa ou integração posterior. Não presumir que todos
os provedores oferecem OAuth, subcontas ou onboarding embarcado
equivalentes; validar os requisitos e a aprovação da conta da plataforma
antes de comprometer o fluxo técnico.

**Principais conceitos:** - `Payment` - `PaymentAttempt` - `Refund` -
`PaymentProvider` - `TenantPaymentProviderAccount` / `ProviderConnection` -
`ProviderAuthorization` - `WebhookEvent`

**Casos de uso:** - Iniciar conexão/autorização de um provedor para um
tenant. - Receber o callback de autorização e validar `state`, tenant,
origem e integridade do fluxo. - Armazenar com segurança tokens e
referências de conta concedidos pelo provedor. - Consultar o estado da
conexão. - Renovar/atualizar autorização quando suportado. - Desconectar
ou revogar a conexão. - Criar cobranças para pedidos. - Consultar o estado
de pagamentos. - Processar confirmações, recusas, cancelamentos e
estornos. - Receber e processar webhooks.

**Regras:** - Cada tenant conecta sua própria conta/provedor, conforme os
provedores suportados. O lojista precisa possuir uma conta válida no
provedor e cumprir os requisitos de cadastro, verificação e aprovação
exigidos por ele. A plataforma simplifica a autorização, mas não elimina
esses requisitos. - Preferir OAuth ou mecanismo oficial equivalente; não
solicitar que o lojista copie e cole API keys quando houver um fluxo de
autorização seguro e suportado. - O fluxo de autorização deve usar `state`
forte, de uso único, com expiração e vinculação ao tenant e à sessão/início
da conexão. Validar callback, redirect URI e demais proteções exigidas
pelo provedor. - Tokens de acesso/refresh e segredos devem ser
criptografados em repouso, isolados por tenant, nunca enviados ao
frontend, incluídos em logs ou armazenados no repositório. Aplicar rotação
e renovação conforme o contrato do provedor. - A conexão e suas
credenciais pertencem ao `Tenant Payments`; credenciais usadas para
cobrar assinaturas SaaS pertencem exclusivamente ao `Platform Payments`.
Nunca compartilhar credenciais ou contas entre esses contextos. - Os
valores das vendas pertencem ao lojista e são liquidados conforme o
contrato entre o lojista e seu provedor. A plataforma não atua como
recebedora central nem realiza repasses manuais no modelo inicial. - O
modelo comercial da plataforma **não cobra comissão sobre as vendas**;
portanto, não há split obrigatório para separar comissão da plataforma.
Não implementar split apenas por utilizar uma integração de marketplace.

- OAuth, split e subcontas são capacidades distintas. A arquitetura deve
  representar apenas as capacidades efetivamente oferecidas e habilitadas
  para a conta da plataforma no provedor. - Não armazenar dados sensíveis
  de cartão quando o gateway puder tokenizar/processar. - Validar
  assinatura/autenticidade de webhooks; webhooks devem ser idempotentes,
  persistidos e tolerar atraso, duplicidade e reordenação. - Não considerar
  pagamento confirmado apenas pelo retorno do navegador. - Manter estado
  financeiro separado do estado do pedido. - Usar adaptadores para permitir
  trocar ou adicionar provedores, sem presumir que todos oferecem as mesmas
  capacidades. - Não misturar contas, credenciais, webhooks, relatórios ou
  registros financeiros de tenants diferentes. - Se a autorização for
  revogada, expirar ou falhar, impedir novas cobranças por aquela conexão,
  comunicar o problema ao lojista e permitir reconexão; preservar o
  histórico financeiro já registrado. - A desconexão deve revogar tokens no
  provedor quando houver endpoint/capacidade para isso e remover ou
  invalidar credenciais locais de acordo com a política de retenção.

**Fluxo conceitual de conexão:**

```text
Lojista abre Configurações > Formas de pagamento
    ↓
Seleciona Conectar Mercado Pago
    ↓
Backend cria tentativa de conexão e state de uso único
    ↓
Redirecionamento para autorização no provedor
    ↓
Lojista autentica e concede permissões
    ↓
Provedor redireciona para callback da plataforma
    ↓
Backend valida state/callback e troca o código por tokens
    ↓
Tokens e identificação da conta são armazenados com segurança
    ↓
Conexão fica ativa e disponível para o checkout da loja
```

A implementação deve ser guiada pela documentação oficial e pelas
condições comerciais/técnicas do provedor escolhido. Se um provedor não
oferecer OAuth para o tipo de integração aprovado, sua conexão deve ser
tratada como uma alternativa explícita (por exemplo, credenciais inseridas
pelo lojista), nunca simulada como OAuth.

### 5.17 Platform Payments

**Responsabilidade:** cobrar e registrar as mensalidades que os lojistas
pagam à plataforma SaaS. Este contexto é distinto de `Tenant Payments`,
mesmo que ambos utilizem o mesmo provedor externo.

Principais conceitos: - `PlatformBillingCustomer`: identificação do
tenant perante o provedor. - `PlatformPayment`: cobrança/pagamento da
mensalidade. - `BillingAttempt`: tentativa de cobrança. -
`BillingMethod`: referência/token do meio de pagamento, sem armazenar
dados sensíveis desnecessários. - `RecurringBilling`: configuração de
recorrência no provedor, quando utilizada. - `ProviderWebhookEvent`:
evento recebido do provedor. - `PaymentProvider`: integração/adaptador
do provedor.

Regras: - A cobrança é referente à assinatura SaaS do tenant, não aos
pedidos realizados na loja. - `SaaS Management` é dono da assinatura, do
plano, do trial e das regras comerciais; `Platform Payments` é dono das
cobranças e dos registros financeiros correspondentes. - A comunicação
entre os contextos deve ocorrer por casos de uso/ports e eventos
explícitos, sem compartilhar agregados ou tabelas. - A primeira cobrança
ocorre somente após o término do período gratuito, conforme a política
comercial e o meio de pagamento escolhido. - Renovações são mensais,
respeitando o ciclo e a data de referência da assinatura. - Cobranças e
comandos de criação devem ser idempotentes para impedir mensalidades
duplicadas. - Webhooks devem ser autenticados, persistidos e processados
de forma idempotente. - O retorno do navegador nunca é prova suficiente
de pagamento. - Credenciais da conta da plataforma devem ser distintas
das credenciais conectadas pelos tenants. - O provedor é responsável por
processar o meio de pagamento; a plataforma mantém seu próprio registro
financeiro e reconcilia eventos recebidos. - Falhas de cobrança devem
ser comunicadas ao `SaaS Management`, que decide as transições
comerciais e a política de carência. - Começar com um provedor, mantendo
adaptadores para permitir substituição ou adição futura.

### 5.18 Shipping

**Responsabilidade:** cotação, expedição, etiquetas, rastreio e
transportadoras.

Principais conceitos: - Shipment - ShippingQuote - ShippingProvider -
TrackingEvent - Package

Regras: - Endereço de entrega do pedido é snapshot. - Cotação e
contratação devem ter estados explícitos. - Eventos de rastreio não
devem sobrescrever o histórico. - Integrações externas ficam atrás de
portas/adaptadores. - Separar embalagem de produção de embalagem
logística.

### 5.19 SaaS Management

**Responsabilidade:** administração comercial e operacional da
plataforma SaaS, incluindo planos, trial, assinaturas mensais,
entitlements, limites de utilização e políticas de acesso decorrentes da
situação comercial.

**Modelo comercial decidido:** - A plataforma monetiza exclusivamente
por **assinatura mensal**. - Não existe comissão percentual ou fixa
sobre as vendas realizadas pelos tenants. - Cada tenant elegível recebe
**um único período gratuito de um mês**. - O trial é concedido no máximo
uma vez por tenant durante toda a vida da conta. Cancelar, expirar,
suspender, excluir usuários ou contratar novamente não concede um novo
trial. - A duração padrão é um mês de calendário, calculado a partir do
início do trial; a regra de calendário deve ser implementada de forma
consistente e coberta por testes. A duração pode ser configurável pela
plataforma para campanhas futuras, sem alterar a regra de elegibilidade
de um trial por tenant.

**Principais conceitos:** - `Plan`: definição comercial de um plano. -
`Subscription`: vínculo de um tenant com um plano e seu ciclo de vida. -
`SubscriptionStatus`: estado da assinatura. - `TrialPeriod`: período
gratuito associado à assinatura. - `TrialEligibility` / registro de
concessão: controle durável de que o tenant já consumiu seu trial. -
`Feature` / `Entitlement`: funcionalidade habilitada pelo plano. -
`UsageLimit`: limite configurado para determinado recurso. -
`UsageRecord` / `UsageCounter`: medição do consumo. -
`TenantEntitlement`: visão efetiva dos recursos disponíveis para o
tenant. - `BillingCycle`: ciclo mensal de cobrança e suas datas de
referência.

**Casos de uso:** - Criar, editar e publicar planos. - Definir recursos
e limites de cada plano. - Associar um plano a um tenant. - Verificar
elegibilidade e conceder o trial uma única vez por tenant. - Iniciar,
encerrar e expirar o período gratuito. - Solicitar a cobrança inicial
após o trial, por meio de `Platform Payments`. - Renovar, cancelar,
suspender e reativar assinaturas conforme políticas. - Consultar e
registrar consumo de recursos. - Fazer upgrade ou downgrade. - Aplicar
período de carência e consultar histórico da assinatura.

**Regras gerais:** - Planos, trials e assinaturas são dados da
plataforma, não da loja. - O trial é concedido por tenant, não por
usuário individual. Convidar usuários, trocar o administrador ou recriar
uma membership não reinicia nem renova o período gratuito. - A
elegibilidade do trial deve ser protegida por uma restrição de unicidade
ou mecanismo transacional equivalente. Não depender apenas do frontend,
de cookies ou do e-mail informado no cadastro. - A política de
identificação de tenants relacionados/duplicados deve ser definida para
reduzir abuso, sem presumir que um e-mail isolado identifica uma
empresa. - Registrar permanentemente a concessão do trial, inclusive se
a assinatura for cancelada ou expirar. Não apagar esse histórico ao
encerrar uma assinatura. - Registrar início e fim do trial em timestamps
UTC. A regra de "um mês" deve usar mês de calendário, não 30 dias fixos,
salvo alteração comercial explícita. - O período gratuito pertence ao
tenant/conta da loja, não a cada usuário. - `SaaS Management` é a fonte
de verdade para plano, assinatura, trial, elegibilidade, entitlements e
ciclo comercial. - `Platform Payments` é a fonte de verdade para
cobranças, tentativas e registros financeiros. Não duplicar sua lógica
dentro de `SaaS Management`. - A confirmação/recusa de pagamento chega
por integração autenticada e idempotente. O contexto SaaS aplica a
transição comercial correspondente. - A primeira cobrança só deve ser
criada depois do fim do trial e conforme a política de cobrança definida
para o meio de pagamento. - O plano determina funcionalidades e limites
disponíveis; permissões de usuário determinam quem pode utilizá-las. São
verificações distintas. - A autorização por plano deve ser centralizada
e validada no backend. - Limites de plano não substituem permissões de
usuário. - A expiração ou suspensão não deve excluir automaticamente os
dados do tenant. Retenção e eventual exclusão seguem política própria. -
Definir comportamento em inadimplência, cancelamento, carência e
downgrade. - Não espalhar verificações de plano diretamente em
handlers. - Registrar alterações de plano, trial e assinatura para
auditoria. - O frontend nunca é autoridade sobre plano, validade,
elegibilidade ou limites.

#### Plano de trial e limites de utilização

O plano oferecido durante o trial deve ser explícito e configurável, com
conjunto definido de recursos e limites. Exemplos: - Quantidade máxima
de produtos ou variantes. - Quantidade de usuários administrativos. -
Quantidade de pedidos por período. - Espaço de armazenamento ou
quantidade de imagens. - Acesso a módulos avançados, como produção,
ficha técnica e custeio. - Limites de relatórios, integrações ou
automações.

Os valores não devem ser codificados diretamente nos casos de uso. O
sistema consulta os entitlements e limites associados ao plano vigente
do tenant.

O controle de consumo deve distinguir: - **Limite atual:** máximo
permitido pelo plano. - **Uso atual:** quantidade consumida. - **Janela
de medição:** por mês, por ciclo de assinatura ou limite total. - **Ação
ao atingir o limite:** bloquear nova operação, avisar, permitir
excedente ou solicitar upgrade.

Para limites críticos, a verificação e o registro do consumo devem ser
atômicos ou protegidos contra concorrência.

#### Estratégia de conversão do trial

A arquitetura deve suportar duas experiências sem alterar o domínio: 1.
Solicitar meio de pagamento durante o cadastro e programar a primeira
cobrança para depois do trial. 2. Solicitar meio de pagamento próximo do
fim do trial e só então iniciar a cobrança.

A experiência escolhida é uma decisão de produto/configuração. Não
presumir que Pix, boleto e cartão tenham o mesmo comportamento de
recorrência: alguns meios podem exigir que o lojista pague cada
cobrança, enquanto outros podem suportar cobrança recorrente conforme o
provedor.

O fim do trial não deve gerar cobranças duplicadas. A criação da
primeira cobrança deve usar uma chave idempotente baseada no tenant,
assinatura e período de cobrança. Se não houver meio de pagamento
válido, a assinatura deve entrar no fluxo de conversão/regularização
definido pela plataforma, sem fingir que houve pagamento.

#### Ciclo de vida conceitual

```text
Tenant criado
    ↓
Verificar elegibilidade do trial
    ├── Já utilizou trial → não conceder novo período gratuito
    └── Nunca utilizou → registrar concessão única
                            ↓
                   Subscription trialing
                            ↓
                Recursos conforme entitlements
                            ↓
                   Fim do trial (um mês)
                            ↓
             Solicitar primeira cobrança mensal
                  ├── Pagamento confirmado → active
                  ├── Pagamento pendente → aguardando confirmação
                  ├── Pagamento recusado → past_due / regularização
                  └── Sem meio de pagamento → conversão pendente
                            ↓
                    Renovações mensais
                            ↓
               Cancelamento/expiração/suspensão
```

Estados conceituais: - `trialing`: período gratuito em andamento. -
`active`: assinatura paga e vigente. - `past_due`: existe cobrança
vencida ou não regularizada. - `expired`: trial terminou sem conversão
ou assinatura terminou conforme a política aplicável. - `canceled`:
assinatura cancelada. - `suspended`: acesso suspenso por política
comercial ou administrativa.

A máquina de estados deve explicitar eventos e transições válidas. Uma
cobrança pendente não deve ser confundida com uma cobrança paga; se
necessário, manter o estado da cobrança separado do estado da
assinatura.

#### Política recomendada para falha de pagamento

- Definir período de carência configurável, por exemplo, de três a
  cinco dias.
- Durante a carência, informar claramente a pendência e permitir
  regularização.
- Ao fim da carência sem pagamento, aplicar restrição de acesso
  conforme política comercial explícita.
- Preservar os dados do tenant durante suspensão, inadimplência ou
  expiração.
- Não reativar a assinatura apenas por retorno do navegador; exigir
  confirmação confiável do provedor.

### 5.20 Reporting / Dashboard

**Responsabilidade:** consultas, indicadores e visões gerenciais.

Exemplos: - Vendas por período. - Produtos mais vendidos. - Margem e
rentabilidade, conforme permissões. - Estoque baixo. - Ordens em
andamento. - Custo estimado versus real. - Indicadores operacionais.

Regras: - Dashboard é uma camada de leitura; não é fonte oficial de
dados. - Começar com queries e projeções simples. - Não duplicar regras
de negócio dentro de gráficos. - Respeitar tenant, papel e sensibilidade
dos dados. - Evoluir para read models/materialized views quando volume
justificar.

---

## 6. Relações e limites entre contextos

Algumas distinções são fundamentais:

- **Catalog:** define produtos e variantes; não controla publicação ou
  saldo.
- **Storefront:** controla publicação e ordem na vitrine; não altera o
  cadastro-base do produto.
- **Content Management:** administra conteúdo institucional; não é
  responsável pelo catálogo.
- **Promotions:** define regras promocionais; não altera
  permanentemente o preço-base.
- **Materials:** define materiais; não controla saldo físico.
- **Procurement:** controla compras e recebimentos; não edita saldo
  diretamente.
- **Inventory:** controla saldos e movimentos; não define fichas
  técnicas.
- **Product Engineering:** define BOM e operações; não registra
  consumo físico.
- **Resources:** define recursos e taxas; não registra execução da
  ordem.
- **Production:** registra execução da fabricação; não é fonte única
  da política de custos.
- **Costing:** apura custos; não define preço de venda.
- **Pricing:** define preço comercial; não reescreve custo histórico.
- **Customers:** mantém perfil do cliente; não é dono do pedido.
- **Sales:** mantém pedido e checkout; não é dono dos pagamentos nem
  da expedição.
- **Tenant Payments:** gerencia pagamentos dos consumidores nos
  pedidos das lojas; não gerencia a mensalidade SaaS.
- **Platform Payments:** gerencia cobranças da assinatura mensal pagas
  pelos lojistas; não gerencia pagamentos dos pedidos.
- **Shipping:** gerencia expedição; não é dono do estoque.
- **SaaS Management:** gerencia planos, trial, assinatura e
  entitlements; não substitui a autorização de usuário.

### 6.1 Comunicação entre contextos

- Preferir chamadas diretas a casos de uso/ports para operações
  síncronas.
- Usar eventos para comunicar fatos relevantes e desacoplar reações.
- Criar contratos explícitos entre contextos.
- Não importar entidades internas de outro contexto para manipular
  seus dados.
- Não realizar joins arbitrários entre tabelas de contextos diferentes
  na lógica de negócio.
- Para relatórios, criar read models/projeções com ownership e
  atualização definidos.

Exemplo: Procurement confirma um recebimento; solicita ao Inventory o
registro da entrada. Não atualiza a tabela de saldo diretamente.

#### Integração entre SaaS Management e Platform Payments

A integração deve manter ownership explícito: - `SaaS Management`
solicita a criação/agendamento de uma cobrança quando o trial termina ou
quando chega uma renovação. - `Platform Payments` cria e acompanha a
cobrança junto ao provedor. - `Platform Payments` publica fatos como
`PlatformPaymentConfirmed`, `PlatformPaymentFailed` ou
`PlatformPaymentOverdue`, após validar e persistir o webhook. -
`SaaS Management` consome esses fatos e decide a transição da
assinatura. - A comunicação deve tolerar entrega duplicada, atraso e
reordenação de eventos. Usar identificadores idempotentes e transições
condicionais. - A assinatura não deve ser marcada como paga apenas
porque uma cobrança foi solicitada ou criada; somente após confirmação
confiável.

#### Integração entre Tenant Payments e provedores externos

- `Tenant Payments` mantém a conexão de cada tenant com seu provedor e
  traduz os casos de uso internos para as capacidades específicas do
  adaptador.
- O domínio não deve depender de tipos, SDKs ou modelos de API do Mercado
  Pago, Asaas ou outro provedor. Essas particularidades ficam na
  infraestrutura.
- O adaptador deve declarar/capabilizar diferenças relevantes, como
  OAuth, renovação de token, criação de cobrança, estorno, consulta,
  webhooks e métodos de pagamento. Não assumir paridade entre provedores.
- Callbacks OAuth e webhooks são endpoints distintos: o callback conclui
  ou falha a autorização da conta; o webhook comunica eventos financeiros.
- Associar cada callback/webhook à conexão e ao tenant corretos por
  identificadores validados no backend. Nunca confiar em `tenant_id`
  fornecido livremente pelo navegador ou pelo payload externo.
- Chamadas externas não devem ocorrer dentro de transações longas do
  PostgreSQL. Persistir a intenção/estado local, chamar o provedor e
  reconciliar o resultado com idempotência e tratamento de falhas.
- O checkout só pode oferecer um provedor quando houver uma conexão
  válida e habilitada para aquele tenant. A disponibilidade final de
  métodos depende da conta, país, configuração e capacidades liberadas
  pelo provedor.
- A plataforma não deve prometer que o lojista pode vender sem conta no
  provedor: no modelo escolhido, o lojista mantém sua própria conta e
  autoriza a integração. Um eventual modelo de subcontas/onboarding
  embarcado exigiria avaliação e aprovação específicas, e não é a
  premissa inicial.

### 6.2 Eventos e Outbox

Começar com eventos internos e uma tabela **Transactional Outbox** no
PostgreSQL.

- Gravar a alteração de negócio e o evento de outbox na mesma
  transação.
- Um processo separado publica/processa eventos pendentes.
- Consumidores devem ser idempotentes.
- Registrar tentativas, falhas e possibilidade de reprocessamento.
- Não introduzir RabbitMQ/Kafka antes de existir necessidade
  demonstrada.

Eventos possíveis: - `ProductPublished` - `PurchaseOrderReceived` -
`StockReserved` - `ProductionOrderCompleted` - `PaymentConfirmed` -
`OrderCancelled`

Nomes são exemplos; os contratos finais devem ser definidos com payload
versionado e sem expor detalhes internos desnecessários.

---

## 7. Regras transversais de negócio e integridade

### 7.1 Histórico e snapshots

Quando um evento comercial ou produtivo precisar ser auditável, guardar
os valores relevantes no momento da operação.

Exemplos: - Pedido: nome do produto, SKU, variante, preço, desconto,
quantidade e endereço de entrega. - Ordem de produção: versão da BOM,
quantidades planejadas, taxas aplicadas e especificação usada. -
Apuração: custo dos materiais, taxas de mão de obra/máquina e regra de
overhead usadas. - Promoção: desconto efetivamente aplicado e regra que
o originou.

Não recalcular documentos históricos com dados atuais de catálogo, preço
ou taxas.

### 7.2 Dinheiro, quantidades e unidades

- Dinheiro: decimal exato, moeda explícita e arredondamento
  documentado.
- Quantidades: precisão compatível com unidade e processo (ex.: metros
  fracionários).
- Conversões: explícitas e validadas.
- Evitar misturar unidades em uma mesma operação.
- Definir quando arredondar: item, componente, operação, documento ou
  contabilização.

### 7.3 Concorrência e idempotência

Operações críticas precisam resistir a requisições simultâneas ou
repetidas: - Reservar estoque. - Confirmar checkout. - Aplicar limite de
cupom. - Processar webhook. - Concluir ordem de produção. - Registrar
recebimento.

Usar transações, constraints, locks ou controle otimista conforme o
caso. Idempotência deve ter chave e escopo definidos; não basta ignorar
erros de duplicidade.

### 7.4 Auditoria

Manter histórico de ações relevantes: - Quem fez. - Quando fez. - Em
qual tenant. - Qual entidade foi afetada. - Qual operação ocorreu. -
Motivo, quando aplicável.

Não registrar senhas, tokens, dados completos de cartão ou segredos em
logs.

### 7.5 LGPD e segurança

- Coletar apenas dados pessoais necessários.
- Restringir acesso a dados de clientes e colaboradores.
- Definir política de retenção, correção e exclusão/anonimização
  conforme obrigações legais.
- Proteger credenciais e segredos fora do repositório.
- Validar entrada no backend.
- Aplicar autorização em cada caso de uso sensível.
- Usar TLS em produção.
- Não expor custos, margens, dados internos ou informações de outros
  tenants na API pública.

---

## 8. APIs e superfícies de aplicação

Separar contratos de leitura/escrita conforme o público.

### 8.1 API pública da loja

Exemplos de recursos: - Produtos e variantes publicados. - Categorias e
coleções visíveis. - Seções da homepage e banners ativos. - Páginas
publicadas. - Informações públicas da loja. - Carrinho, checkout e
consulta autorizada do pedido.

Não retornar: - Custo de produção. - Margem interna. - Fornecedores. -
Movimentos internos de estoque. - Dados administrativos não públicos.

### 8.2 API administrativa do tenant

Exemplos: - Catálogo e variantes. - Estoque, compras e fornecedores. -
Fichas técnicas e produção. - Custos e preços. - Pedidos e clientes. -
Conteúdo, vitrine e promoções. - Usuários, papéis e configurações.

Todas as rotas precisam de autenticação, tenant context e autorização.

A API da plataforma deve oferecer operações administrativas e de
autoatendimento para planos, assinatura, trial, histórico de cobranças e
regularização. Dados de `Platform Payments` não devem ser expostos nas
APIs públicas das lojas nem confundidos com pagamentos de pedidos.

### 8.3 API da plataforma

Separar a administração do SaaS da operação da loja: -
`/api/v1/admin/...` --- operação do tenant. - `/api/v1/platform/...` ---
administração da plataforma SaaS.

Os prefixos são uma convenção inicial; o importante é manter os limites
de autorização e responsabilidade.

---

## 9. Estrutura sugerida do repositório

A estrutura é uma referência inicial. Ajustar quando o código real
justificar, preservando os limites arquiteturais.

```text
repository/
├── backend/
│   ├── Cargo.toml
│   ├── migrations/
│   │   ├── identity/
│   │   ├── catalog/
│   │   ├── materials/
│   │   ├── inventory/
│   │   └── ...
│   ├── src/
│   │   ├── main.rs
│   │   ├── lib.rs
│   │   ├── bootstrap/
│   │   │   ├── mod.rs
│   │   │   ├── config.rs
│   │   │   ├── dependencies.rs
│   │   │   └── routes.rs
│   │   ├── shared/
│   │   │   ├── domain/
│   │   │   ├── application/
│   │   │   └── infrastructure/
│   │   ├── contexts/
│   │   │   ├── identity/
│   │   │   ├── catalog/
│   │   │   ├── storefront/
│   │   │   ├── content_management/
│   │   │   ├── promotions/
│   │   │   ├── materials/
│   │   │   ├── procurement/
│   │   │   ├── inventory/
│   │   │   ├── product_engineering/
│   │   │   ├── resources/
│   │   │   ├── production/
│   │   │   ├── costing/
│   │   │   ├── pricing/
│   │   │   ├── customers/
│   │   │   ├── sales/
│   │   │   ├── tenant_payments/
│   │   │   ├── platform_payments/
│   │   │   ├── shipping/
│   │   │   ├── saas_management/
│   │   │   └── reporting/
│   │   ├── infrastructure/
│   │   │   ├── database/
│   │   │   ├── event_bus/
│   │   │   ├── outbox/
│   │   │   ├── storage/
│   │   │   └── integrations/
│   │   └── presentation/
│   │       └── http/
│   │           ├── routes/
│   │           ├── handlers/
│   │           ├── dto/
│   │           ├── middleware/
│   │           ├── extractors/
│   │           └── responses/
│   └── tests/
│       ├── integration/
│       └── architecture/
├── frontend/
│   ├── apps/
│   │   ├── storefront/
│   │   ├── admin/
│   │   └── platform-admin/
│   └── packages/
│       ├── ui/
│       ├── api-client/
│       └── shared/
├── docs/
│   ├── architecture/
│   ├── decisions/
│   ├── domains/
│   └── runbooks/
└── README.md
```

### 9.1 Estrutura interna de um contexto

Exemplo ilustrativo para `catalog`:

```text
contexts/catalog/
├── domain/
│   ├── product/
│   │   ├── aggregate.rs
│   │   ├── entity.rs
│   │   ├── value_objects.rs
│   │   └── events.rs
│   ├── category/
│   ├── variant/
│   ├── errors.rs
│   └── services.rs
├── application/
│   ├── commands/
│   ├── queries/
│   ├── ports/
│   ├── use_cases/
│   └── dto.rs
└── infrastructure/
    ├── persistence/
    └── mappers.rs
```

A camada `presentation` pode ficar centralizada em `presentation/http`
para manter Axum fora dos contextos de domínio. Cada contexto fornece
seus casos de uso e contratos; os handlers apenas traduzem HTTP para
chamadas de aplicação.

---

## 10. Padrões de implementação

### 10.1 Handlers Axum

Handlers devem: - Extrair autenticação, tenant e DTO. - Validar formato
e campos de entrada. - Chamar um caso de uso. - Converter resultado/erro
em resposta HTTP.

Handlers não devem: - Conter regra de negócio. - Montar queries SQL. -
Alterar tabelas diretamente. - Calcular custo, preço, desconto ou
disponibilidade. - Decidir permissões apenas no frontend.

### 10.2 Casos de uso

Um caso de uso representa uma intenção de negócio, por exemplo: -
`CreateProduct` - `PublishProduct` - `ReceivePurchaseOrder` -
`ReserveStock` - `CompleteProductionOrder` -
`CalculateActualProductionCost`

Cada caso de uso deve: 1. Receber dados de entrada explícitos. 2. Obter
contexto de usuário/tenant quando necessário. 3. Verificar autorização. 4. Carregar agregados por portas. 5. Executar regras do domínio. 6.
Persistir alterações em transação. 7. Publicar eventos/outbox quando
aplicável. 8. Retornar um resultado de aplicação, não um objeto HTTP.

### 10.3 Repositórios e transações

- Repositórios devem representar necessidades reais do
  domínio/aplicação.
- Não criar um `GenericRepository<T>` universal como padrão.
- Evitar expor modelos SQLx para o domínio.
- Mapear entre registros de persistência e objetos de domínio.
- Definir uma porta de Unit of Work/transaction boundary quando um
  caso de uso precisar coordenar múltiplos repositórios.
- Não expor `sqlx::Transaction` para o domínio ou para casos de uso.
- Manter a transação tão curta quanto possível.
- Não fazer chamadas lentas a serviços externos dentro de uma
  transação de banco.

### 10.4 DTOs e modelos de domínio

- DTO é formato de entrada/saída da API.
- Modelo de persistência é formato do banco.
- Modelo de domínio representa conceitos e invariantes.
- Não usar a mesma struct para os três propósitos por conveniência.
- Não serializar agregados diretamente como resposta pública.

### 10.5 Erros

Definir erros por contexto e mapear para erros de aplicação/API.
Diferenciar: - Erros de validação. - Recurso não encontrado. - Conflito
de estado. - Falta de autorização. - Falta de autenticação. - Falha de
dependência externa. - Falha inesperada.

Não vazar SQL, stack trace, segredo ou detalhes internos ao cliente.

---

## 11. Banco de dados e organização por contexto

Schemas PostgreSQL separados por contexto podem ajudar a explicitar
ownership:

```text
identity
catalog
storefront
content
promotions
materials
procurement
inventory
engineering
resources
production
costing
pricing
customers
sales
payments
shipping
saas
reporting
```

Essa separação é uma convenção de organização, não uma autorização para
dependências cruzadas arbitrárias.

Regras: - Cada contexto é dono das tabelas que altera. - FKs entre
contextos devem ser deliberadas e representar relações estáveis;
preferir IDs e contratos quando a relação não exigir integridade
referencial direta. - Não compartilhar tabelas para evitar implementar
uma API interna. - Queries de leitura cruzada devem ser projeções
explícitas ou consultas de reporting, com responsabilidade definida. -
Migrações devem ser revisáveis, pequenas e compatíveis com o processo de
deploy.

---

## 12. Testes e qualidade

### 12.1 Testes unitários de domínio

Priorizar: - Invariantes de agregados. - Transições de estado. - Cálculo
de custos e preços. - Conversões de unidades. - Regras de promoção. -
Cálculo de disponibilidade. - Elegibilidade e limites de planos.

Testes de domínio devem ser rápidos e não depender de banco ou rede.

### 12.2 Testes de aplicação

Testar casos de uso com portas substituídas por doubles/fakes quando
apropriado: - Sequência de operações. - Autorização. - Transações. -
Publicação de eventos. - Idempotência.

### 12.3 Testes de integração

Usar PostgreSQL real em ambiente de teste para validar: - Repositórios e
queries. - Constraints e FKs. - Migrations. - Transações e
concorrência. - Isolamento entre tenants. - Outbox e consumidores.

### 12.4 Testes arquiteturais

Criar verificações para impedir: - Domain importando Axum/SQLx. -
Contexto acessando infraestrutura/tabelas internas de outro contexto. -
Handler contendo lógica de negócio. - Dependências circulares entre
contextos. - Uso de tipos HTTP em casos de uso.

### 12.5 Critérios mínimos de qualidade

Uma funcionalidade não está concluída apenas porque compila. Deve
incluir, conforme aplicável: - Regras e invariantes. - Autorização e
tenant isolation. - Persistência e migração. - Testes. - Tratamento de
erros. - Logs/observabilidade sem dados sensíveis. - Documentação de
contrato. - Idempotência e concorrência para operações críticas.

---

## 13. Segurança, permissões e papéis

Separar três conceitos:

1.  **Autenticação:** quem é o usuário?
2.  **Autorização:** o que esse usuário pode fazer neste tenant?
3.  **Entitlement SaaS:** o plano/assinatura permite esse recurso?

Uma operação pode exigir as três verificações.

Exemplos de permissões: - `catalog.products.read` -
`catalog.products.write` - `inventory.stock.adjust` -
`production.orders.complete` - `costing.read` -
`sales.orders.manage` - `storefront.publish`

Papéis padrão podem ser oferecidos como conveniência, mas a autorização
deve ser baseada em permissões verificáveis. Acesso a custos e margens
pode exigir permissão específica.

---

## 14. Estratégia de entrega por fases

As fases são uma ordem sugerida. Antes de cada fase, detalhar os casos
de uso e invariantes; não implementar todos os contextos de uma vez.

### Fase 0 --- Fundação

- Workspace e estrutura do backend.
- Configuração e carregamento seguro de ambiente.
- Axum, PostgreSQL e SQLx.
- Migrations e health checks.
- Tratamento de erros.
- Logging/tracing.
- Testes automatizados e CI.
- Identity, Tenant e Membership mínimos.
- Middleware/contexto de tenant.
- Regras e testes de isolamento multi-tenant.
- Documentação de decisões arquiteturais.

**Resultado:** base segura para desenvolver funcionalidades sem refazer
a fundação.

### Fase 1 --- Catálogo e loja pública mínima

- Catalog: produtos, variantes, categorias e mídia.
- Storefront: publicação, coleções e homepage.
- Content Management: informações da loja, banners e páginas.
- API pública da loja.
- APIs administrativas mínimas para manter catálogo e conteúdo; o frontend será planejado separadamente após as entregas de backend.

**Resultado:** uma loja pode cadastrar e publicar produtos e apresentar
uma vitrine funcional.

### Fase 2 --- Comercial

- Pricing.
- Promotions e cupons.
- Customers.
- Sales: carrinho, checkout e pedidos.
- Reservas de estoque (com Inventory mínimo).
- Checkout e pedidos são entregues sem integração de pagamento; gateway fica para a terceira parte do backend.
- Shipping e expedição básica.
- APIs administrativas de pedidos e clientes.
- Reporting/Dashboard mínimo: consultas agregadas para vendas, pedidos e produtos mais vendidos, sem gráficos no backend.

**Resultado:** fluxo de compra de ponta a ponta.

### Fase 3 --- Materiais, compras e estoque

- Materials e unidades/conversões.
- Suppliers e Procurement.
- Recebimentos parciais.
- Inventory completo, movimentos, locais e reservas.
- Custo de aquisição e custo médio ponderado móvel.
- Alertas e consultas de estoque.

**Resultado:** controle operacional dos insumos e produtos acabados.

### Fase 4 --- Engenharia e produção

- Product Engineering: BOM versionada e operações.
- Resources: colaboradores, centros e máquinas.
- Production: ordens, consumo, apontamentos e perdas.
- Entrada de produtos acabados no estoque.
- Fluxo de produção completo.

**Resultado:** operação de fabricação rastreável.

### Fase 5 --- Custos e inteligência operacional

- Costing: estimado versus real.
- Materiais, mão de obra, máquinas, overhead e embalagem.
- Políticas de rateio.
- Snapshots e histórico.
- Relatórios de produção, custos, estoque e vendas.
- Dashboards gerenciais.

**Resultado:** visão confiável do custo e desempenho operacional.

### Fase 6 --- SaaS e expansão

- SaaS Management: planos, trial único por tenant e assinaturas
  mensais.
- Platform Payments: cobrança da mensalidade, tentativas e webhooks.
- Entitlements e limites de uso.
- Política de conversão do trial, carência, inadimplência e
  cancelamento.
- Onboarding de tenants e prevenção de concessão repetida de trial.
- Domínios personalizados e configurações por tenant.
- Ferramentas de suporte e administração da plataforma.
- Capacidades específicas de outros segmentos, quando validadas.

**Resultado:** plataforma SaaS operável com múltiplos clientes e caminho
de expansão.

> A ordem pode ser ajustada conforme o MVP comercial. A capacidade de
> publicar a loja deve chegar cedo; manufatura detalhada pode ser
> entregue depois, sem comprometer a arquitetura.

### 14.1 Definição do MVP do backend

O desenvolvimento do backend do MVP será feito em três entregas
sequenciais. O frontend não faz parte deste plano; após o aceite de cada
entrega, o respectivo frontend poderá ser planejado separadamente.

1. **Operação administrativa:** infraestrutura local preparada para
   configuração de staging/produção; autenticação/autorização e tenant
   isolation; produtos, categorias, variantes, preços e estoque; matérias-
   primas, unidades, fornecedores, compras e recebimentos; cadastro
   administrativo de cupons e clientes; notificações internas; APIs e
   documentação dos recursos administrativos.
2. **Loja pública e vendas sem gateway:** gestão/publicação de banners,
   páginas, seções, coleções e conteúdo; APIs públicas para vitrine,
   produtos, preços e disponibilidade; autenticação de consumidores;
   carrinho, validação/resgate de cupons, tarifa e estimativa de frete,
   checkout e pedidos sem chamada de pagamento; APIs administrativas de
   pedidos e indicadores de vendas.
3. **Pagamentos e integrações externas:** conexão de conta do tenant,
   gateway inicial Mercado Pago sujeito a capacidades/aprovação oficiais,
   cobranças, consulta, webhooks, cancelamentos/estornos e serviços
   adicionais aprovados, mantendo portas/adaptadores agnósticos a gateway.

As três entregas são backend/API, com sessões diárias pequenas, gates,
testes e handoffs definidos nos documentos [Parte 1 — Operação
Administrativa](backend_parte_1_admin.md), [Parte 2 — Loja Pública e
Vendas](backend_parte_2_loja.md) e [Parte 3 — Pagamentos e
Integrações](backend_parte_3_integracoes.md).

Regras comuns: PostgreSQL compartilhado com isolamento por tenant desde
o início; domínio sem dependência de framework, SQL ou SDK de provedor;
OpenAPI; migrations versionadas; execução local reproduzível; configuração
segregada para staging/produção; logs sem segredos; testes de domínio,
aplicação e integração. SaaS Management e Platform Payments (assinatura
da plataforma), comissão/split, emissão fiscal e deploy cloud
específico não fazem parte deste MVP. Produção e custeio industrial
(Fases 4 e 5) foram antecipados para a Parte 1, Ciclos 16 a 22
(ADR-017), e a Parte 2 só começa depois do gate do Ciclo 22. Integração
direta com transportadora depende de decisão e provedor aprovados.

O gateway é deliberadamente a terceira entrega. As Partes 1 e 2 devem
funcionar e ser testáveis sem credenciais externas. Antes da integração
real, verificar documentação, sandbox, OAuth/contas conectadas e aprovação
do Mercado Pago. Se o modelo não estiver disponível, parar nesse gate e
pedir decisão; não simular OAuth, não substituir por API key sem aprovação
explícita e não tratar o retorno do navegador como pagamento confirmado.

---

## 15. Diretrizes obrigatórias para agentes de IA

Estas regras devem ser tratadas como instruções de trabalho para
qualquer agente que leia ou altere o repositório.

### 15.1 Antes de implementar

1.  Leia este documento e as decisões arquiteturais existentes.
2.  Identifique o Bounded Context responsável pela funcionalidade.
3.  Verifique se já existe entidade, caso de uso, porta ou convenção
    equivalente.
4.  Descreva brevemente a mudança proposta e os módulos afetados.
5.  Identifique invariantes, autorização, tenant scope, transação e
    efeitos colaterais.
6.  Se uma regra de negócio estiver ambígua, não invente uma política
    silenciosamente: registre a dúvida e proponha alternativas.

### 15.2 Durante a implementação

- Respeite as camadas e a direção das dependências.
- Coloque regra de negócio no domínio ou no caso de uso apropriado,
  nunca no handler.
- Mantenha ownership de dados por contexto.
- Não acesse tabelas de outro contexto diretamente.
- Não confie em `tenant_id` fornecido pelo cliente.
- Não exponha SQLx, Axum ou tipos HTTP no domínio.
- Não introduza microserviços, brokers ou abstrações genéricas sem
  justificativa.
- Não altere contratos existentes sem avaliar compatibilidade.
- Não faça refatorações amplas não relacionadas à tarefa.
- Não remova testes para fazer a implementação passar.
- Não use `unwrap()`/`expect()` em caminhos de execução que podem
  falhar por entrada, banco ou rede.
- Não use ponto flutuante para dinheiro.
- Não recalcule ou sobrescreva snapshots históricos.
- Não crie campos JSON genéricos para evitar modelar conceitos
  importantes.
- Não coloque lógica específica de moda no núcleo genérico sem
  justificativa de domínio.

### 15.3 Ao finalizar

O agente deve informar: - O que foi implementado. - Quais contextos e
camadas foram alterados. - Quais migrations foram criadas. - Quais
regras de negócio foram implementadas. - Quais testes foram adicionados
e seus resultados. - Quais decisões ou dúvidas ficaram pendentes. -
Riscos, limitações e próximos passos.

### 15.4 Checklist de revisão

- [ ] A responsabilidade está no contexto correto?
- [ ] As dependências respeitam Clean Architecture?
- [ ] As regras estão protegidas no backend?
- [ ] O tenant é resolvido e validado com segurança?
- [ ] A autorização foi verificada?
- [ ] O plano SaaS/entitlement foi verificado quando aplicável?
- [ ] A integridade é protegida por transação/constraints?
- [ ] Há idempotência para operações repetíveis?
- [ ] Há proteção contra concorrência onde necessário?
- [ ] O histórico/snapshot foi preservado?
- [ ] Os erros são tratados sem vazar detalhes?
- [ ] Existem testes adequados?
- [ ] A documentação/contrato foi atualizada?

---

## 16. Decisões que devem ser registradas (ADRs)

Manter decisões arquiteturais importantes em `docs/decisions/`, usando
um formato simples:

```text
# ADR-NNN: Título
## Status
Proposed | Accepted | Superseded

## Contexto
Qual problema ou decisão precisa ser resolvida?

## Decisão
O que foi escolhido?

## Consequências
Benefícios, custos, limitações e impactos.

## Alternativas consideradas
Quais opções foram avaliadas e por que não foram escolhidas?
```

Decisões que provavelmente merecem ADR: - Estratégia de autenticação e
sessão. - Estratégia multi-tenant e RLS. - Política de unicidade de
SKU. - Estratégia de estoque e custo médio. - Política de arredondamento
e precisão. - Rateio de overhead. - Máquina de estados de pedidos e
produção. - Estratégia de eventos e outbox. - Storage de arquivos. -
Permissões e entitlements. - Política de exclusão/anonimização de dados
pessoais.

---

## 17. Glossário inicial

Termo Significado

---

Tenant Empresa/loja cliente da plataforma
Membership Vínculo de um usuário com um tenant
Bounded Context Fronteira de um modelo de domínio
Aggregate Unidade de consistência do domínio
SKU Código de identificação comercial/estoque
Variant Configuração específica vendável/estocável de um produto
BOM Bill of Materials; ficha/lista de materiais
Routing Sequência de operações de fabricação
Stock Movement Registro de entrada, saída, transferência ou ajuste
Reservation Compromisso temporário de quantidade disponível
Overhead Custos indiretos apropriados à produção
Snapshot Cópia histórica dos valores usados em uma operação
Entitlement Capacidade ou limite permitido pelo plano SaaS
Trial Período gratuito de avaliação antes da primeira cobrança
Platform Payments Cobranças da assinatura SaaS pagas pelo lojista
Tenant Payments Pagamentos dos consumidores nas lojas dos tenants
Outbox Registro transacional de eventos a publicar/processar

---

## 18. Princípios finais

1.  **Modelar o negócio antes de modelar tabelas.**
2.  **Cada contexto é dono de suas regras e de seus dados.**
3.  **O domínio não depende da infraestrutura.**
4.  **O backend é a autoridade para segurança e regras comerciais.**
5.  **Tenant isolation é requisito estrutural, não um filtro opcional.**
6.  **Histórico financeiro e produtivo precisa ser reproduzível e
    auditável.**
7.  **Estoque é movimento e rastreabilidade, não apenas um número
    editável.**
8.  **Custo e preço são conceitos diferentes.**
9.  **Produto, variante, publicação e estoque são conceitos
    diferentes.**
10. **Começar simples, mas com limites claros.**
11. **Não antecipar microserviços; preservar a possibilidade de extração
    futura.**
12. **A especialização em moda deve viver nos módulos e capacidades
    apropriados, sem contaminar o núcleo SaaS.**

Este documento é uma base viva. Quando uma decisão real de implementação
alterar uma premissa, atualizar o documento e registrar a decisão
relevante em um ADR. O objetivo não é seguir uma arquitetura de forma
dogmática, mas manter o sistema coeso, seguro, testável e evolutivo à
medida que o produto cresce.
