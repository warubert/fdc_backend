# Feature Specification: Mídia e leitura pública de conteúdo (Parte 2 — Ciclo 2)

**Feature Branch**: `feat/parte-2-ciclo-2-midia-leitura-publica`

**Created**: 2026-12-27

**Status**: Draft

**Input**: User description: "Ciclo 2 da Parte 2 do plano (docs/backend_parte_2_loja.md): P2-06 a P2-10 — integrar referências de mídia ao módulo compartilhado `media` (validação de formato e tamanho, porta `PhotoStorage` e adapter S3, sem depender do Catalog); expor upload/associação de mídia com validação de tipo, tamanho e autorização; implementar API pública de informações da loja, páginas e banners ativos; implementar API pública de homepage, seções e coleções ordenadas; documentar SEO/metadados e testes de cache/visibilidade sem expor conteúdo futuro."

## Contexto

O Ciclo 1 (spec `002-storefront-content-admin`, [ADR-028](../../docs/decisions/ADR-028-conteudo-e-identidade-publica-da-vitrine.md)) entregou a preparação e a publicação administrativa do conteúdo: informações da loja, páginas, banners, coleções de merchandising, homepage, configurações públicas e domínios, com rascunho e versão publicada separados (`version_kind`), vigência calculada na leitura (UTC) e o resolvedor público da loja (`StorefrontResolver`), ainda sem rota pública. Banners não têm imagem e por isso publicar/agendar banner responde hoje `409 banner_image_required`.

A Parte 1 (ciclos R6 e R8, [ADR-027](../../docs/decisions/ADR-027-simplificacao-do-modelo.md)) criou o módulo compartilhado `media`: formatos aceitos (JPEG, PNG, WebP, reconhecidos pela assinatura do arquivo), tamanho máximo (5 MiB), porta de object storage e adapter S3, usados pelas fotos de variante, produto e material. Cada contexto guarda os próprios registros e escolhe a chave do objeto.

Este ciclo entrega:

1. imagens do conteúdo da vitrine guardadas no object storage pelo módulo `media`, com referência e metadados no banco do contexto dono (P2-06);
2. envio, troca, remoção e leitura administrativa dessas imagens, com autorização e isolamento por loja (P2-07);
3. leitura pública das informações da loja, páginas e banners vigentes (P2-08);
4. leitura pública da homepage, das seções e das coleções publicadas, em ordem (P2-09);
5. metadados SEO no contrato público e política de cache que nunca antecipa conteúdo agendado (P2-10).

Não entram neste ciclo:

- catálogo público de produtos, variantes, preço, fotos do catálogo e disponibilidade (Ciclo 3, P2-11 a P2-15), inclusive a forma pública de servir as fotos do catálogo (P2-12);
- publicação/retirada de produto na vitrine (P2-15);
- verificação de posse de domínio (decisão futura do ADR-028);
- identidade de consumidor, carrinho, frete, pedidos e pagamentos;
- telas de frontend.

Fronteiras (arquitetura §5.3 e §5.4, ADR-028): **Content** é dono das informações da loja, páginas e banners, e portanto das imagens desses itens; **Storefront** é dono da resolução pública, da homepage, das seções e das coleções; **Catalog** continua dono do produto. O módulo `media` não conhece Content, Storefront nem Catalog. As leituras públicas que exibem produtos (seções e coleções) obtêm os dados públicos do produto por porta/adapter explícito do Catalog, sem consultar tabelas privadas dele.

## Clarifications

### Session 2026-12-27

- Q: Quais itens de conteúdo da vitrine passam a ter imagem neste ciclo? → A: Imagem do banner (obrigatória para publicar/agendar) e logo opcional nas informações da loja; páginas não têm imagem neste ciclo.
- Q: Que produtos podem aparecer nas coleções e seções públicas antes da publicação de produto na vitrine (P2-15)? → A: Neste ciclo, elegível = produto com status `active` no Catalog; rascunho e arquivado são omitidos. O Ciclo 3 acrescenta a exigência de publicação na vitrine. A projeção pública traz só ID, nome e slug.
- Q: Como as imagens de conteúdo devem ser servidas ao público? → A: Por rota pública do backend que resolve a loja, confere que a imagem pertence à versão publicada e vigente e lê do storage; a URL contém o ID da imagem, que muda a cada envio, permitindo cache longo e imutável. O bucket continua privado.
- Q: Qual o tempo máximo de cache das respostas públicas de conteúdo? → A: 60 segundos, reduzido para não passar do próximo início/fim de agendamento que afete a resposta; `404` público com `no-store`.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Lojista associa imagens ao conteúdo e publica banners (Priority: P1)

O lojista envia a imagem de um banner e o logo da loja, troca ou remove a imagem, e consulta a imagem pelo painel. Com imagem, o banner finalmente pode ser publicado ou agendado.

**Why this priority**: sem imagem nenhum banner é publicável (ADR-028); a mídia é pré-requisito da leitura pública dos banners e das seções `hero_banners`.

**Independent Test**: enviar uma imagem válida para um banner em rascunho, conferir que o metadado aparece na leitura administrativa, publicar o banner com sucesso e ler a imagem pelo painel; enviar arquivo inválido e confirmar a rejeição sem alterar o banner.

**Acceptance Scenarios**:

1. **Given** um banner em rascunho sem imagem, **When** o lojista com `storefront.content.manage` envia um JPEG, PNG ou WebP válido de até 5 MiB, **Then** a imagem fica associada ao rascunho do banner e a resposta traz tipo, tamanho e instante do envio, sem o binário nem a chave de storage.
2. **Given** um banner com imagem no rascunho, **When** o lojista publica ou agenda o banner, **Then** a operação é aceita e a versão publicada passa a apontar para essa imagem.
3. **Given** um arquivo vazio, maior que 5 MiB ou cujo conteúdo não é JPEG/PNG/WebP (independentemente do tipo declarado), **When** é enviado, **Then** a requisição é rejeitada com erro de validação específico e nenhuma referência é criada nem alterada.
4. **Given** um banner publicado com imagem A, **When** o lojista troca a imagem do rascunho para B, **Then** a leitura pública continua servindo A até o banner ser publicado de novo; após republicar, passa a servir B e A deixa de ser referenciada.
5. **Given** um usuário sem `storefront.content.manage` (por exemplo `auditor`) ou sem sessão, **When** tenta enviar, trocar ou remover imagem, **Then** recebe `403`/`401` e nada muda; com `storefront.content.read` consegue ler a imagem pelo painel.
6. **Given** um banner de outra loja, **When** o lojista tenta enviar, ler ou remover a imagem informando o ID desse banner, **Then** recebe `404` sem revelar a existência do item.
7. **Given** uma falha do object storage durante o envio, **When** o lojista envia a imagem, **Then** a requisição falha com erro de indisponibilidade, nenhuma referência nova é gravada e o estado anterior (imagem antiga ou ausência) permanece.
8. **Given** informações da loja em rascunho, **When** o lojista envia, troca ou remove o logo, **Then** só o rascunho muda; publicar as informações copia o logo (ou a ausência dele) para a versão publicada; o logo é opcional e não bloqueia a publicação.
9. **Given** um banner com imagem no rascunho e nenhuma versão publicada que a referencie, **When** o lojista remove a imagem, **Then** a referência é apagada e o objeto é removido do storage; o banner volta a não ser publicável.

---

### User Story 2 - Leitor público vê informações da loja, páginas e banners vigentes (Priority: P1)

Um visitante (sem autenticação) acessa a loja pelo slug público e obtém as informações publicadas da loja, a lista/leitura das páginas publicadas e os banners vigentes por posição, com as imagens servidas de forma pública.

**Why this priority**: é o primeiro contrato público da Parte 2 e o gate do ciclo ("leitor público resolve a loja com segurança e recebe apenas conteúdo vigente").

**Independent Test**: com uma loja aberta e conteúdo publicado, rascunho e agendado, chamar as rotas públicas pelo slug e verificar que só o publicado e vigente aparece; repetir com loja fechada, slug inexistente e domínio pendente e verificar respostas indistinguíveis.

**Acceptance Scenarios**:

1. **Given** uma loja com vitrine aberta e informações publicadas, **When** um visitante consulta as informações pelo slug, **Then** recebe a versão publicada (nome, descrição, contatos, endereço, redes sociais, SEO e logo quando houver), nunca o rascunho.
2. **Given** uma loja fechada, um slug inexistente ou um host de domínio `pending`, **When** um visitante consulta qualquer rota pública, **Then** recebe a mesma resposta `404` sem distinguir os casos.
3. **Given** páginas em `draft`, `published` e `scheduled` (dentro e fora da janela), **When** o visitante lista ou lê páginas pelo slug da página, **Then** só recebe as `published` e as `scheduled` com `início <= agora < fim`; as demais respondem `404` na leitura individual e não aparecem na lista.
4. **Given** banners de várias posições e estados, **When** o visitante consulta os banners, **Then** recebe só os vigentes, agrupados/filtrados por posição e ordenados pela ordem definida pelo lojista, cada um com título, subtítulo, destino e imagem pública da versão publicada.
5. **Given** um banner agendado cujo início ainda não chegou, **When** o visitante consulta banners ou a imagem desse banner, **Then** nem o banner nem sua imagem são servidos.
6. **Given** qualquer resposta pública, **When** inspecionada, **Then** não contém IDs de tenant, chaves de storage, autor/ator da publicação, rascunho, instantes internos de auditoria nem dados de outros contextos além dos necessários.
7. **Given** uma requisição que tenta informar ID de tenant (cabeçalho, query ou corpo), **When** processada, **Then** o valor é ignorado; a loja é resolvida apenas pelo slug ou pelo domínio `verified`.

---

### User Story 3 - Leitor público vê a homepage, seções e coleções em ordem (Priority: P2)

O visitante obtém a homepage publicada com suas seções na ordem definida pelo lojista, cada seção resolvida para conteúdo público (banners vigentes, coleção publicada, produtos em destaque, texto), e pode abrir uma coleção publicada pelo slug.

**Why this priority**: completa a leitura pública do conteúdo; depende da US2 (resolução da loja e banners vigentes).

**Independent Test**: publicar homepage com uma seção de cada tipo; ler a homepage pública e verificar ordem, resolução das seções e ausência de rascunho; incluir produto arquivado/em rascunho no catálogo e coleção em rascunho, e verificar que não aparecem.

**Acceptance Scenarios**:

1. **Given** uma homepage publicada com seções `hero_banners`, `featured_collection`, `featured_products` e `text`, **When** o visitante consulta a homepage, **Then** recebe as seções da versão publicada na ordem definida, cada uma com o conteúdo público correspondente.
2. **Given** uma homepage nunca publicada ou retirada, **When** o visitante consulta, **Then** recebe uma homepage vazia (sem seções) e não o rascunho.
3. **Given** uma seção `featured_collection` que aponta para uma coleção em `draft`, **When** a homepage pública é lida, **Then** a seção é omitida (não vaza nome nem itens da coleção).
4. **Given** coleções ou seções de produtos que referenciam produtos com status diferente do elegível no catálogo, **When** a leitura pública acontece, **Then** esses produtos são omitidos e a ordem relativa dos demais é preservada.
5. **Given** uma seção `hero_banners` sem nenhum banner vigente na posição, **When** a homepage pública é lida, **Then** a seção é omitida.
6. **Given** uma coleção publicada, **When** o visitante a consulta pelo slug, **Then** recebe nome, descrição e produtos elegíveis em ordem; uma coleção em `draft` ou inexistente responde `404`.
7. **Given** qualquer produto exibido em seção/coleção pública, **When** inspecionado, **Then** traz só identificação pública mínima, nunca custo, margem, materiais, fornecedor, saldo de estoque ou dados administrativos.

---

### User Story 4 - Respostas públicas cacheáveis sem antecipar conteúdo (Priority: P3)

Respostas públicas e imagens públicas carregam metadados SEO e diretivas de cache que permitem a um CDN/navegador reutilizá-las sem nunca servir conteúdo agendado antes do início nem manter conteúdo após o fim da vigência além do limite documentado.

**Why this priority**: requisito de P2-10; melhora desempenho, mas a correção funcional vem das US2/US3.

**Independent Test**: com conteúdo agendado para começar em N segundos, verificar que a diretiva de cache da resposta pública não ultrapassa N; verificar que imagens públicas com chave imutável recebem cache longo; verificar que o OpenAPI descreve todos os campos públicos e SEO.

**Acceptance Scenarios**:

1. **Given** uma resposta pública de conteúdo, **When** emitida, **Then** traz diretiva de cache pública com tempo máximo de 60 segundos, nunca maior que o tempo restante até o próximo início ou fim de agendamento que afete aquela resposta.
2. **Given** uma imagem pública servida por referência que muda a cada envio, **When** emitida, **Then** pode receber cache longo e imutável, porque uma troca de imagem gera outra referência.
3. **Given** uma resposta `404` pública (loja fechada, inexistente, item não vigente), **When** emitida, **Then** usa `no-store`, para que abrir a loja ou publicar o item apareça dentro do limite documentado.
4. **Given** informações da loja e páginas publicadas, **When** lidas publicamente, **Then** trazem título e descrição SEO quando definidos, e o contrato público documenta os campos e o fallback (por exemplo, título SEO ausente → cliente usa o nome/título).

### Edge Cases

- Envio de imagem para banner/item excluído entre a validação e a gravação: nenhuma referência órfã; o objeto enviado é removido do storage.
- Falha ao apagar objeto antigo no storage depois de trocar ou remover a referência: a operação no banco permanece válida; o objeto fica órfão no bucket, sem aparecer em nenhuma API, e a falha é registrada em log sem a chave de outro tenant em resposta.
- Exclusão de banner (só em `draft`) com imagem: a referência some com o banner e o objeto é removido do storage depois da exclusão.
- Retirar banner publicado: a imagem da versão publicada deixa de ser referenciada e seu objeto é removido se o rascunho não a usar.
- Requisições concorrentes de envio para o mesmo item: o resultado final é uma única imagem no rascunho; objetos perdedores não ficam referenciados.
- Leitura pública de imagem cujo objeto sumiu do storage ou com storage indisponível: erro de indisponibilidade sem vazar detalhes; nunca serve imagem de outro item.
- Corpo de página: retornado como texto puro (sem HTML interpretado pelo backend); a responsabilidade de escapar na renderização é do cliente e está documentada.
- Slug com maiúsculas/espaços nas rotas públicas: normalizado da mesma forma que o resolvedor do Ciclo 1.
- Paginação/limites: listas públicas têm limite máximo documentado (páginas, banners por posição, seções ≤ 30, itens de coleção ≤ 200).
- Agendamento que termina exatamente agora (`fim == agora`): não vigente.

## Requirements *(mandatory)*

### Functional Requirements

**Mídia (P2-06, P2-07)**

- **FR-001**: O sistema MUST guardar as imagens de conteúdo no object storage pelo módulo compartilhado `media` (mesma validação de formato por assinatura, mesmo limite de 5 MiB, mesma porta e adapter S3 das fotos do catálogo e de materiais), sem depender do Catalog.
- **FR-002**: O banco MUST guardar apenas chave de storage, formato, tamanho, instante do envio e o tenant dono; nunca o binário. Chaves MUST conter o tenant e ser novas a cada envio.
- **FR-003**: Cada envio MUST validar o arquivo antes de chamar o storage, enviar ao storage fora de transação do banco e só então gravar a referência; se a gravação falhar, o objeto enviado MUST ser removido. Falha de storage MUST NOT criar nem alterar referência (nenhuma referência órfã publicada).
- **FR-004**: A imagem MUST pertencer à versão (rascunho ou publicada) do item: editar/trocar a imagem altera só o rascunho; publicar copia a referência do rascunho para a versão publicada; um objeto só é removido do storage quando nenhuma versão o referencia.
- **FR-005**: O sistema MUST expor rotas administrativas para enviar/trocar, ler (conteúdo binário) e remover a imagem do banner e o logo das informações da loja (únicos itens com imagem neste ciclo; páginas não têm imagem), exigindo `storefront.content.manage` para escrita e `storefront.content.read` para leitura.
- **FR-006**: Arquivo vazio, acima de 5 MiB ou fora de JPEG/PNG/WebP MUST ser rejeitado com os códigos já usados nas fotos do projeto: vazio → `422 validation_error`, acima do limite → `422 photo_too_large`, tipo inválido → `422 unsupported_photo_type`; o corpo da requisição MUST ter limite de tamanho no transporte coerente com 5 MiB.
- **FR-007**: Operações de mídia MUST ser escopadas ao tenant autorizado pela sessão; IDs de itens de outra loja MUST responder `404` sem revelar existência.
- **FR-008**: Publicar ou agendar banner MUST exigir imagem no rascunho; sem imagem continua `409 banner_image_required`. Remover a imagem de um banner não altera sua versão publicada.
- **FR-009**: As leituras administrativas dos itens com imagem MUST expor os metadados da imagem do rascunho e da versão publicada (tipo, tamanho, instante), nunca a chave de storage.

**Leitura pública (P2-08, P2-09)**

- **FR-010**: O sistema MUST expor rotas públicas sob `/api/v1` que resolvem a loja pelo slug público via `StorefrontResolver` (que também cobre domínio `verified`; rotas por host ficam para quando houver verificação de posse — nenhuma operação grava `verified` hoje), sem autenticação, e nunca aceitam ID de tenant do cliente.
- **FR-011**: Loja inexistente, fechada ou acessada por domínio não verificado MUST produzir a mesma resposta `404` em todas as rotas públicas.
- **FR-012**: O sistema MUST servir publicamente: informações publicadas da loja; lista e leitura por slug das páginas vigentes; banners vigentes filtráveis por posição e ordenados; homepage publicada com seções resolvidas; coleção publicada por slug com produtos em ordem.
- **FR-013**: "Vigente" MUST seguir o ADR-028: `published`, ou `scheduled` com `início <= agora < fim` (fim opcional), calculado no instante da leitura em UTC, sem job.
- **FR-014**: Leituras públicas MUST usar somente a versão publicada (`version_kind = 'published'`); rascunhos, itens não vigentes, coleções em `draft` e homepage não publicada MUST NOT aparecer.
- **FR-015**: Seções da homepage MUST ser resolvidas assim: `hero_banners` → banners vigentes da posição, em ordem (seção omitida se vazia); `featured_collection` → coleção publicada com produtos elegíveis (omitida se a coleção não estiver publicada); `featured_products` → produtos elegíveis em ordem (omitida se nenhum for elegível); `text` → título e corpo.
- **FR-016**: Produtos exibidos em seções e coleções públicas MUST ser somente os elegíveis — neste ciclo, produtos com status `active` no Catalog (rascunho e arquivado são omitidos; o Ciclo 3/P2-15 acrescenta a exigência de publicação na vitrine) — e MUST expor apenas identificação pública mínima (ID, nome, slug), obtida do Catalog por porta/adapter explícito; nunca custo, margem, materiais, fornecedor, preço de custo, saldo de estoque ou status administrativo.
- **FR-017**: Imagens de conteúdo publicadas e vigentes MUST ser servidas por rota pública do backend sob `/api/v1`, que resolve a loja pelo slug/domínio verificado, confere que a imagem pertence à versão publicada e vigente do item e lê o objeto do storage; a URL pública identifica a imagem por um ID que muda a cada envio, e o bucket permanece privado (sem URL assinada nem caminho público); imagem de item não vigente, de rascunho ou de outra loja MUST NOT ser servida.
- **FR-018**: Respostas públicas MUST NOT conter ID de tenant, chave de storage, ator/instantes de auditoria, conteúdo em rascunho, nem detalhes internos de erro.
- **FR-019**: Listas públicas MUST ter limites máximos documentados e validados; parâmetros inválidos (por exemplo posição de banner desconhecida) MUST responder `422 validation_error` (convenção do projeto).

**SEO, cache e contrato (P2-10)**

- **FR-020**: O contrato público MUST documentar os campos SEO (título até 70, descrição até 160) de informações da loja e páginas, e o fallback recomendado quando ausentes.
- **FR-021**: Respostas públicas de conteúdo MUST trazer `Cache-Control` público com `max-age` de no máximo 60 segundos, reduzido para não ultrapassar o próximo início ou fim de agendamento que altere aquela resposta; respostas `404` públicas MUST usar `Cache-Control: no-store`.
- **FR-022**: Imagens públicas servidas pela rota pública com ID que muda a cada envio MUST receber cache longo e imutável (por exemplo `public, max-age=31536000, immutable`); a política MUST ser documentada.
- **FR-023**: O OpenAPI MUST ganhar um contrato público (separado do administrativo) com todos os campos e códigos de erro das rotas públicas, e o contrato administrativo MUST ser atualizado com as rotas e campos de mídia; a validação OpenAPI do projeto MUST passar.
- **FR-024**: O ADR-028 (ou um novo ADR) MUST registrar as decisões de mídia, de serviço público de imagens, de elegibilidade de produto e de cache deste ciclo.

### Key Entities *(include if feature involves data)*

- **Imagem de conteúdo** (Content): referência a um objeto no storage pertencente a uma versão (rascunho/publicada) de um item de conteúdo; atributos: chave (privada), formato, tamanho, instante do envio, tenant.
- **Banner** (Content): passa a ter imagem por versão; publicação/agendamento exigem imagem no rascunho.
- **Informações da loja** (Content): versão publicada lida publicamente, com SEO e logo opcional por versão.
- **Página** (Content): versão publicada lida publicamente, com SEO; sem imagem neste ciclo.
- **Loja pública resolvida** (Storefront): resultado do resolvedor (slug ou domínio verificado + vitrine aberta); nunca exposto como ID.
- **Homepage pública / Seção pública / Coleção pública** (Storefront): projeções de leitura da versão publicada, com seções resolvidas e produtos elegíveis.
- **Produto público mínimo** (projeção do Catalog): ID, nome e slug de produto elegível, obtidos por porta.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: 100% dos cenários de rascunho, agendado fora da janela, coleção em `draft`, homepage não publicada e produto não elegível produzem ausência na resposta pública nos testes de integração com PostgreSQL real.
- **SC-002**: Loja fechada, slug inexistente e domínio pendente produzem respostas públicas idênticas (status e corpo) em todos os testes.
- **SC-003**: Nenhum teste de falha simulada de storage termina com referência gravada para objeto inexistente; nenhum envio inválido altera o estado do item.
- **SC-004**: Testes de isolamento mostram que uma loja não lê, envia nem remove imagem de outra, nem obtém publicamente imagem não vigente ou de rascunho.
- **SC-005**: Para conteúdo agendado a iniciar em N segundos, o tempo de cache declarado em toda resposta pública afetada é ≤ N em 100% dos testes.
- **SC-006**: Todas as rotas e campos públicos e de mídia estão no OpenAPI e a validação OpenAPI do projeto passa; todos os gates de CI passam.

## Assumptions

- O slug público é o slug do tenant (ADR-028); a resolução por host só aceita domínio `verified`, que nenhuma operação atual grava — na prática, a leitura pública usa o slug.
- A imagem do banner é obrigatória para publicar/agendar (clarificação do Ciclo 1); a máquina de estados não muda.
- Formatos, tamanho máximo e porta de storage são os do módulo `media` existente; não há redimensionamento, recorte nem geração de variações de imagem neste ciclo.
- Imagens de conteúdo são únicas por item/versão (sem galerias).
- Não há texto alternativo (alt) obrigatório; se adotado, é campo opcional de texto do item, validado por tamanho.
- O corpo das páginas e das seções `text` é texto armazenado como enviado; o backend não interpreta HTML/Markdown e documenta que o cliente deve escapar/sanitizar ao renderizar.
- O `max-age` das respostas públicas é de no máximo 60 segundos e limitado pelo próximo limite de agendamento (clarificação de 2026-12-27).
- Rate limit específico das rotas públicas fica para o Ciclo 9 (P2-42); este ciclo só garante limites de tamanho e paginação.
- O Ciclo 3 decidirá separadamente como servir as fotos do catálogo (P2-12); a decisão deste ciclo vale para imagens de conteúdo e pode ser reutilizada.
