# ADR-001: Fundação e ambiente local

## Status

Accepted. A exclusão de produção/BOM/custeio industrial do MVP foi
alterada pelo [ADR-017](ADR-017-escopo-industrial-parte-1.md): esse escopo
entra na Parte 1 pelos Ciclos 16 a 22.

## Contexto

O Ciclo 1 da Parte 1 precisa tornar o backend reproduzível localmente sem
antecipar autenticação, APIs HTTP, migrations de negócio ou decisões de
produção. O MVP é limitado às três entregas descritas nos planos: operação
administrativa, loja e vendas sem gateway, e integrações/pagamentos aprovados.
Frontend, SaaS Management/Platform Payments, produção/BOM/custeio industrial,
emissão fiscal e infraestrutura cloud específica permanecem fora deste MVP.

## Decisão

- Fixar Rust stable 1.100.1 em `rust-toolchain.toml` e declarar Rust 1.100 como
  MSRV no crate. O nightly ativo da máquina não será usado pelo projeto.
- Usar PostgreSQL 17.5 e SeaweedFS 4.57 como dependências de desenvolvimento
  local, com versões de imagem fixadas e volumes persistentes. SeaweedFS
  fornece apenas a API S3-compatível local; provedor e configuração de storage
  de produção continuam em aberto.
- Usar Docker Official Images quando disponíveis. PostgreSQL usa a imagem
  oficial do Docker Hub; SeaweedFS usa a imagem oficial publicada pelo próprio
  projeto no Docker Hub, pois não há Docker Official Image adequada. Imagens
  comunitárias são rejeitadas.
- Ler configuração tipada das variáveis de ambiente em todos os ambientes;
  carregar `.env` opcionalmente em desenvolvimento local. Segredos de
  staging/produção serão injetados pelo ambiente/gestor de segredos, sem
  arquivo versionado ou alteração de código.
- Valores de credenciais em `.env.example` e defaults do Compose são
  exclusivamente locais, não segredos de produção.
- Manter `main` fino e centralizar a composição inicial em `bootstrap`; Axum,
  pool SQLx e migrations serão introduzidos nos ciclos previstos no plano.

## Consequências

- `cargo check` e os comandos de qualidade usam uma toolchain estável e
  versionada.
- Uma pessoa pode iniciar dependências locais com Docker Compose sem
  configurar contas externas.
- A configuração não acopla staging/produção a um provedor de segredos
  específico.
- As imagens locais precisarão de atualização deliberada e validação quando
  novas versões forem adotadas.
- O ambiente precisa conseguir acessar `docker.io`. Credenciais de registry
  ficam no credential store local do Docker, fora do repositório.

## Alternativas consideradas

- Usar o nightly instalado por padrão na máquina: rejeitado por não ser uma
  base estável para build e CI.
- Usar LocalStack ou outro emulador amplo de cloud: rejeitado nesta etapa,
  pois apenas a API S3-compatível local é necessária.
- Usar MinIO no ambiente local: rejeitado porque o pull da imagem oficial
  indicada pelo projeto foi negado pelo Quay mesmo após autenticação.
- Escolher agora o provedor S3 de produção: adiado até existir requisito de
  deploy e decisão operacional.
- Usar imagens comunitárias em substituição às oficiais: rejeitado por reduzir
  a rastreabilidade da origem e da manutenção.

## Decisões que exigirão ADR antes da implementação

- Autenticação/sessões administrativas e isolamento multi-tenant/RLS: antes
  de P1-11.
- Matriz de permissões e papéis: definida antes de P1-16 no ADR-003.
- Unicidade de SKU, slug e opções de variantes: antes de P1-21.
- Política de estoque negativo, locais e precisão: antes de P1-26.
- Unidades/conversões de materiais, retenção de dados pessoais e regras de
  cupons: antes de seus respectivos itens P1-31, P1-41 e P1-46.
