# Feature Specification: Catálogo público e preço (Parte 2 — Ciclo 3)

**Feature Branch**: `feat/parte-2-ciclo-3-catalogo-publico`

**Created**: 2026-12-27

**Status**: Draft

**Input**: User description: "Ciclo 3 da Parte 2 do plano (docs/backend_parte_2_loja.md): P2-11 a P2-15 — consulta pública de categorias e produtos publicados com paginação e filtros básicos, loja resolvida por slug/domínio; variantes (nome, opções, SKU), preço efetivo por variante, foto do produto e fotos da variante em ordem, com moeda e decimais explícitos, sem custo/margem/materiais/fornecedor, e com a forma pública de servir fotos e sua política de cache decidida e registrada; leitura segura de disponibilidade com o Inventory (comprável/indisponível sem quantidade, falha tratada de forma conservadora); busca, filtros e ordenação validados e limitados; publicação e retirada de produto na vitrine por API Admin, distinta da existência no Catalog."

## Contexto

Os Ciclos 1 e 2 da Parte 2 ([ADR-028](../../docs/decisions/ADR-028-conteudo-e-identidade-publica-da-vitrine.md), [ADR-029](../../docs/decisions/ADR-029-midia-e-leitura-publica-da-vitrine.md); specs `002-storefront-content-admin` e `003-storefront-media-public-read`) entregaram o conteúdo da vitrine, a resolução pública da loja pelo slug (`StorefrontResolver`), as rotas públicas `/api/v1/public/stores/{store_slug}/…`, imagens públicas servidas pelo backend e a política de cache das respostas de conteúdo. Até agora, produto elegível na vitrine é o produto `active` no Catalog, exposto só com ID, nome e slug.

A Parte 1 ([ADR-027](../../docs/decisions/ADR-027-simplificacao-do-modelo.md)) definiu o modelo do Catalog: produto com nome, slug, descrição opcional, preço opcional em BRL, categorias (hierárquicas, com slug único por loja), status (`draft`, `active`, `archived`) e foto opcional; variante com nome, opções estruturadas, SKU, preço próprio opcional, status, fotos ordenadas (a primeira é a principal) e custos internos. Preço efetivo da variante = preço próprio ou, sem ele, o do produto. Ativar o produto exige pelo menos uma variante ativa e preço efetivo em todas as variantes ativas. O estoque da variante é do Inventory, lido pelo Catalog por porta.

A arquitetura (§5.3, §6, §8.1) estabelece: produto cadastrado não está automaticamente publicado; publicação na vitrine pertence ao Storefront e não altera o cadastro-base; a API pública não expõe custo, margem, fornecedores, movimentos de estoque nem dados administrativos.

Este ciclo entrega:

1. leitura pública de categorias e de produtos visíveis da loja, com paginação e filtros básicos (P2-11);
2. detalhe público do produto com variantes, preço efetivo, foto do produto e fotos da variante, e a forma pública de servir essas fotos com política de cache registrada (P2-12);
3. estado de compra (comprável/indisponível) por variante e por produto, lido do Inventory sem expor quantidade (P2-13);
4. busca textual, filtros e ordenação permitidos, validados e limitados (P2-14);
5. publicação e retirada de produto na vitrine por API administrativa, distinta da existência no Catalog, e aplicação dessa regra também às leituras públicas de homepage e coleções (P2-15).

Fora de escopo: reserva de estoque (P2-34), carrinho, promoções e cupons (Ciclo 5), conta de consumidor (Ciclo 4), rate limit das rotas públicas (P2-42), resolução por domínio em rota (nenhum domínio é `verified`), frontend e pagamento.

## Clarifications

### Session 2026-12-27

- Q: Na migration, como ficam os produtos já `active` quando a visibilidade passa a exigir publicação? → A: Nenhum nasce publicado; todos começam não publicados (produto cadastrado não está automaticamente publicado). Coleções e homepage omitem produtos até o lojista publicá-los.
- Q: Qual política de cache usar para a foto pública do produto, cuja URL é fixa? → A: `Cache-Control: public, max-age=60`, o mesmo limite das respostas JSON; troca ou remoção aparece em até 60 segundos.
- Q: O que a API pública faz se a leitura de disponibilidade falhar ou estourar o tempo limite? → A: Responde `200` com as variantes afetadas (e o produto) como `unavailable` e `Cache-Control: no-store`; o contrato mantém só dois estados.
- Q: Quais categorias a API pública lista? → A: Só as que têm ao menos um produto visível, diretamente ou em subcategoria, mais seus ancestrais, para a árvore ficar coerente.
- Q: O filtro por categoria inclui subcategorias? → A: Sim; traz produtos da categoria e de todas as descendentes.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Lojista publica e retira produtos da vitrine (Priority: P1)

O lojista escolhe quais produtos do catálogo aparecem na loja pública. Publicar torna o produto visível ao público; retirar o esconde sem alterar o cadastro no Catalog.

**Why this priority**: sem publicação não há o que ler no catálogo público; é o pré-requisito explícito da arquitetura ("produto cadastrado não está automaticamente publicado") e o aceite de P2-15.

**Independent Test**: com um produto `active` e um `draft`, publicar o ativo (sucesso, auditado) e tentar publicar o rascunho (recusado); retirar o publicado; conferir que o cadastro no Catalog não mudou e que a listagem administrativa mostra o estado de publicação.

**Acceptance Scenarios**:

1. **Given** um produto `active` no Catalog e não publicado, **When** um usuário com permissão de gerenciar a vitrine o publica, **Then** o produto passa a publicado, com instante e ator registrados em auditoria, e o cadastro do produto no Catalog fica inalterado.
2. **Given** um produto `draft` ou `archived`, **When** o lojista tenta publicá-lo, **Then** a operação é recusada com erro específico (produto não publicável) e nada muda.
3. **Given** um produto publicado, **When** o lojista o retira, **Then** ele deixa de ser publicado, com auditoria, e desaparece das leituras públicas.
4. **Given** um produto já publicado, **When** o lojista o publica de novo, **Then** a operação é no-op, sem novo evento de auditoria; retirar um produto não publicado responde erro de transição inválida.
5. **Given** um produto publicado, **When** é arquivado no Catalog (ou deixa de ser `active`), **Then** some das leituras públicas sem que o Storefront precise ser alterado; se voltar a `active`, volta a aparecer porque a publicação foi preservada.
6. **Given** um usuário sem permissão de gerenciar a vitrine (por exemplo `auditor`) ou sem sessão, **When** tenta publicar ou retirar, **Then** recebe `403`/`401`; um produto de outra loja responde `404` sem revelar existência.
7. **Given** um usuário com permissão de leitura da vitrine, **When** consulta o estado de publicação dos produtos, **Then** vê para cada produto se está publicado, desde quando e se está visível ao público (publicado e `active`).

---

### User Story 2 - Visitante descobre produtos e categorias da loja (Priority: P1)

Um visitante sem autenticação acessa a loja pelo slug e navega pelas categorias e pela lista paginada de produtos visíveis, com nome, slug, foto principal, faixa de preço e estado de compra.

**Why this priority**: é o núcleo do gate do ciclo ("consumidores conseguem descobrir produtos").

**Independent Test**: com produtos publicados, não publicados, arquivados e de outra loja, listar produtos e categorias pela rota pública e conferir que só os visíveis da loja aparecem, paginados.

**Acceptance Scenarios**:

1. **Given** uma loja aberta com produtos visíveis (publicados e `active`) e não visíveis, **When** o visitante lista os produtos, **Then** recebe só os visíveis, paginados, cada um com identificação pública, preço mínimo e máximo entre as variantes ativas, moeda, foto principal (quando houver) e estado de compra.
2. **Given** uma lista paginada, **When** o visitante pede uma página com tamanho acima do máximo, tamanho zero ou deslocamento negativo/absurdo, **Then** a requisição é rejeitada com erro de validação, sem consulta sem limites.
3. **Given** as categorias da loja, **When** o visitante as lista, **Then** recebe nome, slug e slug da categoria-pai só das categorias com produto visível (direto ou em subcategoria) e de seus ancestrais, sem IDs internos de tenant nem dados administrativos.
4. **Given** loja fechada, slug inexistente ou com formato inválido, **When** o visitante consulta categorias ou produtos, **Then** recebe o mesmo `404` indistinguível das demais rotas públicas.
5. **Given** qualquer tentativa de informar ID de tenant, **When** processada, **Then** é ignorada; a loja vem só do slug.

---

### User Story 3 - Visitante vê o detalhe do produto com variantes, preço e fotos (Priority: P1)

O visitante abre um produto visível pelo slug e vê descrição, foto do produto, variantes ativas com nome, opções, SKU, preço efetivo e fotos ordenadas, além do estado de compra de cada variante.

**Why this priority**: sem variante, preço e foto o consumidor não consegue decidir a compra; é o aceite de P2-12.

**Independent Test**: com um produto visível com preço no produto, uma variante com preço próprio, uma variante sem preço próprio, uma variante arquivada, foto do produto e fotos de variante, ler o detalhe e conferir preços efetivos, ordem das fotos, ausência da variante arquivada e ausência de qualquer custo/margem/material.

**Acceptance Scenarios**:

1. **Given** um produto visível, **When** o visitante o consulta pelo slug, **Then** recebe nome, slug, descrição, categorias públicas, foto do produto (quando houver) e as variantes `active` com nome, opções, SKU, preço efetivo com moeda explícita (BRL) e valor decimal com duas casas, e estado de compra.
2. **Given** uma variante com preço próprio e outra sem, **When** o detalhe é lido, **Then** a primeira mostra o preço próprio e a segunda o preço do produto.
3. **Given** variantes com fotos, **When** o detalhe é lido, **Then** cada variante traz suas fotos na ordem definida pelo lojista (a primeira é a principal), cada uma com endereço público próprio.
4. **Given** um produto não publicado, `draft`, `archived` ou de outra loja, **When** consultado pelo slug, **Then** responde `404` indistinguível.
5. **Given** qualquer resposta pública de catálogo, **When** inspecionada, **Then** nunca contém custo, margem, custo de mão de obra, de máquina, percentual de perda, materiais, fornecedores, saldo/quantidade de estoque, chaves de storage, IDs de tenant ou estado administrativo.
6. **Given** uma foto pública de variante, **When** solicitada, **Then** é servida somente se pertence a variante `active` de produto visível da loja; caso contrário `404`.
7. **Given** a foto do produto, **When** solicitada publicamente, **Then** é servida somente se o produto está visível, com `Cache-Control: public, max-age=60`; troca de foto pelo lojista aparece ao público em até 60 segundos.

---

### User Story 4 - Visitante sabe se pode comprar sem ver o estoque (Priority: P2)

Cada variante e cada produto informam se estão compráveis ou indisponíveis, a partir do saldo do Inventory, sem revelar quantidades.

**Why this priority**: é o aceite de P2-13; necessário antes do carrinho, mas a descoberta (US2/US3) já entrega valor sem ele.

**Independent Test**: com variantes de saldo positivo, zero e negativo, conferir `comprável`/`indisponível`; simular falha da leitura de saldo e conferir o tratamento conservador.

**Acceptance Scenarios**:

1. **Given** uma variante ativa com saldo maior que zero, **When** lida publicamente, **Then** aparece como comprável; com saldo zero ou negativo, como indisponível.
2. **Given** um produto, **When** lido publicamente, **Then** é comprável se ao menos uma variante visível é comprável; senão, indisponível.
3. **Given** qualquer resposta pública, **When** inspecionada, **Then** não contém quantidade, saldo, limiar nem indício numérico do estoque.
4. **Given** que a leitura de disponibilidade falhe ou exceda o tempo limite, **When** o visitante consulta produtos, **Then** recebe `200` com as variantes não confirmadas como `unavailable` e `Cache-Control: no-store`.

---

### User Story 5 - Visitante busca, filtra e ordena o catálogo (Priority: P2)

O visitante busca produtos por texto, filtra por categoria, faixa de preço e disponibilidade e escolhe a ordenação entre opções permitidas.

**Why this priority**: aceite de P2-14; melhora a descoberta, mas US2 já entrega a lista.

**Independent Test**: com produtos variados, combinar busca, filtros e ordenação e conferir resultados; enviar entradas inválidas e conferir rejeição.

**Acceptance Scenarios**:

1. **Given** produtos visíveis, **When** o visitante busca por um termo, **Then** recebe os produtos cujo nome contém o termo, sem diferenciar maiúsculas/minúsculas nem acentos.
2. **Given** um filtro de categoria pelo slug, **When** aplicado, **Then** só retornam produtos visíveis associados a essa categoria ou a qualquer subcategoria descendente; slug de categoria inexistente retorna lista vazia.
3. **Given** filtros de preço mínimo/máximo, **When** aplicados, **Then** retornam produtos com ao menos uma variante visível cujo preço efetivo está na faixa; mínimo maior que máximo, valor negativo ou com mais de duas casas é rejeitado.
4. **Given** o filtro "somente compráveis", **When** aplicado, **Then** só retornam produtos compráveis.
5. **Given** uma ordenação permitida (mais recentes, nome, menor preço, maior preço), **When** aplicada, **Then** a lista segue essa ordem com desempate estável; ordenação fora da lista, termo vazio após normalização, termo longo demais ou parâmetro desconhecido de ordenação são rejeitados.
6. **Given** qualquer combinação de busca e filtros, **When** executada, **Then** o resultado fica restrito à loja resolvida e ao tamanho máximo de página.

---

### User Story 6 - Homepage e coleções passam a exigir publicação (Priority: P3)

Os produtos exibidos em seções da homepage e em coleções públicas obedecem à mesma regra de visibilidade do catálogo (publicado e `active`).

**Why this priority**: ADR-029 deixou explícito que o Ciclo 3 acrescenta a exigência de publicação; mantém uma regra única de visibilidade.

**Independent Test**: colocar um produto `active` não publicado em uma coleção publicada e em uma seção `featured_products`; conferir que é omitido; publicá-lo e conferir que aparece.

**Acceptance Scenarios**:

1. **Given** uma coleção publicada com um produto `active` não publicado, **When** lida publicamente, **Then** o produto é omitido e a ordem dos demais é preservada.
2. **Given** o mesmo produto publicado, **When** a coleção e a homepage são relidas, **Then** ele aparece na posição definida pelo lojista.

### Edge Cases

- Produto publicado cuja última variante ativa é arquivada: o Catalog já impede arquivar a última variante ativa de produto `active` (ADR-005); se o produto sair de `active`, deixa de ser visível.
- Produto visível sem nenhuma foto: aparece sem foto principal; não é erro.
- Variante ativa sem fotos: aparece com lista de fotos vazia.
- Produto excluído/arquivado com publicação registrada: a publicação permanece, mas o produto não é visível; publicar de novo um arquivado é recusado.
- Categoria sem produtos visíveis: não aparece na lista pública, salvo se for ancestral de uma categoria com produto visível (FR-006).
- Migration: nenhum produto existente nasce publicado; coleções e homepage públicas podem ficar sem produtos até a publicação.
- Slug de produto com maiúsculas ou espaços: a unicidade no Catalog é por slug normalizado; a busca pública pelo slug segue a mesma normalização; formato inválido responde `404` sem chegar ao banco.
- Termo de busca com caracteres curinga (`%`, `_`, `\`): tratado como texto literal, nunca como padrão. Termo com caractere de controle: rejeitado com erro de validação.
- Página além do fim: lista vazia com total correto.
- Publicações concorrentes do mesmo produto: resultado final único e no máximo um evento de auditoria por mudança efetiva.
- Saldo da variante alterado entre listagem e detalhe: cada resposta reflete o saldo lido no momento; o checkout (Ciclo 7) é a fonte autoritativa.

## Requirements *(mandatory)*

### Functional Requirements

**Publicação na vitrine (P2-15)**

- **FR-001**: O Storefront MUST manter um registro de publicação para cada produto publicado da loja, com instante e ator da publicação, sem alterar dados do Catalog; retirar remove o registro, e o histórico de publicações e retiradas (ator e instante) fica na auditoria.
- **FR-002**: Publicar MUST exigir que o produto exista na loja e esteja `active` no Catalog (o que garante ao menos uma variante ativa e preço efetivo em todas as variantes ativas). Produto `draft` ou `archived` MUST ser recusado com erro específico.
- **FR-003**: Publicar e retirar MUST gravar evento de auditoria na mesma transação, com ator e instante; repetir publicar MUST ser no-op sem auditoria; retirar produto não publicado MUST responder erro de transição inválida. Mudanças concorrentes do mesmo produto MUST ser serializadas.
- **FR-004**: Um produto é **visível ao público** se e somente se está publicado no Storefront e `active` no Catalog. Essa regra MUST valer para catálogo público, detalhe, fotos públicas, homepage e coleções.
- **FR-005**: A API administrativa MUST permitir publicar, retirar e listar o estado de publicação dos produtos da loja, com autorização por permissão da vitrine e isolamento por tenant.

**Catálogo público (P2-11, P2-12)**

- **FR-006**: A API pública MUST listar somente as categorias da loja que têm ao menos um produto visível (diretamente ou em subcategoria descendente) e os ancestrais delas, com nome, slug e slug da categoria-pai, sem IDs de tenant nem dados administrativos.
- **FR-007**: A API pública MUST listar os produtos visíveis da loja com paginação obrigatória (tamanho padrão e máximo definidos), retornando por produto: ID público, nome, slug, preço mínimo e máximo entre variantes ativas, moeda, foto principal pública (foto do produto ou, sem ela, a foto principal da variante ativa mais antiga que tem foto) e estado de compra, além do total de itens.
- **FR-008**: A API pública MUST retornar o detalhe de produto visível pelo slug com nome, slug, descrição, categorias (nome e slug), foto do produto e variantes `active` com ID, nome, opções (nome e valor), SKU, preço efetivo, fotos em ordem e estado de compra.
- **FR-009**: Valores monetários públicos MUST ser decimais exatos com duas casas, serializados como texto decimal, acompanhados da moeda (`BRL`); nunca número de ponto flutuante.
- **FR-010**: Nenhuma resposta pública MUST conter custo, margem, componentes de custo, materiais, fornecedores, quantidade/saldo de estoque, chaves de storage, IDs de tenant, autor de publicação ou estados administrativos.
- **FR-011**: A loja MUST ser resolvida pelo slug público (mesmo resolvedor do Ciclo 2); loja ausente/fechada, slug inválido e produto não visível MUST responder o mesmo `404`, sem aceitar ID de tenant.

**Fotos públicas (P2-12)**

- **FR-012**: Fotos do catálogo MUST ser servidas ao público pelo backend, que confere a visibilidade antes de ler do storage privado; o bucket permanece privado e o endereço de storage não é exposto.
- **FR-013**: Fotos de variante MUST ter endereço público que muda a cada envio (identificado pela foto) e PODEM receber cache longo e imutável.
- **FR-014**: A foto do produto, cujo endereço é fixo e cujo conteúdo pode ser trocado, MUST NOT receber cache longo: usa `Cache-Control: public, max-age=60`, de modo que troca ou remoção apareça ao público em até 60 segundos.
- **FR-015**: A forma de servir as fotos e a política de cache MUST ser registradas em ADR.

**Disponibilidade (P2-13)**

- **FR-016**: O estado de compra de uma variante MUST ser comprável (`purchasable`) quando a variante está ativa e seu saldo no Inventory é maior que zero, e indisponível (`unavailable`) caso contrário; o de um produto MUST ser `purchasable` se ao menos uma variante visível é comprável.
- **FR-017**: O Storefront MUST obter a disponibilidade do Inventory por porta/contrato explícito, sem ler tabelas do Inventory diretamente, e MUST NOT expor quantidade.
- **FR-018**: Falha ou tempo excedido na leitura de disponibilidade MUST ser tratado de forma conservadora: a resposta é `200` com as variantes cujo saldo não foi confirmado (e o produto, se nenhuma variante foi confirmada como comprável) como `unavailable`, e `Cache-Control: no-store`.

**Busca, filtros e ordenação (P2-14)**

- **FR-019**: A lista pública MUST aceitar busca textual sobre o nome do produto, insensível a maiúsculas e acentos, com tamanho mínimo e máximo do termo; caracteres curinga MUST ser tratados literalmente.
- **FR-020**: A lista pública MUST aceitar filtros por categoria (slug; inclui produtos da categoria e de todas as subcategorias descendentes), preço mínimo e máximo (preço efetivo de variante visível) e "somente compráveis".
- **FR-021**: A lista pública MUST aceitar só as ordenações `newest` (padrão), `name_asc`, `price_asc` e `price_desc`, com desempate estável.
- **FR-022**: Entradas inválidas (tamanho de página fora do limite, deslocamento fora do limite, ordenação desconhecida, preço inválido ou faixa contraditória, termo fora do tamanho) MUST ser rejeitadas com erro de validação, sem executar consulta sem limite.

**Contratos, cache e homepage (transversal)**

- **FR-023**: Respostas públicas JSON de catálogo MUST usar cache público curto (no máximo 60 segundos, como o conteúdo do Ciclo 2); erros MUST usar `no-store`.
- **FR-024**: Homepage e coleções públicas MUST passar a exibir apenas produtos visíveis (FR-004), preservando a ordem definida pelo lojista.
- **FR-025**: OpenAPI pública e administrativa MUST descrever todos os campos, parâmetros, limites, erros e cabeçalhos de cache das novas rotas.

### Key Entities

- **Publicação de produto na vitrine**: pertence ao Storefront e ao tenant; referencia o produto do Catalog pelo ID; existe enquanto o produto está publicado e guarda instante e ator da publicação; retiradas ficam na auditoria.
- **Produto público (projeção)**: visão somente leitura do produto visível: ID, nome, slug, descrição, categorias públicas, foto, faixa de preço, estado de compra.
- **Variante pública (projeção)**: ID, nome, opções, SKU, preço efetivo com moeda, fotos ordenadas, estado de compra.
- **Categoria pública (projeção)**: nome, slug, slug da categoria-pai.
- **Estado de compra**: `purchasable` ou `unavailable`, derivado do saldo do Inventory sem expor quantidade.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: Em testes de integração com duas lojas, 100% das respostas públicas de catálogo contêm apenas produtos visíveis da loja resolvida; nenhum produto não publicado, inativo ou de outra loja aparece.
- **SC-002**: Uma varredura automatizada das respostas públicas de catálogo não encontra nenhum campo de custo, margem, material, fornecedor, quantidade de estoque, chave de storage ou ID de tenant.
- **SC-003**: Toda requisição pública de lista retorna no máximo o tamanho máximo de página, e 100% das entradas inválidas de paginação, busca, filtro e ordenação são rejeitadas com erro de validação.
- **SC-004**: Com falha simulada na leitura de disponibilidade, 0 variantes são anunciadas como compráveis e a resposta não é cacheável.
- **SC-005**: Publicar ou retirar um produto se reflete no catálogo público em até 60 segundos (limite de cache), e uma troca da foto do produto em até 60 segundos.
- **SC-006**: 100% das mudanças efetivas de publicação geram exatamente um evento de auditoria com ator e instante.

## Assumptions

- Produto continua identificado publicamente pelo slug do Catalog (único por loja, normalizado); categorias também.
- Não há preço promocional nem lista de preços neste ciclo; o preço público é o preço efetivo da variante (Promotions entra no Ciclo 5).
- Disponibilidade = saldo físico do Inventory maior que zero; a dedução de reservas chega com P2-34.
- Permissões: publicar/retirar usa `storefront.content.manage`; consultar estado de publicação usa `storefront.content.read` (ADR-028), sem permissão nova.
- Paginação por `limit`/`offset`, como nas APIs administrativas, com limites próprios da API pública.
- Rate limit das rotas públicas é tratado em P2-42.
- A resolução por domínio permanece sem rota (ADR-029).
