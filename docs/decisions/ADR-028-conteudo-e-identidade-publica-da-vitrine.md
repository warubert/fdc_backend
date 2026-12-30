# ADR-028: Conteúdo e identidade pública da vitrine

## Status

Accepted em 27/12/2026 (Parte 2, Ciclo 1; P2-01 a P2-05). Altera o
[ADR-003](ADR-003-autorizacao-equipe-auditoria.md) com as permissões da vitrine.

Complementado pelo [ADR-029](ADR-029-midia-e-leitura-publica-da-vitrine.md)
(Ciclo 2): imagem do banner e logo, rotas públicas e cache. Desde então o `409
banner_image_required` vale só para banner sem imagem no rascunho.

Complementado pelo [ADR-030](ADR-030-catalogo-publico-e-publicacao-de-produto.md)
(Ciclo 3): publicação de produto na vitrine, com as mesmas permissões
`storefront.content.read` e `storefront.content.manage`.

Complementado pelo [ADR-037](ADR-037-ajustes-para-o-frontend-da-loja.md): razão social e CNPJ nas informações da loja.

Complementado pelo [ADR-038](ADR-038-topo-aviso-e-frete-gratis-na-loja.md): posição de banner
`store_header`, fora da homepage, e faixa de aviso nas informações da loja.

## Contexto

Antes de qualquer leitura pública, o lojista precisa preparar e publicar o
conteúdo da loja por API administrativa. A arquitetura separa Content
Management (§5.4) de Storefront (§5.3), e o produto continua sendo do Catalog.

## Decisões

### Ownership

| Contexto | Dono de |
| --- | --- |
| Content (`src/content`) | informações da loja, páginas institucionais, banners |
| Storefront (`src/storefront`) | configurações públicas, domínios, coleções de merchandising, homepage, ordem de exibição, resolução pública |
| Catalog | produto e variante; a vitrine guarda só o ID do produto |

Os contextos falam entre si por adapters explícitos
(`product_exists_on_connection`, `tenant_slug_on_connection`,
`tenant_id_by_slug_on_connection`, `record_audit_event_on_connection`). Os
domínios `content` e `storefront` não se importam; a lista de posições de banner
é duplicada e um teste garante a igualdade. Conceitos centrais são campos
tipados e relacionais, nunca JSON genérico. Coleções de merchandising não são
categorias.

### Entidades e campos

- **Informações da loja**: nome de exibição (obrigatório, até 120), descrição
  (500), e-mail, telefone, endereço (cidade e UF juntas, CEP normalizado),
  links `https` de Instagram, Facebook, TikTok, WhatsApp e YouTube, SEO título
  (70) e descrição (160).
- **Página**: slug único por loja, título (120), corpo em texto (20.000), SEO.
- **Banner**: posição (`home_hero`, `home_secondary`), ordem (0 a 1000),
  título, subtítulo (500), destino `https` ou caminho relativo iniciado por `/`.
- **Coleção**: nome, slug único por loja, descrição, até 200 produtos ordenados.
- **Homepage**: até 30 seções tipadas (`hero_banners`, `featured_collection`,
  `featured_products` com 1 a 24 produtos, `text`).

### Estados e transições

- Informações, páginas, banners e homepage guardam **rascunho e versão
  publicada separados** (`version_kind`). Editar muda só o rascunho.
- Páginas e banners: `draft`, `published`, `scheduled`. Publicar
  (`draft`/`scheduled`/`published` → `published`), agendar (início obrigatório,
  fim opcional, fim posterior ao início e a agora) e retirar
  (`published`/`scheduled` → `draft`). Excluir só em `draft`.
- Coleções: `draft`/`published`, com nome, descrição e itens editados
  diretamente. Exclusão recusada enquanto qualquer seção (rascunho ou
  publicada) referenciar a coleção.
- Slug de página e de coleção só muda em `draft`.
- Banner só é publicável ou agendável com imagem. Como a mídia chega no Ciclo 2,
  essas operações respondem hoje `409 banner_image_required`.
- Vigência é calculada no momento da leitura em UTC
  (`published`, ou `scheduled` com `início <= agora < fim`); não há job.
- Repetir publicar ou reagendar sem mudança é no-op sem auditoria; retirar um
  item em `draft` responde `409 invalid_transition`.

### Auditoria, concorrência e idempotência

Publicação, agendamento, retirada, mudança de configurações e registro/remoção
de domínio gravam evento em `audit_events` na mesma transação, com ator e
instante. Transições bloqueiam a linha do item (`FOR UPDATE`); configurações e
o limite de domínios usam advisory lock por loja; unicidade de slug, hostname e
posição é do banco. A criação de banner e de seção **não é idempotente**: um
retry cria outro item, excluível enquanto não publicado. Instantes do contrato
são segundos Unix (UTC), como nos cupons (ADR-010).

### Identidade pública

- O **slug público é o slug do tenant**, único globalmente e sem edição.
- **Domínios**: minúsculos, sem esquema, caminho, porta, IP, curinga ou
  `localhost`; únicos entre todas as lojas; no máximo 5 por loja. Todo domínio
  nasce `pending`, e **domínio não verificado nunca resolve a loja**. Nenhuma
  operação atual grava `verified`; o mecanismo de verificação de posse (DNS ou
  manual pela plataforma) é decisão futura. O conflito não revela o dono.
- **Configurações**: vitrine fechada por padrão, moeda BRL, fuso IANA
  brasileiro (padrão `America/Sao_Paulo`).
- **Ordem de resolução** (`StorefrontResolver`): por host, só domínio
  `verified`; por slug, o tenant dono do slug. Em ambos os casos a vitrine
  precisa estar aberta. Loja ausente, fechada ou pendente são indistinguíveis, e
  nenhuma entrada aceita ID de tenant. A rota pública que usa a regra é do
  Ciclo 2 (P2-08).

### Permissões

| Permissão | owner | administrator | catalog_manager | auditor |
| --- | --- | --- | --- | --- |
| `storefront.content.read` | sim | sim | sim | sim |
| `storefront.content.manage` | sim | sim | sim | não |
| `storefront.settings.manage` | sim | sim | não | não |

Os demais papéis não recebem nenhuma. Ler configurações e domínios exige
`storefront.content.read`.

## Consequências

- O Ciclo 2 lê a versão publicada por `version_kind = 'published'`, acrescenta a
  imagem do banner e a rota pública que usa o resolvedor.
- Produtos arquivados continuam referenciados; a exclusão da exibição pública é
  regra das leituras públicas (Ciclos 2 e 3).
- Sanitização do corpo (texto ou Markdown) é responsabilidade das leituras
  públicas.

## Alternativas consideradas

- Um único módulo `storefront`: mistura donos de dados distintos.
- Colunas `published_*` duplicadas ou histórico completo de versões: verboso ou
  fora do escopo.
- Job que muda o status no início e no fim do agendamento: efeito assíncrono sem
  necessidade.
- Slug de loja editável: exigiria redirecionamento e reserva de slugs antigos.

Contrato: [`openapi-admin-storefront.yaml`](../openapi-admin-storefront.yaml).
