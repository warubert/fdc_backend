# ADR-021: Product Engineering — ficha técnica e roteiro versionados por variante

## Status

**Substituído pelo [ADR-027](ADR-027-simplificacao-do-modelo.md) em 26/12/2026.** O escopo descrito aqui foi removido do sistema; o texto abaixo fica como histórico.

Accepted. Complementa o [ADR-003](ADR-003-autorizacao-equipe-auditoria.md) com
as permissões `engineering.read` e `engineering.manage` e decide as permissões
de ficha técnica deixadas em aberto pelo
[ADR-017](ADR-017-escopo-industrial-parte-1.md). Faz parte do escopo industrial
da Parte 1 (Ciclo 18, P1-85 a P1-89).

## Contexto

O ADR-017 define o contexto **Product Engineering** (arquitetura §5.9) como
dono da ficha técnica e do roteiro por variante, versionados. O Ciclo 16 deu
custo médio aos materiais ([ADR-018](ADR-018-valorizacao-estoque.md)) e o
Ciclo 17 criou centros de trabalho, máquinas e taxas
([ADR-019](ADR-019-recursos-produtivos.md)). Este ciclo define **o que** uma
unidade de cada variante consome e **como** ela é fabricada. O custo estimado e
o custo padrão (Ciclo 19) usarão a versão vigente; a ordem de produção
(Ciclo 20) referenciará a versão aprovada exata que vai fabricar.

Este ciclo não calcula custo, não cria ordens de produção, não reserva nem
movimenta estoque e não muda o fato de uma variante poder ser vendida sem ficha
técnica.

As decisões de produto vêm da sessão de clarificação de 2026-12-16
(`specs/003-bom-routing-versions/spec.md`); as decisões técnicas, do
`research.md` (R1 a R18) e do `decisoes-autonomas.md` da mesma pasta.

## Decisões

### Versão da especificação de fabricação

- Cada variante do Catalog pode ter zero ou mais **versões**. Cada versão
  contém **juntos** a ficha técnica (itens) e o roteiro (operações): aprovar a
  versão aprova os dois, e custo e ordem de produção referenciam uma única
  versão. Mudar só o roteiro cria uma revisão inteira.
- O número da versão é sequencial por variante, começa em 1 e nunca é
  reaproveitado, nem o de um rascunho excluído. Um cabeçalho por variante
  (`engineering_variant_specifications`) guarda o próximo número e é a linha
  travada para serializar as transições da variante.
- Estados: `draft` (rascunho) → `approved` (aprovada, a vigente) → `obsolete`
  (obsoleta). Nenhuma outra transição é permitida (`invalid_transition`).
- Uma variante tem **no máximo uma versão vigente e no máximo um rascunho
  aberto**, garantidos por índices únicos parciais no banco mesmo sob
  concorrência.
- Aprovar um rascunho torna a vigente anterior `obsolete` na mesma transação,
  antes de aprovar o novo.
- **Versão aprovada ou obsoleta é imutável**: itens, operações, observação e
  número de edição não mudam, nem por operação direta no banco. Gatilhos
  recusam alterar versão fora de rascunho, seus itens e operações, recusam
  excluir versão que não seja rascunho e só permitem as transições
  `draft → approved` e `approved → obsolete`. A remoção do tenant inteiro
  continua apagando em cascata. Mudanças criam uma **nova revisão**.
- Operações sobre versões: criar rascunho vazio; criar **revisão** (rascunho
  com cópia de itens e operações) a partir de qualquer versão da mesma
  variante; **copiar** qualquer versão para outra variante da mesma loja (de
  qualquer produto); editar rascunho; excluir rascunho; aprovar; tornar
  obsoleta. Versões aprovadas e obsoletas nunca são excluídas.
- A versão registra a origem (`empty`, `revision` ou `copy`) e a versão de
  origem. Se a origem for um rascunho de outra variante excluído depois, a
  referência à origem fica nula e a origem continua `copy` (única alteração
  permitida numa versão aprovada ou obsoleta).
- A versão guarda autor e instante de criação, aprovação e obsolescência, e uma
  observação opcional (até 1.000 caracteres).
- Não há aprovação em duas etapas (revisor diferente do autor): quem pode gerir
  aprova.

### Itens da ficha técnica

- Cada item tem material da loja, **tipo** (`direct_material`, material direto,
  ou `packaging`, embalagem de fabricação), quantidade por **uma unidade** da
  variante, unidade, quantidade equivalente na unidade-base do material e
  **perda planejada**. Os itens mantêm a ordem em que foram informados.
- O mesmo material não se repete na mesma versão.
- A quantidade é decimal exato, maior que zero, com no máximo **6 casas** e
  nunca arredondada ([ADR-007](ADR-007-materias-primas-e-unidades.md)). A
  unidade precisa ser a unidade-base do material ou uma conversão habilitada
  para ele (`unit_not_allowed`). A quantidade é normalizada na unidade-base
  pelo domínio do Materials, sem arredondar; se a conversão exigir mais de 6
  casas, o item é recusado (`quantity_precision`).
- A perda planejada é um **percentual sobre a quantidade líquida**, de 0
  (inclusive) a 100 (exclusive), com até 4 casas, sem arredondar. A
  **necessidade bruta** é derivada (quantidade-base × (1 + perda/100)), exibida
  na resposta e nunca informada pelo cliente nem persistida.
- Não há rendimento ou lote base diferente de 1 neste ciclo.

### Roteiro

- Cada operação tem sequência (inteiro de 1 a 9.999, única na versão, não
  precisa ser contígua), nome (1 a 100 caracteres, sem espaços nas pontas nem
  caracteres de controle), centro de trabalho obrigatório, máquina opcional,
  tempo de preparação por lote e tempo por unidade.
- Os tempos são em **minutos**, decimais exatos, não negativos, com até 6
  casas, sem arredondar; ao menos um dos dois é maior que zero. As taxas do
  Resources são por hora; a conversão é responsabilidade do Costing (Ciclo 19).
- A máquina, quando informada, deve pertencer ao centro da operação
  (`machine_work_center_mismatch`). A verificação é feita pelo adapter do
  Resources ao salvar uma máquina nova ou trocada e ao aprovar; não há FK
  máquina-centro, para não impedir a troca de centro da máquina permitida pelo
  ADR-019. Uma versão aprovada não muda se a máquina mudar de centro depois.
- As operações são apresentadas em ordem crescente de sequência.

### Limites

- Até 200 itens e 100 operações por versão (`too_many_entries`).
- A lista de versões de uma variante é paginada como as demais listas
  administrativas (`limit` padrão 25, máximo 100; `offset` máximo 10.000),
  ordenada pelo número da versão.

### Referências, inativos e variante arquivada

- Product Engineering lê variantes do Catalog, materiais e conversões do
  Materials e centros e máquinas do Resources **somente por adapters dos
  contextos donos** (`variant_status_on_connection`,
  `material_unit_profile_on_connection`, `work_center_status_on_connection`,
  `machine_profile_on_connection`), na mesma transação e com `FOR SHARE`, para
  que uma inativação concorrente espere o commit. Nunca lê nem escreve tabelas
  privadas desses contextos.
- FKs compostas por tenant para variante, material, conversão, centro de
  trabalho e máquina impedem referências de outra loja e impedem remover uma
  referência usada por qualquer versão (`RESTRICT`; as FKs para material e
  conversão passaram a `NO ACTION` na migration 0024, que mantém a recusa da
  remoção isolada e permite a remoção do tenant inteiro em cascata). A remoção de uma
  conversão em uso responde `409` pelo contrato já existente do Materials.
- Salvar um rascunho recusa material, centro ou máquina inativo **somente
  quando a referência é nova ou trocada** em relação ao conteúdo atual do
  rascunho (`inactive_reference`). Criar revisão ou cópia duplica o conteúdo
  como está, sem verificar se as referências continuam ativas.
- **Aprovar** exige ao menos um item e uma operação
  (`incomplete_specification`), variante não arquivada, todas as referências
  ativas, cada unidade ainda permitida e cada máquina no centro da sua
  operação, tudo verificado no momento da aprovação.
- Referências que ficam inativas depois da aprovação não alteram a versão
  aprovada, que continua vigente.
- **Variante arquivada** ([ADR-004](ADR-004-politicas-catalogo.md)) não recebe
  rascunho novo, revisão, cópia como destino nem aprovação
  (`archived_variant`). Suas versões continuam consultáveis, um rascunho já
  existente pode ser editado ou excluído e a vigente pode ser tornada obsoleta.
- **Variante sem ficha técnica continua vendável**: pode ser cadastrada,
  precificada, estocada e ativada como hoje; nenhum fluxo existente passa a
  exigir ficha.

### Embalagem

- A **embalagem de fabricação** (etiqueta, tag, saquinho que faz parte do
  produto fabricado) é cadastrada como material e entra na ficha como item do
  tipo `packaging`. O mesmo material pode ter tipos diferentes em fichas
  diferentes; o cadastro do Materials não muda.
- A **embalagem de expedição** (caixa de envio, envelope de transporte) fica
  fora da ficha técnica.

### Concorrência e idempotência

- Criar, excluir rascunho, aprovar e tornar obsoleta travam a linha do
  cabeçalho da variante com `SELECT ... FOR UPDATE` (o cabeçalho é criado com
  `INSERT ... ON CONFLICT DO NOTHING` antes do lock). As regras de estado rodam
  sob esse lock, dentro do repositório, chamando as funções puras do domínio.
  Os índices únicos parciais são a defesa final; um conflito nunca vira erro
  interno.
- Editar um rascunho substitui por inteiro observação, itens e operações e
  exige o **número de edição** (`revision`) lido; sucesso o incrementa. A
  aprovação também exige o `revision` atual, para aprovar exatamente o conteúdo
  lido. Número desatualizado responde `stale_revision`; repetir uma edição já
  aplicada também responde `stale_revision`, e o cliente relê o rascunho.
- A criação de versão exige o cabeçalho `Idempotency-Key` (UUID), única por
  loja e guardada numa tabela própria para continuar consumida mesmo depois de
  o rascunho ser excluído. Mesma chave e mesmo pedido devolvem a versão criada
  originalmente (`201`, sem nova auditoria); pedido diferente, ou chave cuja
  versão foi excluída, responde `idempotency_key_reused`. A chave é verificada
  antes das demais regras.
- Aprovar uma versão já aprovada ou tornar obsoleta uma já obsoleta é
  idempotente: devolve a versão sem nova gravação nem auditoria.

### Permissões e papéis

- Permissões novas: `engineering.read` (consultar versões, itens e operações)
  e `engineering.manage` (criar, editar, excluir rascunho, revisar, copiar,
  aprovar e tornar obsoleta).
- `owner`, `administrator` e `production_manager` recebem ambas; `auditor`
  recebe só `engineering.read`; nenhum outro papel recebe.
  `catalog.products.*`, `materials.*` e `resources.*` não autorizam ficha
  técnica.
- Como no ADR-003, papéis e permissões são definidos no código. Toda operação
  usa a loja autorizada pela sessão; `tenant_id` do cliente é ignorado e
  recurso de outra loja (variante, versão, versão de origem, material, centro,
  máquina) responde como inexistente (`404`). Não há rota pública.
- Respostas de ficha e roteiro não trazem custo, valor de estoque nem taxa.

### Auditoria

- Criação, revisão, cópia, alteração, exclusão de rascunho, aprovação e
  obsolescência geram evento na mesma transação, pelo adapter
  `record_audit_event_on_connection` do Identity: ações
  `engineering.specification_version.created`, `.revised`, `.copied`,
  `.updated`, `.deleted`, `.approved` e `.obsoleted`, tipo de entidade
  `specification_version`. A obsolescência automática da vigente anterior na
  aprovação também gera `.obsoleted`. Repetições idempotentes não auditam.

### Contrato HTTP

- Rotas em `/api/v1/admin/engineering`, documentadas em
  `docs/openapi-admin-engineering.yaml`. Decimais trafegam como texto JSON.
- Ordem de verificação: `401` → `403` → `422` de formato → chave de
  idempotência → `404` → regras (`409`/`422`). Códigos refinados
  ([ADR-016](ADR-016-codigos-de-erro-refinados-e-categorias-do-produto.md)):
  `422` `duplicate_material`, `duplicate_sequence`, `quantity_precision`,
  `too_many_entries`; `409` `draft_already_exists`, `invalid_transition`,
  `stale_revision`, `inactive_reference`, `archived_variant`,
  `unit_not_allowed`, `machine_work_center_mismatch`,
  `incomplete_specification`, `idempotency_key_reused`.

### Fora do escopo

Custo estimado e padrão (Ciclo 19); ordens de produção e reservas (Ciclo 20);
consumo e apontamentos; subconjuntos e fichas aninhadas (uma ficha
referenciando outra ficha ou variante); subprodutos; rendimento diferente de
uma unidade; aprovação em duas etapas; MRP e sugestão de compra; capacidade
finita; facção/terceirização; lote e série; fiscal (ADR-017); embalagem de
expedição.

## Consequências

- O Costing e o Production leem a versão vigente ou uma versão aprovada exata,
  imutável, sem acessar tabelas de Product Engineering diretamente.
- Materiais, conversões, centros e máquinas usados por qualquer versão não podem
  ser removidos; inativá-los continua possível e só afeta novas referências e
  aprovações.
- Revisões e cópias podem conter referências inativas até serem corrigidas; a
  aprovação impede que cheguem a uma versão vigente.

## Alternativas consideradas

- **Versões separadas de ficha e de roteiro**: rejeitada no clarify; custo e
  ordem precisariam combinar duas versões independentes.
- **Perda planejada como quantidade absoluta ou fator multiplicador**:
  rejeitadas no clarify; o percentual sobre a quantidade líquida é o termo usado
  na operação e mantém a necessidade bruta derivada.
- **Flag de embalagem no cadastro do Materials**: rejeitada no clarify; o mesmo
  material pode ser material direto numa ficha e embalagem em outra.
- **Reaproveitar permissões de Catalog, Materials ou Resources**: rejeitada no
  clarify; mistura capacidades de contextos diferentes.
- **Tempos em horas ou segundos**: rejeitados no clarify; minutos com 6 casas
  são legíveis e exatos.
- **`MAX(version_number) + 1` sem cabeçalho**: rejeitada; reaproveitaria o
  número de um rascunho excluído e não teria uma linha única para travar.
- **Isolamento `SERIALIZABLE` ou advisory lock**: rejeitados; fora da convenção
  do projeto (lock de linha como no ADR-019).
- **Edição por item/operação**: rejeitada; mais rotas e estados parciais. A
  substituição integral com `revision` é atômica.
- **Chave de idempotência guardada só na versão**: rejeitada; seria liberada ao
  excluir o rascunho.
- **Verificar referências ativas na revisão e na cópia**: rejeitada; impediria
  copiar uma ficha com um material recém-inativado para trocá-lo depois.
- **FK composta máquina-centro**: rejeitada; impediria a troca de centro da
  máquina.
- **Validar as referências na aplicação antes da transação**: rejeitada; abriria
  uma janela de corrida com inativações concorrentes.
- **Persistir a necessidade bruta**: rejeitada; é dado derivado.
