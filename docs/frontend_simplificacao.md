# Mudanças de API para o frontend Admin: simplificação do modelo

Este documento lista o que o frontend Admin precisa mudar para acompanhar a
simplificação do backend ([ADR-027](decisions/ADR-027-simplificacao-do-modelo.md)).
**Status:** completo. Os ciclos R1 a R8 do [plano](plano_simplificacao.md) estão
entregues. Todas as rotas continuam sob `/api/v1` e com as mesmas regras de
sessão, tenant e erros.

| Contrato | Versão | Mudança principal |
| --- | --- | --- |
| `openapi-admin-catalog.yaml` | 2.4.0 | Preço no produto e na variante, estoque na variante, materiais e custos, fotos da variante e foto do produto |
| `openapi-admin-inventory.yaml` | 3.1.0 | Sem valorização; estoque da variante pela quantidade desejada |
| `openapi-admin-materials.yaml` | 3.1.0 | Custo unitário e foto opcional do material |
| `openapi-admin-procurement.yaml` | 1.2.0 | Sem mudança de campos |
| `openapi-admin-identity.yaml` | 2.0.0 | Sem o papel `production_manager` |

## Resumo do novo modelo

- **Produto:** nome, descrição, preço, categorias e variantes (R3) e uma foto
  opcional (R8).
- **Variante:** nome, opções, SKU, preço próprio opcional (R3), estoque (R4),
  lista de materiais, custo de mão de obra, custo de máquina e percentual de
  perda (R5) e fotos (R6). O backend calcula o custo total e a margem.
- **Material:** custo unitário vindo da última compra ou editado à mão (R2) e
  uma foto opcional (R8).
- **Pedido:** ainda não existe no backend. Ele virá com a loja (Parte 2): um
  pedido com vários itens, cada um com produto, variante, quantidade e
  snapshot do preço.

## Telas a criar ou ajustar

- **Produto:** formulário com nome, descrição e preço. O `PUT` substitui tudo.
  Foto opcional do produto com envio, troca e remoção.
- **Variante:** formulário com nome, SKU, opções e preço próprio opcional.
  Mostre `effective_price` como o preço de venda.
- **Estoque da variante:** campo de quantidade com histórico. Ele grava com
  `PUT /admin/inventory/variants/{id}/stock` e `Idempotency-Key`, e só aparece
  editável com `inventory.stock.adjust`.
- **Custos da variante:** aba com materiais e quantidades, mão de obra,
  máquina e perda. Mostre o custo calculado, a margem e o aviso de material
  sem custo.
- **Fotos da variante:** galeria com envio, ordem (a primeira é a
  principal) e remoção.
- **Material:** campo de custo unitário, com o aviso de que o próximo
  recebimento o substitui, e foto opcional com envio, troca e remoção.
- **Remover:** as telas da tabela abaixo e o papel `production_manager`.

## Telas e funcionalidades a remover

Estas áreas deixaram de existir no backend. As rotas respondem `404`.

| Área | Rotas removidas |
| --- | --- |
| Recursos produtivos (centros, máquinas, funções, colaboradores, taxas) | `/api/v1/admin/resources/**` |
| Ficha técnica e roteiro | `/api/v1/admin/engineering/**` |
| Custos (estimado, padrão, real, overhead, relatórios de custo) | `/api/v1/admin/costing/**` |
| Ordens de produção, apontamentos, entregas e relatório de produção | `/api/v1/admin/production/**` |
| Disponibilidade de material (saldo − reservas) | `GET /api/v1/admin/inventory/materials/{material_id}/availability` |
| Preço por variante (tela ou campo que lia e gravava o preço da variante em rota própria) | `GET` e `PUT /api/v1/admin/catalog/variants/{variant_id}/price` |
| Valorização do estoque (lista valorizada, valor e custo médio do item, histórico valorizado, valorização do saldo existente, reavaliação) | `GET /api/v1/admin/inventory/valuation`; `GET /api/v1/admin/inventory/{variants\|materials}/{id}/valuation` e `.../valuation/entries`; `POST /api/v1/admin/inventory/{variants\|materials}/{id}/opening-valuation` e `.../revaluations` |

Contratos OpenAPI removidos: `openapi-admin-resources.yaml`,
`openapi-admin-engineering.yaml`, `openapi-admin-costing.yaml` e
`openapi-admin-production.yaml`.

## Papéis e permissões

- O papel `production_manager` não existe mais. Remova-o de seletores de
  papel, convites e textos. Convidar ou trocar alguém para ele responde `422`.
  Quem tinha esse papel passou a `auditor`.
- As permissões `resources.*`, `engineering.*`, `costing.*`, `production.*` e
  `inventory.costs.read` não existem mais. Remova verificações de interface
  baseadas nelas.

## Mudanças por contrato

### Catalog (`openapi-admin-catalog.yaml` 2.4.0)

Preços são strings decimais em BRL: no envio, até duas casas (`"89.9"` ou
`"89.90"`); nas respostas, sempre duas casas (`"89.90"`). Números JSON sem aspas
são recusados com `422`. Toda resposta com preço traz `currency: "BRL"`.

- **Produto** (`GET` da lista e do detalhe) ganha `description` (texto ou
  `null`), `price` (preço do produto ou `null`) e `currency`.
- **Criar e editar produto** (`POST /admin/catalog/products`,
  `PUT /admin/catalog/products/{product_id}`): corpo
  `{"name", "slug"?, "description"?, "price"?}`.
  - O `PUT` substitui tudo: `description` ou `price` ausentes ou `null` são
    **limpos**. Envie sempre os valores atuais que não mudaram.
  - A descrição é aparada e tem até 2000 caracteres; em branco vira `null`.
  - O slug continua mudando só quando enviado.
- **Variante** (`GET /admin/catalog/products/{product_id}/variants`) ganha
  `name`, `price` (preço próprio ou `null`), `effective_price` (o próprio ou,
  sem ele, o do produto; `null` se nenhum existir) e `currency`. Mostre
  `effective_price` como preço de venda e use `price` só no formulário de
  exceção.
- **Criar e editar variante** (`POST .../variants`, `PUT .../variants/{variant_id}`):
  corpo `{"name", "sku", "options", "price"?}`.
  - `name` é obrigatório (até 200 caracteres). As variantes antigas ganharam o
    SKU como nome; vale sugerir ao lojista que as renomeie.
  - `price` ausente ou `null` faz a variante usar o preço do produto.
- **Ativação** (`POST .../activate`): além de uma variante ativa, toda variante
  ativa precisa de preço efetivo. Sem isso, a resposta é `422` com
  `error.code = "product_needs_price"`. Produtos que estavam ativos sem preço
  voltaram a rascunho.
- **Produto ativo:** limpar o preço do produto, tirar o preço próprio de uma
  variante ou criar variante sem preço, quando isso deixaria uma variante ativa
  sem preço efetivo, responde `409` com
  `error.code = "active_variant_needs_price"`. Mostre uma mensagem clara (por
  exemplo, "defina o preço do produto ou da variante").
- A rota de preço por variante foi removida (veja a tabela acima).
- **Estoque na variante (2.1.0):** cada variante listada traz
  `stock_quantity` (inteiro, 0 sem movimentos). Para editar, use a rota de
  Inventory abaixo.
- **Materiais e custos da variante (2.2.0):**
  `GET` e `PUT /api/v1/admin/catalog/variants/{variant_id}/costs`.
  - O `GET` exige `catalog.products.read` e o `PUT` exige
    `catalog.products.write`. Uma variante nova começa sem materiais e com
    custos zero.
  - Corpo do `PUT`, com todos os campos obrigatórios e valores em string:
    `{"materials": [{"material_id", "quantity": "1.5"}], "labor_cost": "12.00",
    "machine_cost": "3.50", "loss_percent": "10"}`. Ele substitui a ficha
    inteira e mantém a ordem dos materiais. Responde `204`; depois, recarregue
    com o `GET`.
  - `quantity` está na unidade-base do material (a resposta traz `base_unit`).
    Ela é maior que zero, com até seis casas. `labor_cost` e `machine_cost`
    são BRL por peça, com até duas casas. `loss_percent` vai de 0 a 100, com
    até duas casas, e incide só sobre os materiais.
  - Respondem `422`: material repetido, mais de 100 materiais, valores fora
    das faixas, números sem aspas, campos ausentes ou desconhecidos. Material
    de outro tenant ou inexistente responde `404`.
  - Resposta do `GET`:
    `{"variant_id", "currency", "materials": [{"material_id", "material_name",
    "base_unit", "quantity", "unit_cost", "cost"}], "labor_cost",
    "machine_cost", "loss_percent", "materials_cost", "loss_cost",
    "total_cost", "effective_price", "margin", "margin_percent",
    "materials_without_cost"}`.
  - O backend faz todo o cálculo; a tela só exibe. O custo de cada material é o
    custo unitário atual do Materials (`unit_cost`, seis casas), e os valores
    em dinheiro vêm com duas casas.
  - Se algum material não tem custo unitário, ele aparece em
    `materials_without_cost`. Nesse caso `materials_cost`, `loss_cost`,
    `total_cost`, `margin` e `margin_percent` vêm `null`. Mostre um aviso como
    "defina o custo do material" com um link para o material.
  - `margin` pode ser negativa. `margin_percent` vem `null` quando a variante
    não tem preço efetivo ou o preço é zero.
  - O custo é calculado na hora da leitura. Mudar o custo de um material, por
    exemplo com um novo recebimento de compra, muda o custo de todas as
    variantes que o usam.
- **Fotos da variante (2.3.0):** até 20 fotos por variante, em ordem; a
  primeira é a principal.
  - Ler (`catalog.products.read`):
    `GET /api/v1/admin/catalog/variants/{variant_id}/photos` devolve uma lista
    `[{"id", "variant_id", "content_type", "size_bytes", "position",
    "created_at"}]` ordenada por `position` (0 é a principal).
  - Exibir: `GET .../photos/{photo_id}` devolve os bytes da imagem e exige o
    token. Um `<img src>` direto não envia o cabeçalho `Authorization`, então
    busque com `fetch` e mostre com `URL.createObjectURL(blob)`. A resposta
    pode ficar em cache por uma hora (`private`).
  - Enviar (`catalog.products.write`): `POST .../photos` com o arquivo como
    corpo (não é multipart), por exemplo `fetch(url, {method: "POST", body:
    file})`. Aceita JPEG, PNG e WebP até 5 MiB; o tipo é lido do arquivo.
    Responde `201` com a foto, que vai para o fim da lista. Valide o tamanho
    e o tipo antes de enviar, para poupar o upload.
  - Erros do envio:
    - `422`: `unsupported_photo_type` (outro formato), `photo_too_large`
      (mais de 5 MiB) ou `validation_error` (arquivo vazio).
    - `409`: `photo_limit_reached` (já há 20 fotos).
  - Reordenar: `PUT .../photos` com `{"photo_ids": [...]}`, listando todas as
    fotos atuais uma vez cada. Responde `204`. Lista incompleta, repetida, com
    foto de outra variante ou com campos extras responde `422`. Para trocar a
    principal, mova a foto para o primeiro lugar.
  - Remover: `DELETE .../photos/{photo_id}` responde `204`, e as posições
    seguintes sobem uma casa.
  - Variante ou foto de outro tenant, ou foto de outra variante, responde
    `404`.
- **Foto do produto (2.4.0):** opcional, no máximo uma por produto, separada
  das fotos da variante. Funciona como a foto do material (veja Materials):
  - o produto (lista e detalhe) ganha `photo`, sempre presente:
    `{"content_type", "size_bytes", "updated_at"}` ou `null`;
  - `GET /api/v1/admin/catalog/products/{product_id}/photo` devolve a imagem
    (`catalog.products.read`, `Cache-Control: private, no-cache`; `404` sem
    foto);
  - `PUT .../photo` com o arquivo como corpo envia ou troca a foto
    (`catalog.products.write`), responde `200` com o novo `photo` e tem os
    mesmos erros `422` das fotos da variante;
  - `DELETE .../photo` responde `204`; sem foto, `404`;
  - produto de outro tenant responde `404`.

### Identity (`openapi-admin-identity.yaml` 2.0.0)

- O enum de papéis não tem mais `production_manager`.

- A auditoria não registra mais ações nem entidades de valorização
  (`inventory.variant_stock.valued`, `inventory.variant_stock.revalued`,
  `inventory.material_stock.valued`, `inventory.material_stock.revalued`);
  filtros e rótulos delas podem sair.

### Inventory (`openapi-admin-inventory.yaml` 3.1.0)

- Removida a consulta de disponibilidade por material (2.0.0).
- Movimentos de variante não trazem mais os motivos `production_output` e
  `production_output_reversal` (2.0.0).
- Removidas todas as rotas de valorização (3.0.0).
- Movimentos de variante e de material **não aceitam** `unit_cost`: o campo é
  recusado com `422`, como qualquer campo desconhecido. Remova o campo de custo
  dos formulários de entrada e ajuste.

- **Editar o estoque da variante (3.1.0):**
  `PUT /api/v1/admin/inventory/variants/{variant_id}/stock`.
  - Corpo `{"quantity": 25, "note": "Contagem"}`, com `note` opcional. Exige
    `inventory.stock.adjust` (`owner`, `administrator`, `inventory_manager`) e
    o cabeçalho `Idempotency-Key` com um UUID novo por envio do formulário.
  - Resposta `200`:
    `{"variant_id", "previous_quantity", "quantity", "movement", "replayed"}`.
    `movement` é o ajuste gravado (motivo `inventory_count`) ou `null` quando
    o saldo já era o informado.
  - Reenviar com a mesma chave devolve o mesmo resultado (`replayed: true`).
    A mesma chave com outra quantidade responde `409`. Quantidade negativa,
    não inteira, campos desconhecidos ou falta da chave respondem `422`.
  - Para quem não tem `inventory.stock.adjust` (por exemplo
    `catalog_manager`), mostre o estoque só para leitura.

### Materials (`openapi-admin-materials.yaml` 3.1.0)

- Movimentos de material não trazem mais os motivos `production_consumption`,
  `production_loss` e `production_return` (2.0.0).
- O material (`Material`, na lista, no detalhe e nas respostas de criação,
  edição e status) ganha dois campos sempre presentes (3.0.0):
  - `unit_cost`: string decimal com seis casas, em BRL por unidade-base do
    material (por exemplo `"24.000000"` por metro), ou `null` sem custo;
  - `unit_cost_updated_at`: data e hora da última mudança, ou `null`.
- Nova rota `PUT /api/v1/admin/materials/{material_id}/unit-cost`, com
  `materials.manage`:
  - corpo `{"unit_cost": "12.50"}` grava o custo; `{"unit_cost": null}` limpa;
  - a chave é obrigatória; valores negativos, com mais de seis casas, numéricos
    (sem aspas) ou campos extras respondem `422`;
  - resposta `204` sem corpo; recarregue o material para exibir o valor.
- O custo é atualizado sozinho a cada recebimento de compra: vira o valor
  rateado da linha (com frete, desconto e outros custos) dividido pela
  quantidade recebida na unidade-base. É o **último preço**, não uma média.
  Uma edição manual vale até o próximo recebimento; vale avisar isso na tela.
- **Foto do material (3.1.0):** opcional, no máximo uma por material.
  - O material ganha o campo `photo`, sempre presente: `{"content_type",
    "size_bytes", "updated_at"}` ou `null` sem foto.
  - Exibir (`materials.read`): `GET /api/v1/admin/materials/{material_id}/photo`
    devolve os bytes da imagem e exige o token; busque com `fetch` e mostre com
    `URL.createObjectURL(blob)`, como nas fotos da variante. A resposta vem com
    `Cache-Control: private, no-cache`, porque a URL não muda quando a foto é
    trocada. Sem foto responde `404`; use `photo` para nem pedir.
  - Enviar ou trocar (`materials.manage`): `PUT .../photo` com o arquivo como
    corpo (não é multipart). Aceita JPEG, PNG e WebP até 5 MiB; o tipo é lido
    do arquivo. Responde `200` com o novo `photo`; a foto anterior é apagada.
    Erros `422`: `unsupported_photo_type`, `photo_too_large` ou
    `validation_error` (arquivo vazio).
  - Remover (`materials.manage`): `DELETE .../photo` responde `204`; sem foto,
    `404`.
  - Material de outro tenant responde `404`.

### Procurement (`openapi-admin-procurement.yaml` 1.2.0)

- Nenhum campo mudou. Depois de registrar um recebimento, recarregue os
  materiais afetados se a tela exibir o custo unitário.

## Próximas mudanças

Nenhuma. O ciclo R7 não mudou contratos do Admin: ele reescreveu o plano do
pedido da Parte 2 e consolidou este documento. As próximas mudanças de
contrato virão com a Parte 2 (loja e pedidos).
Cada ciclo atualiza este documento.
