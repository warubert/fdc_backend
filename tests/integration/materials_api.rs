//! Foto do material (ADR-027, ciclo R8) com PostgreSQL e SeaweedFS reais.
//!
//! Opt-in: exige `TEST_DATABASE_URL` (base dedicada), as variáveis de `AppConfig` e o SeaweedFS
//! local em `TEST_S3_ENDPOINT`. Cada execução usa tenants, usuários e um bucket temporário
//! exclusivos e remove tudo ao terminar:
//!
//! ```bash
//! cargo test --locked --test materials_api material_photo_is_stored_in_object_storage -- --ignored
//! ```

use argon2::{Argon2, PasswordHasher};
use fdc_backend::{
    bootstrap::{build_app, connect_database, run_migrations},
    config::AppConfig,
};
use reqwest::{Client, StatusCode, header};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{env, error::Error};
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

const PASSWORD: &str = "materials-test-password-123";
const JPEG_PHOTO: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F'];
const PNG_PHOTO: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00];
const PHOTO_MAX_BYTES: usize = 5 * 1024 * 1024;

struct Fixture {
    tenant_id: Uuid,
    foreign_tenant_id: Uuid,
    owner_id: Uuid,
    owner_email: String,
    reader_id: Uuid,
    reader_email: String,
    foreign_material_id: Uuid,
}

impl Fixture {
    fn new() -> Self {
        let suffix = Uuid::new_v4();
        Self {
            tenant_id: Uuid::new_v4(),
            foreign_tenant_id: Uuid::new_v4(),
            owner_id: Uuid::new_v4(),
            owner_email: format!("materials-owner-{suffix}@example.test"),
            reader_id: Uuid::new_v4(),
            reader_email: format!("materials-reader-{suffix}@example.test"),
            foreign_material_id: Uuid::new_v4(),
        }
    }
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and local SeaweedFS at TEST_S3_ENDPOINT"]
async fn material_photo_is_stored_in_object_storage() {
    let database_url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("TEST_DATABASE_URL must point to a dedicated test database"));
    let database = connect_database(&database_url)
        .await
        .unwrap_or_else(|_| panic!("test database must be available"));
    run_migrations(&database)
        .await
        .unwrap_or_else(|_| panic!("test database migrations must apply"));
    let storage = test_storage_client().await;
    let bucket = format!("fdc-material-photos-{}", Uuid::new_v4());
    storage
        .create_bucket()
        .bucket(&bucket)
        .send()
        .await
        .unwrap_or_else(|error| panic!("temporary photo bucket must be created: {error}"));
    let fixture = std::sync::Arc::new(Fixture::new());
    let result = match insert_fixture(&database, &fixture).await {
        // O fluxo roda numa task: uma asserção que falha vira erro aqui, e a limpeza abaixo
        // acontece mesmo assim, sem deixar bucket nem registros para trás.
        Ok(()) => {
            let (fixture, storage, bucket) = (fixture.clone(), storage.clone(), bucket.clone());
            tokio::spawn(async move { run_server(&fixture, &storage, &bucket).await })
                .await
                .unwrap_or_else(
                    |error| Err(format!("material photo flow panicked: {error}").into()),
                )
        }
        Err(error) => Err(error),
    };
    let cleanup = cleanup_fixture(&database, &fixture).await;
    let bucket_cleanup = remove_bucket(&storage, &bucket).await;
    database.close().await;
    cleanup.unwrap_or_else(|error| panic!("materials API fixtures must be removed: {error}"));
    bucket_cleanup
        .unwrap_or_else(|error| panic!("temporary photo bucket must be removed: {error}"));
    result.unwrap_or_else(|error| panic!("material photo flow failed: {error}"));
}

async fn insert_fixture(database: &PgPool, fixture: &Fixture) -> TestResult<()> {
    sqlx::query(
        "INSERT INTO tenants (id, name, slug) \
         VALUES ($1, 'Materials A', $2), ($3, 'Materials B', $4)",
    )
    .bind(fixture.tenant_id)
    .bind(format!("materials-a-{}", fixture.tenant_id))
    .bind(fixture.foreign_tenant_id)
    .bind(format!("materials-b-{}", fixture.foreign_tenant_id))
    .execute(database)
    .await?;
    let password_hash = Argon2::default()
        .hash_password(PASSWORD.as_bytes())?
        .to_string();
    for (user_id, email, is_owner, role) in [
        (fixture.owner_id, &fixture.owner_email, true, "owner"),
        (
            fixture.reader_id,
            &fixture.reader_email,
            false,
            "inventory_manager",
        ),
    ] {
        sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
            .bind(user_id)
            .bind(email)
            .bind(&password_hash)
            .execute(database)
            .await?;
        sqlx::query(
            "INSERT INTO memberships (user_id, tenant_id, is_owner, role_key) \
             VALUES ($1, $2, $3, $4)",
        )
        .bind(user_id)
        .bind(fixture.tenant_id)
        .bind(is_owner)
        .bind(role)
        .execute(database)
        .await?;
    }
    let foreign_category: Uuid = sqlx::query_scalar(
        "INSERT INTO materials_categories (tenant_id, name) VALUES ($1, 'Aviamentos') \
         RETURNING id",
    )
    .bind(fixture.foreign_tenant_id)
    .fetch_one(database)
    .await?;
    sqlx::query(
        "INSERT INTO materials (id, tenant_id, category_id, name, base_unit_code, unit_dimension) \
         VALUES ($1, $2, $3, 'Botão estrangeiro', 'unit', 'count')",
    )
    .bind(fixture.foreign_material_id)
    .bind(fixture.foreign_tenant_id)
    .bind(foreign_category)
    .execute(database)
    .await?;
    Ok(())
}

async fn cleanup_fixture(database: &PgPool, fixture: &Fixture) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM auth_sessions WHERE user_id IN ($1, $2)")
        .bind(fixture.owner_id)
        .bind(fixture.reader_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM tenants WHERE id IN ($1, $2)")
        .bind(fixture.tenant_id)
        .bind(fixture.foreign_tenant_id)
        .execute(database)
        .await?;
    sqlx::query("DELETE FROM users WHERE id IN ($1, $2)")
        .bind(fixture.owner_id)
        .bind(fixture.reader_id)
        .execute(database)
        .await?;
    Ok(())
}

async fn test_storage_client() -> aws_sdk_s3::Client {
    let endpoint =
        env::var("TEST_S3_ENDPOINT").unwrap_or_else(|_| "http://127.0.0.1:8333".to_owned());
    let access_key =
        env::var("TEST_S3_ACCESS_KEY_ID").unwrap_or_else(|_| "fdc-local-access-key".to_owned());
    let secret_key =
        env::var("TEST_S3_SECRET_ACCESS_KEY").unwrap_or_else(|_| "fdc-local-secret-key".to_owned());
    let credentials =
        aws_credential_types::Credentials::new(access_key, secret_key, None, None, "fdc-test");
    let shared = aws_config::defaults(aws_config::BehaviorVersion::latest())
        .region(aws_config::Region::new("us-east-1"))
        .credentials_provider(credentials)
        .load()
        .await;
    aws_sdk_s3::Client::from_conf(
        aws_sdk_s3::config::Builder::from(&shared)
            .endpoint_url(endpoint)
            .force_path_style(true)
            .build(),
    )
}

async fn stored_keys(storage: &aws_sdk_s3::Client, bucket: &str) -> TestResult<Vec<String>> {
    let listed = storage.list_objects_v2().bucket(bucket).send().await?;
    let mut keys = listed
        .contents()
        .iter()
        .filter_map(|object| object.key().map(str::to_owned))
        .collect::<Vec<_>>();
    keys.sort();
    Ok(keys)
}

async fn remove_bucket(storage: &aws_sdk_s3::Client, bucket: &str) -> TestResult<()> {
    for key in stored_keys(storage, bucket).await? {
        storage
            .delete_object()
            .bucket(bucket)
            .key(key)
            .send()
            .await?;
    }
    storage.delete_bucket().bucket(bucket).send().await?;
    Ok(())
}

async fn run_server(
    fixture: &Fixture,
    storage: &aws_sdk_s3::Client,
    bucket: &str,
) -> TestResult<()> {
    let mut config = AppConfig::from_env()?;
    config.object_storage.bucket = bucket.to_owned();
    let app = build_app(config).await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let application_url = format!("http://{}", listener.local_addr()?);
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
    });
    let result = run_photo_flow(&application_url, fixture, storage, bucket).await;
    server.abort();
    let _ = server.await;
    result
}

async fn login(
    client: &Client,
    application_url: &str,
    email: &str,
    tenant_id: Uuid,
) -> TestResult<String> {
    let login = client
        .post(format!("{application_url}/api/v1/auth/login"))
        .json(&json!({"email": email, "password": PASSWORD}))
        .send()
        .await?;
    assert_eq!(login.status(), StatusCode::OK);
    let token = login.json::<Value>().await?["access_token"]
        .as_str()
        .ok_or("login response did not contain an access token")?
        .to_owned();
    let selected = client
        .put(format!("{application_url}/api/v1/identity/tenant"))
        .bearer_auth(&token)
        .json(&json!({"tenant_id": tenant_id}))
        .send()
        .await?;
    assert_eq!(selected.status(), StatusCode::OK);
    Ok(token)
}

async fn error_code(response: reqwest::Response) -> TestResult<Value> {
    Ok(response.json::<Value>().await?["error"]["code"].clone())
}

async fn run_photo_flow(
    application_url: &str,
    fixture: &Fixture,
    storage: &aws_sdk_s3::Client,
    bucket: &str,
) -> TestResult<()> {
    let client = Client::new();
    let token = login(
        &client,
        application_url,
        &fixture.owner_email,
        fixture.tenant_id,
    )
    .await?;
    let category = client
        .post(format!(
            "{application_url}/api/v1/admin/materials/categories"
        ))
        .bearer_auth(&token)
        .json(&json!({"name": "Tecidos"}))
        .send()
        .await?;
    assert_eq!(category.status(), StatusCode::CREATED);
    let category_id = category.json::<Value>().await?["id"]
        .as_str()
        .ok_or("category id missing")?
        .to_owned();
    let created = client
        .post(format!("{application_url}/api/v1/admin/materials"))
        .bearer_auth(&token)
        .json(&json!({"name": "Linho", "category_id": category_id, "base_unit": "m"}))
        .send()
        .await?;
    assert_eq!(created.status(), StatusCode::CREATED);
    let created: Value = created.json().await?;
    // A foto é opcional: o material nasce sem foto.
    assert_eq!(created["material"].get("photo"), Some(&Value::Null));
    let material_id = created["material"]["id"]
        .as_str()
        .ok_or("material id missing")?
        .to_owned();
    let material_url = format!("{application_url}/api/v1/admin/materials/{material_id}");
    let photo_url = format!("{material_url}/photo");
    let put = |url: String, content_type: &'static str, body: Vec<u8>| {
        let client = client.clone();
        let token = token.clone();
        async move {
            client
                .put(url)
                .bearer_auth(token)
                .header(header::CONTENT_TYPE, content_type)
                .body(body)
                .send()
                .await
        }
    };

    // Sem foto, o conteúdo e a remoção respondem 404.
    let missing = client.get(&photo_url).bearer_auth(&token).send().await?;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    let missing = client.delete(&photo_url).bearer_auth(&token).send().await?;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);

    // O formato vem da assinatura do arquivo, não do Content-Type declarado.
    let uploaded = put(photo_url.clone(), "image/png", JPEG_PHOTO.to_vec()).await?;
    assert_eq!(uploaded.status(), StatusCode::OK);
    let uploaded: Value = uploaded.json().await?;
    assert_eq!(uploaded["content_type"], "image/jpeg");
    assert_eq!(uploaded["size_bytes"], 10);
    assert!(
        uploaded["updated_at"]
            .as_str()
            .is_some_and(|at| at.ends_with('Z'))
    );
    let keys = stored_keys(storage, bucket).await?;
    assert_eq!(keys.len(), 1);
    let prefix = format!(
        "tenants/{}/materials/{material_id}/photo/",
        fixture.tenant_id
    );
    assert!(keys[0].starts_with(&prefix), "{keys:?}");

    let details: Value = client
        .get(&material_url)
        .bearer_auth(&token)
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(details["material"]["photo"], uploaded);
    let listed: Value = client
        .get(format!("{application_url}/api/v1/admin/materials"))
        .bearer_auth(&token)
        .send()
        .await?
        .json()
        .await?;
    let listed_photo = listed
        .as_array()
        .and_then(|materials| {
            materials
                .iter()
                .find(|material| material["id"] == material_id)
        })
        .map(|material| material["photo"].clone())
        .ok_or("material must be listed")?;
    assert_eq!(listed_photo, uploaded);

    let content = client.get(&photo_url).bearer_auth(&token).send().await?;
    assert_eq!(content.status(), StatusCode::OK);
    assert_eq!(
        content
            .headers()
            .get(header::CONTENT_TYPE)
            .map(|value| value.as_bytes()),
        Some(&b"image/jpeg"[..])
    );
    // A URL é fixa e a foto pode ser trocada: o navegador revalida em vez de reusar a cópia.
    assert_eq!(
        content
            .headers()
            .get(header::CACHE_CONTROL)
            .map(|value| value.as_bytes()),
        Some(&b"private, no-cache"[..])
    );
    assert_eq!(content.bytes().await?.as_ref(), JPEG_PHOTO);

    // Arquivos inválidos não chegam ao storage.
    let unsupported = put(photo_url.clone(), "image/gif", b"GIF89a....".to_vec()).await?;
    assert_eq!(unsupported.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(error_code(unsupported).await?, "unsupported_photo_type");
    let mut too_large = vec![0_u8; PHOTO_MAX_BYTES + 1];
    too_large[..JPEG_PHOTO.len()].copy_from_slice(JPEG_PHOTO);
    let too_large = put(photo_url.clone(), "image/jpeg", too_large).await?;
    assert_eq!(too_large.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(error_code(too_large).await?, "photo_too_large");
    let empty = put(photo_url.clone(), "image/jpeg", Vec::new()).await?;
    assert_eq!(empty.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(stored_keys(storage, bucket).await?, keys);

    // Material de outro tenant responde 404 sem gravar objeto.
    let foreign_url = format!(
        "{application_url}/api/v1/admin/materials/{}/photo",
        fixture.foreign_material_id
    );
    let foreign = put(foreign_url.clone(), "image/jpeg", JPEG_PHOTO.to_vec()).await?;
    assert_eq!(foreign.status(), StatusCode::NOT_FOUND);
    let foreign = client.get(&foreign_url).bearer_auth(&token).send().await?;
    assert_eq!(foreign.status(), StatusCode::NOT_FOUND);
    let foreign = client
        .delete(&foreign_url)
        .bearer_auth(&token)
        .send()
        .await?;
    assert_eq!(foreign.status(), StatusCode::NOT_FOUND);
    assert_eq!(stored_keys(storage, bucket).await?, keys);

    // Quem só lê materiais vê a foto, mas não a troca nem remove.
    let reader = login(
        &client,
        application_url,
        &fixture.reader_email,
        fixture.tenant_id,
    )
    .await?;
    let read = client.get(&photo_url).bearer_auth(&reader).send().await?;
    assert_eq!(read.status(), StatusCode::OK);
    let denied = client
        .put(&photo_url)
        .bearer_auth(&reader)
        .body(PNG_PHOTO.to_vec())
        .send()
        .await?;
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    let denied = client
        .delete(&photo_url)
        .bearer_auth(&reader)
        .send()
        .await?;
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    let anonymous = client.get(&photo_url).send().await?;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(stored_keys(storage, bucket).await?, keys);

    // Substituir grava um objeto novo e apaga o anterior.
    let replaced = put(photo_url.clone(), "image/png", PNG_PHOTO.to_vec()).await?;
    assert_eq!(replaced.status(), StatusCode::OK);
    assert_eq!(replaced.json::<Value>().await?["content_type"], "image/png");
    let replaced_keys = stored_keys(storage, bucket).await?;
    assert_eq!(replaced_keys.len(), 1);
    assert_ne!(replaced_keys, keys);

    // Envios concorrentes terminam com uma única foto gravada e um único objeto no bucket.
    let concurrent = join_all(
        (0..8)
            .map(|index| {
                let body = if index % 2 == 0 {
                    JPEG_PHOTO
                } else {
                    PNG_PHOTO
                };
                put(photo_url.clone(), "application/octet-stream", body.to_vec())
            })
            .collect(),
    )
    .await;
    for response in concurrent {
        assert_eq!(response?.status(), StatusCode::OK);
    }
    let final_keys = stored_keys(storage, bucket).await?;
    assert_eq!(final_keys.len(), 1, "{final_keys:?}");
    let stored_key: Option<String> = {
        let database = connect_database(&env::var("TEST_DATABASE_URL")?).await?;
        let key = sqlx::query_scalar(
            "SELECT photo_storage_key FROM materials WHERE tenant_id = $1 AND id = $2",
        )
        .bind(fixture.tenant_id)
        .bind(Uuid::parse_str(&material_id)?)
        .fetch_one(&database)
        .await?;
        database.close().await;
        key
    };
    assert_eq!(stored_key.as_deref(), Some(final_keys[0].as_str()));

    // Remover limpa a foto e o objeto.
    let removed = client.delete(&photo_url).bearer_auth(&token).send().await?;
    assert_eq!(removed.status(), StatusCode::NO_CONTENT);
    assert!(stored_keys(storage, bucket).await?.is_empty());
    let details: Value = client
        .get(&material_url)
        .bearer_auth(&token)
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(details["material"].get("photo"), Some(&Value::Null));
    let missing = client.get(&photo_url).bearer_auth(&token).send().await?;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    Ok(())
}

async fn join_all<F, T>(futures: Vec<F>) -> Vec<T>
where
    F: std::future::Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    let handles = futures.into_iter().map(tokio::spawn).collect::<Vec<_>>();
    let mut results = Vec::with_capacity(handles.len());
    for handle in handles {
        match handle.await {
            Ok(result) => results.push(result),
            Err(error) => panic!("concurrent upload task failed: {error}"),
        }
    }
    results
}
