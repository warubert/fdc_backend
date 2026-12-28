# Feature Specification: Conteúdo e edição da vitrine (Parte 2 — Ciclo 1)

**Feature Branch**: `feat/parte-2-ciclo-1-conteudo-vitrine`

**Created**: 2026-12-27

**Status**: Draft

**Input**: User description: "Ciclo 1 da Parte 2 do plano (docs/backend_parte_2_loja.md): P2-01 a P2-05 — registrar o modelo de conteúdo (informações da loja, páginas, banners, seções, coleções e publicação/agendamento); modelar configurações públicas da loja e identidade de slug/domínio; implementar casos de uso de informações, páginas e banners com draft/published/scheduled; implementar seções da homepage, ordenação e coleções de merchandising; expor CRUD administrativo para configurar e publicar conteúdo."

## Contexto

A Parte 1 entregou as APIs administrativas (identidade, catálogo, estoque, materiais, compras, clientes, cupons e notificações) e fechou o gate do Ciclo 27 (simplificação, ADR-027). A Parte 2 começa pela vitrine: antes de existir qualquer leitura pública, o lojista precisa preparar e publicar o conteúdo da loja por API administrativa.

Este ciclo cobre somente a preparação e a publicação administrativa do conteúdo. Não entram neste ciclo:

- leitura pública de conteúdo, homepage, catálogo ou preço (Ciclos 2 e 3);
- upload ou associação de imagens e mídia (Ciclo 2, P2-06/P2-07): banners, logo e páginas não têm imagem neste ciclo;
- publicação/retirada de produto na vitrine (P2-15, Ciclo 3);
- identidade de consumidor, carrinho, frete, pedidos e qualquer pagamento;
- telas de frontend.

Fronteiras de contexto (arquitetura §5.3 e §5.4): **Content Management** é dono das informações da loja, páginas institucionais e banners; **Storefront** é dono das configurações públicas da loja, do endereço público (slug/domínio), das seções da homepage, da ordem de exibição e das coleções de merchandising. Coleções e seções referenciam produtos do **Catalog** sem alterar o cadastro do catálogo e sem consultar tabelas privadas dele. Coleções de merchandising não são categorias taxonômicas.

## Clarifications

### Session 2026-12-27

- Q: Quais papéis recebem as permissões de conteúdo da vitrine? → A: `owner` e `administrator` leem e gerem todo o conteúdo e também o endereço público/configurações da loja; `catalog_manager` lê e gere conteúdo (informações, páginas, banners, coleções e homepage), mas não domínio nem configurações da loja; `auditor` só lê; os demais papéis não recebem.
- Q: Como tratar domínio próprio neste ciclo? → A: O lojista só registra o domínio, que fica pendente (`pending`) e nunca resolve a loja; a verificação de posse (DNS ou manual) fica para decisão futura; a resolução pública usa apenas o slug.
- Q: Qual é o slug público da loja? → A: O slug já existente do tenant, fixo neste ciclo (sem edição).
- Q: Banner pode ser publicado ou agendado sem imagem? → A: Não; banner só é publicável/agendável com imagem.
- Q: O que este ciclo entrega para publicação/agendamento de banner, já que imagem só chega no Ciclo 2? → A: As rotas de publicar, agendar e retirar banner existem no contrato; publicar/agendar responde `409` com código `banner_image_required` enquanto o banner não tiver imagem. A máquina de estados é a mesma das páginas e é exercitada nelas.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Preparar e publicar informações da loja (Priority: P1)

O lojista quer cadastrar as informações institucionais da loja (nome de exibição, descrição, contatos, endereço e redes sociais) e os metadados de SEO padrão, trabalhar em um rascunho e publicá-lo quando estiver pronto, sem que alterações em andamento substituam o que já está publicado.

**Why this priority**: toda leitura pública posterior depende das informações da loja; é o conteúdo mínimo de uma vitrine.

**Independent Test**: criar o rascunho das informações da loja, publicá-lo, alterar o rascunho e conferir que a versão publicada continua a anterior, com instante e autor da publicação registrados.

**Acceptance Scenarios**:

1. **Given** uma loja sem informações, **When** o lojista grava nome de exibição, descrição, e-mail e telefone de contato, **Then** as informações ficam em rascunho e nenhuma versão publicada existe.
2. **Given** um rascunho válido, **When** o lojista publica, **Then** a versão publicada passa a ser igual ao rascunho e registra o instante e o usuário que publicou.
3. **Given** informações publicadas, **When** o lojista altera o rascunho, **Then** a versão publicada não muda até a próxima publicação.
4. **Given** um rascunho com e-mail inválido, URL de rede social que não usa `https`, ou nome vazio, **When** o lojista tenta gravar, **Then** a operação é recusada com erro de validação e nada é alterado.

---

### User Story 2 - Páginas institucionais e banners com rascunho, agendamento e retirada (Priority: P1)

O lojista quer criar páginas institucionais (por exemplo "Sobre", "Trocas e devoluções") e banners promocionais, deixá-los em rascunho, publicá-los imediatamente ou agendá-los para um período, e retirá-los de publicação quando quiser. Banners só podem ser publicados ou agendados com imagem; como a imagem chega no Ciclo 2, neste ciclo o banner é preparado em rascunho e sua publicação é recusada de forma explícita.

**Why this priority**: páginas e banners são o conteúdo editorial central da vitrine e exercitam o ciclo de vida draft/published/scheduled exigido pelo plano.

**Independent Test**: criar uma página e um banner, agendar a página para um período futuro, publicá-la, retirá-la, conferir status, vigência e registros de auditoria de cada transição, e conferir que publicar ou agendar o banner sem imagem é recusado.

**Acceptance Scenarios**:

1. **Given** uma página nova com título, slug e corpo, **When** o lojista cria a página, **Then** ela fica em `draft`.
2. **Given** uma página em `draft`, **When** o lojista publica, **Then** ela passa a `published` com instante e autor da publicação.
3. **Given** uma página em `draft`, **When** o lojista agenda com início no futuro e fim depois do início, **Then** a página passa a `scheduled` e só é considerada vigente dentro do período.
4. **Given** um agendamento com fim anterior ou igual ao início, ou com fim no passado, **When** o lojista tenta agendar, **Then** a operação é recusada com erro de validação e o status não muda.
5. **Given** uma página ou banner `published` ou `scheduled`, **When** o lojista retira de publicação, **Then** o item volta a `draft`, o instante e o autor da retirada ficam registrados e o conteúdo deixa de ser vigente.
6. **Given** duas páginas da mesma loja, **When** o lojista tenta usar o mesmo slug nas duas, **Then** a segunda operação é recusada com conflito; lojas diferentes podem usar o mesmo slug de página.
7. **Given** um banner com URL de destino que não é relativa à loja nem `https`, **When** o lojista grava, **Then** a operação é recusada.
8. **Given** um item publicado, **When** o lojista edita seu conteúdo, **Then** a edição afeta o rascunho e a versão publicada continua a anterior até nova publicação.
9. **Given** um banner em `draft` sem imagem (neste ciclo todo banner está sem imagem), **When** o lojista tenta publicá-lo ou agendá-lo, **Then** a operação é recusada com `409` e código `banner_image_required`, e o banner continua em `draft`.

---

### User Story 3 - Coleções de merchandising e seções da homepage (Priority: P2)

O lojista quer montar coleções de merchandising (por exemplo "Verão 2027", "Mais vendidos") com produtos do catálogo em uma ordem escolhida, e compor a homepage com seções ordenadas (banners, coleção em destaque, produtos em destaque, texto), publicando a composição quando pronta.

**Why this priority**: organiza a vitrine e prepara a homepage pública do Ciclo 2; depende de catálogo existente, mas não do conteúdo editorial.

**Independent Test**: criar uma coleção com três produtos, reordená-los, criar seções da homepage que referenciam a coleção, reordenar as seções, publicar e conferir que nenhum dado do catálogo foi alterado.

**Acceptance Scenarios**:

1. **Given** produtos existentes no catálogo da loja, **When** o lojista cria uma coleção e adiciona produtos, **Then** a coleção guarda as referências na ordem informada e o cadastro dos produtos não muda.
2. **Given** uma coleção com produtos, **When** o lojista envia uma nova ordem completa, **Then** a coleção passa a ter exatamente essa ordem; ordem com produto repetido, ausente ou estranho à coleção é recusada sem alteração parcial.
3. **Given** um produto de outra loja ou inexistente, **When** o lojista tenta adicioná-lo a uma coleção, **Then** a operação é recusada como não encontrado, sem revelar se o produto existe em outra loja.
4. **Given** seções da homepage, **When** o lojista reordena as seções enviando a lista completa, **Then** a nova ordem é aplicada de forma atômica.
5. **Given** uma seção do tipo coleção em destaque, **When** a coleção referenciada é de outra loja ou não existe, **Then** a operação é recusada.
6. **Given** uma composição da homepage em rascunho, **When** o lojista publica, **Then** a composição publicada passa a ser a do rascunho, com instante e autor registrados.
7. **Given** uma coleção referenciada por qualquer seção da homepage (rascunho ou publicada), **When** o lojista tenta excluí-la, **Then** a operação é recusada com conflito até a seção ser removida do rascunho e a homepage ser republicada ou retirada.
8. **Given** uma coleção em `draft`, **When** o lojista a publica, **Then** ela passa a `published` com instante e autor registrados; retirá-la a devolve a `draft`.

---

### User Story 4 - Endereço público e configurações da loja (Priority: P2)

O lojista quer saber como a loja será encontrada publicamente (pelo slug já existente da loja, fixo neste ciclo), registrar opcionalmente um domínio próprio e definir as configurações públicas básicas (vitrine aberta ou fechada, moeda e fuso exibidos), sabendo que um domínio só funcionará depois de verificado, o que não acontece neste ciclo.

**Why this priority**: a resolução pública da loja (Ciclo 2) depende de regras explícitas de slug/domínio; o ciclo 1 precisa registrá-las e garantir unicidade.

**Independent Test**: registrar um domínio próprio, conferir que ele fica pendente e não resolve a loja; conferir que o slug resolve a loja apenas quando a vitrine está aberta; conferir que o mesmo domínio não pode ser registrado por duas lojas.

**Acceptance Scenarios**:

1. **Given** uma loja, **When** o lojista consulta o endereço público, **Then** vê o slug da loja e os domínios registrados com seus estados.
2. **Given** um domínio já registrado por outra loja, **When** o lojista tenta registrá-lo, **Then** a operação é recusada com conflito sem revelar qual loja o possui.
3. **Given** um domínio registrado (sempre `pending` neste ciclo), **When** a resolução pública é consultada por esse domínio, **Then** a loja não é resolvida, porque o domínio não está verificado.
4. **Given** uma vitrine fechada, **When** a resolução pública é consultada pelo slug, **Then** a loja não é resolvida.
5. **Given** um nome de domínio malformado (com esquema, caminho, porta, IP ou sem ponto), **When** o lojista tenta registrá-lo, **Then** a operação é recusada.
6. **Given** um `catalog_manager`, **When** tenta registrar domínio ou alterar as configurações da loja, **Then** recebe `403`.
7. **Given** um domínio registrado pela loja, **When** o lojista o remove, **Then** o domínio deixa de pertencer à loja e pode ser registrado por outra.

---

### User Story 5 - API administrativa protegida e documentada (Priority: P1)

Um frontend Admin futuro precisa operar todo o conteúdo e a composição da vitrine por API versionada, protegida por identidade, tenant e permissão, e descrita em OpenAPI.

**Why this priority**: é o aceite do P2-05 e o gate do ciclo ("conteúdo pode ser preparado e publicado por API").

**Independent Test**: exercitar por HTTP o rascunho, agendamento, publicação e retirada de cada tipo de conteúdo com um usuário autorizado, com um usuário sem permissão e com recursos de outra loja, e validar os contratos contra a OpenAPI.

**Acceptance Scenarios**:

1. **Given** um usuário sem a permissão de gestão de conteúdo, **When** tenta criar, editar, publicar ou retirar conteúdo, **Then** recebe `403` e nada é alterado.
2. **Given** um usuário com permissão apenas de leitura de conteúdo, **When** lista páginas, banners, coleções e seções, **Then** a leitura é permitida.
3. **Given** um recurso de conteúdo de outra loja, **When** um usuário autorizado tenta lê-lo, editá-lo, publicá-lo ou retirá-lo pelo ID, **Then** recebe a mesma resposta dada a um ID inexistente, sem alterar o recurso estrangeiro.
4. **Given** uma requisição sem autenticação, **When** chama qualquer rota administrativa de conteúdo, **Then** recebe `401`.
5. **Given** a OpenAPI do conteúdo administrativo, **When** os testes de contrato rodam, **Then** os exemplos de rascunho, agendamento, publicação e retirada são válidos.

---

### Edge Cases

- Agendamento com início no passado e fim no futuro: tratado como publicação imediata com fim agendado (status `scheduled` com vigência já iniciada), sem retroagir o instante de publicação registrado.
- Agendamento cujo fim já passou: o item continua `scheduled`, mas não é vigente; a vigência é calculada no momento da leitura, sem depender de job em segundo plano.
- Publicação repetida de um item já publicado sem mudanças no rascunho: idempotente; não cria nova versão nem novo evento de auditoria.
- Retirada de um item em `draft`: recusada como transição inválida (`409`).
- Produto do catálogo arquivado ou inativo em uma coleção: a referência é preservada na administração; a exclusão da exibição pública é regra das leituras públicas (Ciclos 2 e 3).
- Mesmo produto adicionado duas vezes à mesma coleção: recusado com conflito.
- Registro de mais de 5 domínios por loja: recusado com erro de validação.
- Criação repetida de banner ou seção (retry do cliente): não é idempotente e pode criar um item extra, que pode ser excluído enquanto não publicado; páginas, coleções e domínios repetidos são recusados pela unicidade de slug/hostname.
- Remoção do tenant inteiro: apaga em cascata todo o conteúdo e as referências da vitrine sem ser bloqueada pelas referências ao catálogo.
- Limites: coleção com mais de 200 produtos, homepage com mais de 30 seções, banner/página com textos além do tamanho máximo, ou listagens administrativas além dos limites de paginação vigentes são recusados.
- Exclusão de página ou banner publicado ou agendado: recusada; o item precisa ser retirado (voltar a `draft`) antes de ser excluído.
- Dois administradores publicando o mesmo item ao mesmo tempo: o resultado final é uma única publicação consistente, sem perda de rascunho.

## Requirements *(mandatory)*

### Functional Requirements

**Modelo e decisões (P2-01, P2-02)**

- **FR-001**: O projeto MUST registrar em ADR o modelo de conteúdo da vitrine: ownership por contexto (Content Management × Storefront × Catalog), entidades, campos editáveis, estados, transições, regras de agendamento/vigência, auditoria de publicação, e a regra de que conceitos centrais são campos tipados e relacionais, não JSON genérico.
- **FR-002**: O ADR MUST registrar as regras de identidade pública da loja: unicidade de slug e domínio, normalização, estados do domínio, regra de que domínio não verificado nunca é usado para resolução, ordem de resolução pública e comportamento de vitrine fechada.
- **FR-003**: O sistema MUST manter, por loja, as configurações públicas da vitrine: vitrine aberta/fechada (fechada por padrão), moeda exibida (BRL neste MVP) e fuso horário de exibição (fuso IANA brasileiro; padrão `America/Sao_Paulo`).
- **FR-004**: O sistema MUST permitir registrar, listar e remover domínios próprios por loja, normalizados em minúsculas, sem esquema/caminho/porta/IP, com unicidade global entre todas as lojas. Todo domínio registrado fica `pending`; não há verificação de posse neste ciclo, e nenhuma operação deste ciclo torna um domínio `verified`. O mecanismo de verificação (DNS ou manual da plataforma) é decisão futura registrada no ADR.
- **FR-005**: O sistema MUST oferecer uma regra de resolução da loja pública a partir do slug ou de domínio `verified` (neste ciclo, na prática, só pelo slug), usada pelas leituras públicas do Ciclo 2; a resolução nunca aceita identificador interno de tenant enviado pelo cliente e não resolve loja com vitrine fechada.
- **FR-006**: O slug público da loja MUST ser o slug já existente do tenant, único globalmente e fixo neste ciclo (sem operação de edição). A consulta administrativa do endereço público mostra esse slug.

**Informações, páginas e banners (P2-03)**

- **FR-007**: O sistema MUST manter as informações da loja (nome de exibição, descrição, e-mail e telefone de contato, endereço, links de redes sociais e metadados SEO padrão) com rascunho e versão publicada separados.
- **FR-008**: O sistema MUST permitir criar, editar, listar, consultar e excluir páginas institucionais com título, slug único por loja, corpo em texto e metadados SEO. O slug da página só pode mudar enquanto ela está em `draft`; em `published`/`scheduled` a mudança é recusada com conflito, para que uma edição não altere a URL pública sem publicação.
- **FR-009**: O sistema MUST permitir criar, editar, listar, consultar e excluir banners com título, texto opcional, URL de destino opcional e posição de exibição.
- **FR-010**: Páginas e banners MUST ter os estados `draft`, `published` e `scheduled`, com as transições: publicar (`draft`/`scheduled` → `published`, e `published` → `published` para republicar o rascunho alterado), agendar (`draft`/`published` → `scheduled`, e `scheduled` → `scheduled` para reagendar; início obrigatório e fim opcional) e retirar (`published`/`scheduled` → `draft`). Republicar ou reagendar sem nenhuma mudança é no-op idempotente, sem nova auditoria. Qualquer outra transição (por exemplo, retirar um item em `draft`) é recusada.
- **FR-010a**: Publicar ou agendar um banner MUST exigir imagem associada; sem imagem, a operação é recusada com `409` e código `banner_image_required`. Neste ciclo não há associação de imagem (Ciclo 2), então toda tentativa de publicar ou agendar banner é recusada, mas as rotas e o contrato já existem.
- **FR-011**: O sistema MUST recusar conteúdo inválido: campos obrigatórios vazios, textos acima dos limites, slugs fora do formato, e-mail inválido, URLs que não sejam `https` ou caminho relativo da loja, e agendamentos contraditórios (fim ≤ início ou fim no passado).
- **FR-012**: Cada publicação, agendamento e retirada MUST registrar instante e usuário autor, consultáveis pela auditoria administrativa existente.
- **FR-013**: Editar um item publicado ou agendado MUST alterar somente seu rascunho; a versão publicada só muda por nova publicação ou agendamento.
- **FR-014**: A vigência de um item MUST ser determinada no momento da consulta pelo estado e pelo período (UTC), sem depender de processo em segundo plano.

**Seções e coleções (P2-04)**

- **FR-015**: O sistema MUST permitir criar, editar, listar, consultar e excluir coleções de merchandising com nome, slug único por loja, descrição opcional e lista ordenada de produtos do catálogo da mesma loja. Coleções têm estado `draft`/`published`, com publicação e retirada auditadas; nome, descrição e produtos são editados diretamente (sem versão publicada separada). O slug de coleção só muda enquanto ela está em `draft`.
- **FR-016**: Adicionar produto a uma coleção MUST validar, por um contrato do Catalog, que o produto existe na mesma loja; produto inexistente ou de outra loja é recusado com a mesma resposta.
- **FR-017**: A ordem dos produtos em uma coleção e a ordem das seções da homepage MUST pertencer ao Storefront e ser alteradas por substituição completa e atômica da ordem.
- **FR-018**: O sistema MUST manter a composição da homepage como lista ordenada de seções tipadas — banners vigentes, coleção em destaque, produtos em destaque (lista ordenada de produtos) e bloco de texto — com rascunho e versão publicada separados, publicação auditada e retirada.
- **FR-019**: Operações de conteúdo, seção ou coleção MUST NOT alterar dados do Catalog, do Inventory ou de outro contexto, nem ler tabelas privadas de outro contexto.

**API administrativa (P2-05)**

- **FR-020**: O sistema MUST expor rotas administrativas versionadas em `/api/v1` para todo o conteúdo deste ciclo, resolvendo o tenant pela sessão autenticada.
- **FR-021**: As rotas MUST exigir permissões específicas da vitrine, separadas das permissões do catálogo: leitura de conteúdo, gestão de conteúdo (informações, páginas, banners, coleções e homepage) e gestão das configurações da loja (configurações públicas e domínios). Matriz: `owner` e `administrator` recebem as três; `catalog_manager` recebe leitura e gestão de conteúdo; `auditor` recebe só leitura; os demais papéis não recebem nenhuma. Ler configurações e domínios exige a permissão de leitura de conteúdo.
- **FR-022**: Recurso de outra loja MUST receber a mesma resposta de um recurso inexistente; nenhuma rota aceita identificador de tenant como autoridade.
- **FR-023**: O contrato OpenAPI do conteúdo administrativo MUST descrever todas as rotas, estados, erros e exemplos de rascunho, agendamento, publicação e retirada, e passar na validação de contratos do projeto.
- **FR-024**: Respostas de erro MUST seguir o formato de erro comum do projeto, sem expor SQL, detalhes internos ou existência de dados de outra loja.

### Key Entities *(include if feature involves data)*

- **StoreInformation** (Content Management): informações institucionais e SEO padrão da loja; uma por loja; rascunho e versão publicada; autor/instante da última publicação.
- **ContentPage** (Content Management): página institucional; slug único por loja; estado, período de vigência, rascunho e versão publicada.
- **Banner** (Content Management): peça promocional; estado, período de vigência, posição, URL de destino; imagem associada só no Ciclo 2.
- **StorefrontSettings** (Storefront): vitrine aberta/fechada, moeda e fuso de exibição; uma por loja.
- **StoreDomain** (Storefront): domínio próprio registrado por uma loja; único globalmente; estado de verificação.
- **StoreCollection** (Storefront): coleção de merchandising; slug único por loja; itens ordenados que referenciam produtos do Catalog.
- **Homepage** (Storefront): estado de publicação da composição da homepage da loja.
- **HomepageSection** (Storefront): seção tipada e ordenada da homepage (`hero_banners`, `featured_collection`, `featured_products`, `text`), em rascunho ou publicada.
- **StoreCollectionItem** (Storefront): referência ordenada de uma coleção a um produto do Catalog.
- **Publication audit**: registro de publicação, agendamento e retirada com ator, instante, entidade e ação.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: Um lojista autorizado consegue preparar e publicar informações da loja, uma página agendada, uma coleção e a homepage, e preparar um banner em rascunho (com publicação recusada por falta de imagem), usando somente a API administrativa, sem nenhuma edição direta de dados.
- **SC-002**: 100% das transições inválidas e agendamentos contraditórios cobertos pelos cenários de aceite são recusados sem alterar o estado anterior.
- **SC-003**: 100% das operações de publicação, agendamento e retirada deixam autor e instante consultáveis na auditoria.
- **SC-004**: Nos testes de isolamento, nenhuma rota de conteúdo permite ler, alterar, publicar ou referenciar recurso de outra loja, e a resposta para recurso estrangeiro é indistinguível da resposta para recurso inexistente.
- **SC-005**: Após qualquer sequência de operações de conteúdo e coleções, os dados de produtos do catálogo permanecem idênticos aos anteriores.
- **SC-006**: Um domínio não verificado nunca resolve a loja, e um domínio não pode pertencer a duas lojas, inclusive sob registros simultâneos.
- **SC-007**: Todas as rotas novas aparecem na OpenAPI com exemplos válidos e passam na validação de contratos do projeto.

## Assumptions

- Imagens de banners, logo e páginas ficam para o Ciclo 2 (P2-06/P2-07); neste ciclo os campos de mídia não existem. Banners exigem imagem para publicação (clarificação de 2026-12-27), então nenhum banner é publicável neste ciclo; seções do tipo `hero_banners` da homepage só exibirão banners vigentes nas leituras públicas.
- O corpo das páginas e o bloco de texto da homepage são texto simples ou Markdown armazenado como texto; renderização é responsabilidade do frontend futuro e sanitização de saída é regra das leituras públicas.
- Coleções e seções de produtos em destaque referenciam produtos (não variantes); a escolha de variantes exibidas e a filtragem de produtos não publicados/inativos pertencem às leituras públicas (Ciclos 2 e 3) e ao P2-15.
- A vigência de agendamento é avaliada no momento da leitura em UTC; não há job de publicação.
- A auditoria de publicação reutiliza o registro de auditoria administrativa existente (ADR-003), estendido com as novas ações e entidades.
- A resolução pública por slug/domínio é implementada como regra/caso de uso testável neste ciclo; a rota pública que a usa é entregue no Ciclo 2 (P2-08).
- Limites iniciais: nome/título até 120 caracteres, descrição/texto curto até 500, corpo de página e bloco de texto até 20.000, SEO title até 70 e SEO description até 160, coleção até 200 produtos, homepage até 30 seções, produtos em destaque até 24 por seção.
- Paginação administrativa segue os limites vigentes do projeto (`limit` até 100, `offset` até 10.000).
