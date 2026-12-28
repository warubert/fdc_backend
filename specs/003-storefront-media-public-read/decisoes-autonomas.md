# Decisões autônomas — Parte 2, Ciclo 2 (mídia e leitura pública de conteúdo)

Decisões tomadas sem consulta ao usuário depois da etapa de clarificação. Formato: fase, contexto, opções, escolha, justificativa.

## D1 — Plan: rotas públicas só por slug neste ciclo

- **Contexto**: FR-010 citava resolução por slug e por host de domínio `verified`; nenhuma operação grava `verified` (ADR-028) e a verificação de posse é decisão futura.
- **Opções**: (a) rotas por `Host` além do slug; (b) só slug, mantendo a resolução por host no `StorefrontResolver` sem rota.
- **Escolha**: (b). FR-010 ajustado.
- **Justificativa**: não cria superfície pública sem caso de uso testável; o resolvedor já cobre a regra para quando a verificação existir.

## D2 — Plan: imagens como registros próprios do Content referenciados por versão

- **Contexto**: FR-004 exige imagem por versão (rascunho/publicada) e remoção do objeto só quando nenhuma versão o referencia.
- **Opções**: colunas de chave nas versões (padrão das fotos únicas do catálogo); tabela `content_images` com FK composta.
- **Escolha**: `content_images` + `image_id`/`logo_image_id` nas versões (research R1).
- **Justificativa**: ID estável por envio serve à URL pública com cache imutável; FK composta impede cross-tenant; coleta de órfãs simples.

## D3 — Plan: novo ADR-029 em vez de reescrever o ADR-028

- **Escolha**: ADR-029 (mídia, leitura pública, cache), com nota no ADR-028.
- **Justificativa**: ADR aceito não deve ser reescrito; o novo complementa.

## D4 — Plan: homepage não publicada responde 200 com seções vazias

- **Contexto**: spec US3.2 pede "homepage vazia" e não o rascunho.
- **Escolha**: `200 { sections: [] }`; informações da loja não publicadas → 404 (não há conteúdo mínimo a mostrar).
- **Justificativa**: homepage é sempre "existente" para uma loja aberta; evita que o cliente trate loja aberta como inexistente.

## D5 — Plan: imagem pública em cache imutável continua acessível pela URL antiga após retirada

- **Contexto**: cache longo e imutável (clarify) implica que CDN/navegador podem servir a imagem já obtida depois da retirada do banner.
- **Escolha**: aceitar e documentar no ADR-029; o backend passa a responder 404 para a URL e as respostas de conteúdo deixam de citá-la em até 60 s.
- **Justificativa**: a imagem já foi pública; consequência direta da opção escolhida no clarify.

## D6 — Plan: envio/remoção de imagem sem evento de auditoria

- **Escolha**: não auditar envio/remoção (como fotos do catálogo e do material); publicação continua auditada.
- **Justificativa**: consistência com o projeto; não amplia o CHECK de auditoria.

## D7 — Analyze R1: testes não-ignorados semeiam imagens por SQL

- **Contexto**: sem SeaweedFS nos testes comuns, publicar banner com imagem por HTTP exigiria upload bem-sucedido.
- **Opções**: tornar todos os testes de banner/homepage `#[ignore]`; fake de storage no `build_app`; semear `content_images` por SQL no fixture.
- **Escolha**: semear por SQL (só nos testes); fluxos de upload real ficam no teste `#[ignore]` com SeaweedFS, rodado explicitamente na CI.
- **Justificativa**: mantém a cobertura de leitura pública no `cargo test` padrão sem alterar o bootstrap de produção.

## D8 — Analyze R1: porta `PublicStoreResolution` no Content

- **Contexto**: leituras públicas do Content precisam resolver a loja sem lógica no handler nem leitura de tabela do Storefront.
- **Escolha**: porta na aplicação do Content implementada para `StorefrontResolver` (research R10a).
- **Justificativa**: inversão de dependência; um caso de uso por handler; regra de resolução única.

## D9 — Implement: `BannerContent`/`StoreInformation` guardam o metadado da imagem

- **Contexto**: o data-model previa o ID da imagem na versão; as visões admin e públicas precisam de tipo, tamanho e instante.
- **Opções**: só o ID e uma segunda consulta para os metadados; o value object `ContentImageMetadata` (sem chave de storage) no conteúdo.
- **Escolha**: o metadado, lido por `JOIN` com `content_images`; o banco continua guardando só o ID na versão.
- **Justificativa**: uma leitura só, sem expor a chave e sem mudar o schema.

## D10 — Implement: métodos de imagem no `ContentRepository` e leituras públicas em submódulos

- **Contexto**: a porta de imagens participa das mesmas transações de banner e informações.
- **Opções**: porta `ContentImageRepository` separada; métodos no `ContentRepository`.
- **Escolha**: métodos no `ContentRepository`; leituras públicas em `content/application/public.rs` e `storefront/application/public.rs`.
- **Justificativa**: a gravação da referência e a coleta de órfãs são atômicas com a mudança do item.

## D11 — Implement: `PublicStoreResolution` recebe o slug

- **Contexto**: research R10a citava `PublicStoreAddress`; só há rotas por slug (D1).
- **Escolha**: `resolve_store(slug: &str)`.
- **Justificativa**: não expõe variante de host sem chamador.

## D12 — Implement: paginação pública de páginas filtrada na aplicação

- **Contexto**: a vigência é regra do domínio; paginar em SQL duplicaria a regra.
- **Opções**: `WHERE` de vigência em SQL; carregar os resumos publicados e filtrar/paginar na aplicação.
- **Escolha**: aplicação, ordenado por título e id.
- **Justificativa**: uma única definição de "vigente"; o volume de páginas institucionais é pequeno (registrado no ADR-029).

## D13 — Implement: `ContentError::ImageMissing` responde `404`

- **Contexto**: remover imagem inexistente precisa de um erro.
- **Escolha**: `404 not_found`.
- **Justificativa**: igual às fotos do catálogo; repetir a remoção é previsível.

## D14 — Implement: desvio da ordem TDD em parte das tarefas de teste

- **Contexto**: em T002–T004 os testes falharam antes da implementação. Em T009, T010, T015, T016, T017, T020, T021 e T024 a implementação foi escrita antes dos testes, sem observar a falha inicial.
- **Escolha**: manter o código, escrever e executar os testes e registrar o desvio aqui e no relatório final.
- **Justificativa**: o desvio não pode ser desfeito sem encenar um Red; fica declarado para revisão.

## D15 — Implement: SeaweedFS temporário para o teste ignorado

- **Contexto**: o SeaweedFS do Compose estava sem volume livre (11/11) e respondeu `503` no envio; os buckets órfãos existentes não ocupavam volumes.
- **Opções**: apagar dados do serviço local compartilhado; não executar o teste; subir uma instância temporária própria.
- **Escolha**: contêiner temporário `fdc-ciclo2-tmp-seaweedfs` (mesma imagem oficial, porta 18333), removido ao final.
- **Justificativa**: não toca em dados preexistentes; é limitação de ambiente, não regressão.

## Correções do code review (2026-12-27, com autorização do usuário)

Feitas com TDD: teste escrito e visto falhar antes de cada correção.

- **R1 — Commit ambíguo no envio de imagem/logo**: um erro na gravação apagava sempre o objeto enviado, mesmo quando o banco já tinha efetivado o commit, deixando referência para objeto inexistente. Agora o caso de uso consulta `image_object`: registrada → sucesso e o objeto fica; ausente → apaga; consulta falhou → mantém o objeto (órfão no pior caso). Testes `an_ambiguous_commit_keeps_the_object_the_reference_points_to` e `an_unknown_write_outcome_keeps_the_uploaded_object`.
- **R2 — Slug com byte nulo respondia 503**: o resolvedor recusa slug vazio, com mais de 255 bytes ou com caractere de controle; leituras públicas de página e de coleção recusam slug fora de `^[a-z0-9-]{1,80}$` antes de consultar o banco. Todos respondem `404`. Testes unitários e HTTP (`%00`, `lo%00ja`, `/pages/%00`, `/collections/%00`).
- **R3 — Imagem pública varria todos os banners**: nova porta `ContentRepository::published_image_references` consulta só os banners publicados que usam a imagem e se ela é o logo publicado. Teste `a_public_image_is_checked_without_loading_every_banner`; consulta PostgreSQL exercitada pelo teste `#[ignore]` com SeaweedFS.
- **R4 — Testes espelhados**: os testes de `application/public.rs` (Content e Storefront) foram movidos para `tests/unit/content/application/public.rs` e `tests/unit/storefront/application/public.rs`; os fakes compartilhados ficaram `pub(super)`.
- **R5 — Verificação do desvio de TDD (D14)**: 10 mutações deliberadas, uma por comportamento central das tarefas T009, T010, T015, T016, T017, T020, T021 e T024. Em todas, o teste da tarefa falhou; o código foi restaurado depois de cada mutação.
- **Não corrigidos, mantidos documentados**: cache imutável da imagem após retirada (D5, ADR-029) e objeto órfão sem log quando o cliente desconecta durante o envio.
