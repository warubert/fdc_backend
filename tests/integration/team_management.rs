use argon2::{Argon2, PasswordHasher};
use fdc_backend::{
    bootstrap::{build_app, connect_database, run_migrations},
    config::AppConfig,
};
use reqwest::{
    Client, Response, StatusCode,
    header::{HeaderMap, HeaderValue},
};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{env, time::Duration};
use uuid::Uuid;

struct Fixture {
    tenant_a: Uuid,
    tenant_b: Uuid,
    owner_id: Uuid,
    administrator_id: Uuid,
    foreign_member_id: Uuid,
    owner_email: String,
    administrator_email: String,
    foreign_member_email: String,
    invitee_email: String,
    /// Endereço exclusivo enviado em `x-forwarded-for`, para que o limite de autenticação
    /// (por IP) de um fluxo não seja consumido por outros testes que rodam em paralelo.
    client_address: String,
}

impl Fixture {
    fn new() -> Self {
        let suffix = Uuid::new_v4();
        Self {
            tenant_a: Uuid::new_v4(),
            tenant_b: Uuid::new_v4(),
            owner_id: Uuid::new_v4(),
            administrator_id: Uuid::new_v4(),
            foreign_member_id: Uuid::new_v4(),
            owner_email: format!("owner-{suffix}@example.test"),
            administrator_email: format!("administrator-{suffix}@example.test"),
            foreign_member_email: format!("member-{suffix}@example.test"),
            invitee_email: format!("invitee-{suffix}@example.test"),
            client_address: std::net::Ipv6Addr::from(Uuid::new_v4().as_u128()).to_string(),
        }
    }

    fn user_ids(&self) -> [Uuid; 3] {
        [self.owner_id, self.administrator_id, self.foreign_member_id]
    }
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL, local MailCatcher, and app environment variables"]
async fn invitation_email_role_management_and_tenant_isolation() {
    let database_url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("set TEST_DATABASE_URL to a dedicated test database"));
    let database = connect_database(&database_url)
        .await
        .unwrap_or_else(|error| panic!("test database must be available: {error}"));
    run_migrations(&database)
        .await
        .unwrap_or_else(|error| panic!("test database migrations must apply: {error}"));

    let fixture = Fixture::new();
    let result = run_team_flow(&database, &fixture).await;
    let cleanup = cleanup_fixture(&database, &fixture).await;
    database.close().await;

    cleanup.unwrap_or_else(|error| panic!("team fixture cleanup must succeed: {error}"));
    result.unwrap_or_else(|error| panic!("team management flow failed: {error}"));
}

async fn run_team_flow(database: &PgPool, fixture: &Fixture) -> Result<(), String> {
    insert_fixture(database, fixture).await?;
    wait_for_mailcatcher().await?;
    let app_config = app_config()?;
    let app = build_app(app_config)
        .await
        .map_err(|error| error.to_string())?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|error| error.to_string())?;
    let application_url = format!(
        "http://{}",
        listener.local_addr().map_err(|error| error.to_string())?
    );
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
    });
    let client = app_client(fixture)?;
    let result = run_http_flow(&client, &application_url, fixture).await;
    server.abort();
    let _ = server.await;
    result?;

    let foreign_role: String = sqlx::query_scalar(
        "SELECT role_key FROM memberships WHERE user_id = $1 AND tenant_id = $2",
    )
    .bind(fixture.foreign_member_id)
    .bind(fixture.tenant_b)
    .fetch_one(database)
    .await
    .map_err(|error| error.to_string())?;
    if foreign_role != "catalog_manager" {
        return Err("cross-tenant role update changed the foreign membership".to_owned());
    }
    let forged_tenant_invitations: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM team_invitations WHERE tenant_id = $1 AND email IN ($2, $3)",
    )
    .bind(fixture.tenant_b)
    .bind(&fixture.invitee_email)
    .bind(&fixture.foreign_member_email)
    .fetch_one(database)
    .await
    .map_err(|error| error.to_string())?;
    if forged_tenant_invitations != 0 {
        return Err("invitation accepted a forged tenant ID".to_owned());
    }

    let audit_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM audit_events WHERE tenant_id = $1")
            .bind(fixture.tenant_a)
            .fetch_one(database)
            .await
            .map_err(|error| error.to_string())?;
    if audit_count != 8 {
        return Err(format!(
            "expected eight team audit events, found {audit_count}"
        ));
    }

    let invitee_id: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
        .bind(&fixture.invitee_email)
        .fetch_one(database)
        .await
        .map_err(|error| error.to_string())?;
    let (created, accepted, role_changed, removed): (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT \
            COUNT(*) FILTER (WHERE action = 'team.invitation.created' \
                AND actor_user_id = $2 AND entity_type = 'invitation'), \
            COUNT(*) FILTER (WHERE action = 'team.invitation.accepted' \
                AND actor_user_id IN ($3, $4) AND entity_type = 'invitation'), \
            COUNT(*) FILTER (WHERE action = 'team.member.role_changed' \
                AND actor_user_id = $2 AND entity_type = 'membership' AND entity_id = $5), \
            COUNT(*) FILTER (WHERE action = 'team.member.removed' \
                AND actor_user_id = $2 AND entity_type = 'membership' AND entity_id = $4) \
         FROM audit_events WHERE tenant_id = $1",
    )
    .bind(fixture.tenant_a)
    .bind(fixture.owner_id)
    .bind(invitee_id)
    .bind(fixture.foreign_member_id)
    .bind(invitee_id)
    .fetch_one(database)
    .await
    .map_err(|error| error.to_string())?;
    if (created, accepted, role_changed, removed) != (3, 3, 1, 1) {
        return Err(format!(
            "unexpected audit actor/action/entity counts: created={created}, accepted={accepted}, role_changed={role_changed}, removed={removed}"
        ));
    }
    Ok(())
}

async fn insert_fixture(database: &PgPool, fixture: &Fixture) -> Result<(), String> {
    sqlx::query("INSERT INTO tenants (id, name, slug) VALUES ($1, $2, $3), ($4, $5, $6)")
        .bind(fixture.tenant_a)
        .bind("Cycle 4 test A")
        .bind(format!("cycle-4-a-{}", fixture.tenant_a))
        .bind(fixture.tenant_b)
        .bind("Cycle 4 test B")
        .bind(format!("cycle-4-b-{}", fixture.tenant_b))
        .execute(database)
        .await
        .map_err(|error| error.to_string())?;

    insert_user(
        database,
        fixture.owner_id,
        &fixture.owner_email,
        "owner-test-password-123",
    )
    .await?;
    insert_user(
        database,
        fixture.administrator_id,
        &fixture.administrator_email,
        "administrator-test-password-123",
    )
    .await?;
    insert_user(
        database,
        fixture.foreign_member_id,
        &fixture.foreign_member_email,
        "foreign-test-password-123",
    )
    .await?;

    sqlx::query(
        "INSERT INTO memberships (user_id, tenant_id, is_owner, role_key) \
         VALUES ($1, $2, TRUE, 'owner'), ($3, $2, FALSE, 'administrator'), \
                ($4, $5, FALSE, 'catalog_manager')",
    )
    .bind(fixture.owner_id)
    .bind(fixture.tenant_a)
    .bind(fixture.administrator_id)
    .bind(fixture.foreign_member_id)
    .bind(fixture.tenant_b)
    .execute(database)
    .await
    .map_err(|error| error.to_string())?;
    Ok(())
}

async fn insert_user(
    database: &PgPool,
    user_id: Uuid,
    email: &str,
    password: &str,
) -> Result<(), String> {
    let password_hash = Argon2::default()
        .hash_password(password.as_bytes())
        .map_err(|error| error.to_string())?
        .to_string();
    sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
        .bind(user_id)
        .bind(email)
        .bind(password_hash)
        .execute(database)
        .await
        .map_err(|error| error.to_string())?;
    Ok(())
}

async fn run_http_flow(
    client: &Client,
    application_url: &str,
    fixture: &Fixture,
) -> Result<(), String> {
    let unauthenticated = client
        .get(format!("{application_url}/api/v1/identity/team"))
        .send()
        .await
        .map_err(|error| error.to_string())?;
    expect_status(
        unauthenticated.status(),
        StatusCode::UNAUTHORIZED,
        "team without auth",
    )?;

    let owner_token = login(
        client,
        application_url,
        &fixture.owner_email,
        "owner-test-password-123",
    )
    .await?;
    let invite_without_tenant = post_json(
        client,
        application_url,
        "/api/v1/identity/invitations",
        json!({"email": "no-tenant@example.test", "role": "auditor"}),
        Some(&owner_token),
    )
    .await?;
    expect_status(
        invite_without_tenant.status(),
        StatusCode::FORBIDDEN,
        "team invitation without active tenant",
    )?;

    let selected_tenant = put_json(
        client,
        application_url,
        "/api/v1/identity/tenant",
        json!({"tenant_id": fixture.tenant_a}),
        &owner_token,
    )
    .await?;
    expect_status(
        selected_tenant.status(),
        StatusCode::OK,
        "owner tenant selection",
    )?;

    let mut selection_responses = Vec::new();
    for tenant_id in [fixture.tenant_b, Uuid::new_v4()] {
        let response = put_json(
            client,
            application_url,
            "/api/v1/identity/tenant",
            json!({"tenant_id": tenant_id}),
            &owner_token,
        )
        .await?;
        let status = response.status();
        let body = response.text().await.map_err(|error| error.to_string())?;
        selection_responses.push((status, body));
    }
    if selection_responses[0] != selection_responses[1]
        || selection_responses[0].0 != StatusCode::FORBIDDEN
    {
        return Err("selecting a foreign tenant must not reveal its existence".to_owned());
    }
    let identity = client
        .get(format!("{application_url}/api/v1/identity"))
        .bearer_auth(&owner_token)
        .send()
        .await
        .map_err(|error| error.to_string())?;
    expect_status(
        identity.status(),
        StatusCode::OK,
        "identity after rejected selection",
    )?;
    let identity: Value = identity.json().await.map_err(|error| error.to_string())?;
    if identity["active_tenant_id"] != fixture.tenant_a.to_string() {
        return Err("rejected tenant selection changed the active tenant".to_owned());
    }
    let memberships = identity["memberships"]
        .as_array()
        .ok_or("identity memberships must be an array")?;
    if memberships.len() != 1 || memberships[0]["tenant_id"] != fixture.tenant_a.to_string() {
        return Err("identity exposed a membership outside the user's tenants".to_owned());
    }

    let initial_members = client
        .get(format!("{application_url}/api/v1/identity/team"))
        .bearer_auth(&owner_token)
        .send()
        .await
        .map_err(|error| error.to_string())?;
    expect_status(initial_members.status(), StatusCode::OK, "owner team list")?;
    let initial_members = initial_members
        .json::<Vec<Value>>()
        .await
        .map_err(|error| error.to_string())?;
    if initial_members.len() != 2 {
        return Err(format!(
            "expected two tenant A members, got {}",
            initial_members.len()
        ));
    }

    create_invitation(
        client,
        application_url,
        &owner_token,
        &fixture.invitee_email,
        "inventory_manager",
        fixture.tenant_b,
    )
    .await?;
    let invitation_token =
        invitation_token_from_mailcatcher(client, &fixture.invitee_email).await?;
    let accepted = post_json(
        client,
        application_url,
        "/api/v1/identity/invitations/accept",
        json!({
            "token": invitation_token,
            "new_password": "invitee-test-password-123"
        }),
        None,
    )
    .await?;
    expect_status(
        accepted.status(),
        StatusCode::NO_CONTENT,
        "new invitee acceptance",
    )?;

    let reused_invitation = post_json(
        client,
        application_url,
        "/api/v1/identity/invitations/accept",
        json!({
            "token": invitation_token,
            "new_password": "invitee-test-password-123"
        }),
        None,
    )
    .await?;
    expect_status(
        reused_invitation.status(),
        StatusCode::UNAUTHORIZED,
        "invitation token reuse",
    )?;

    let invitee_token = login(
        client,
        application_url,
        &fixture.invitee_email,
        "invitee-test-password-123",
    )
    .await?;
    let invitee_identity = client
        .get(format!("{application_url}/api/v1/identity"))
        .bearer_auth(&invitee_token)
        .send()
        .await
        .map_err(|error| error.to_string())?;
    expect_status(
        invitee_identity.status(),
        StatusCode::OK,
        "new invitee identity",
    )?;
    let invitee_id = invitee_identity
        .json::<Value>()
        .await
        .map_err(|error| error.to_string())?["id"]
        .as_str()
        .ok_or_else(|| "identity response did not contain a user ID".to_owned())?
        .parse::<Uuid>()
        .map_err(|error| error.to_string())?;

    let invitee_role_update = put_json(
        client,
        application_url,
        &format!("/api/v1/identity/team/{invitee_id}/role"),
        json!({"role": "customer_manager"}),
        &owner_token,
    )
    .await?;
    expect_status(
        invitee_role_update.status(),
        StatusCode::NO_CONTENT,
        "owner role assignment",
    )?;

    let owner_role_assignment = put_json(
        client,
        application_url,
        &format!("/api/v1/identity/team/{invitee_id}/role"),
        json!({"role": "owner"}),
        &owner_token,
    )
    .await?;
    expect_status(
        owner_role_assignment.status(),
        StatusCode::FORBIDDEN,
        "owner role cannot be assigned",
    )?;

    let cross_tenant_change = put_json(
        client,
        application_url,
        &format!("/api/v1/identity/team/{}/role", fixture.foreign_member_id),
        json!({"role": "administrator"}),
        &owner_token,
    )
    .await?;
    expect_status(
        cross_tenant_change.status(),
        StatusCode::FORBIDDEN,
        "cross-tenant role change",
    )?;

    let administrator_token = login(
        client,
        application_url,
        &fixture.administrator_email,
        "administrator-test-password-123",
    )
    .await?;
    let administrator_without_tenant = client
        .get(format!("{application_url}/api/v1/identity/team"))
        .bearer_auth(&administrator_token)
        .send()
        .await
        .map_err(|error| error.to_string())?;
    expect_status(
        administrator_without_tenant.status(),
        StatusCode::FORBIDDEN,
        "administrator team access without active tenant",
    )?;
    let administrator_select = put_json(
        client,
        application_url,
        "/api/v1/identity/tenant",
        json!({"tenant_id": fixture.tenant_a}),
        &administrator_token,
    )
    .await?;
    expect_status(
        administrator_select.status(),
        StatusCode::OK,
        "administrator tenant selection",
    )?;
    let administrator_team = client
        .get(format!("{application_url}/api/v1/identity/team"))
        .bearer_auth(&administrator_token)
        .send()
        .await
        .map_err(|error| error.to_string())?;
    expect_status(
        administrator_team.status(),
        StatusCode::OK,
        "administrator team read",
    )?;
    let administrator_change = put_json(
        client,
        application_url,
        &format!("/api/v1/identity/team/{invitee_id}/role"),
        json!({"role": "auditor"}),
        &administrator_token,
    )
    .await?;
    expect_status(
        administrator_change.status(),
        StatusCode::FORBIDDEN,
        "administrator cannot manage roles",
    )?;

    create_invitation(
        client,
        application_url,
        &owner_token,
        &fixture.foreign_member_email,
        "auditor",
        fixture.tenant_b,
    )
    .await?;
    let existing_user_token =
        invitation_token_from_mailcatcher(client, &fixture.foreign_member_email).await?;
    let foreign_user_token = login(
        client,
        application_url,
        &fixture.foreign_member_email,
        "foreign-test-password-123",
    )
    .await?;
    let mut invalid_acceptances = Vec::new();
    let missing_token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    for token in [existing_user_token.as_str(), missing_token.as_str()] {
        let response = post_json(
            client,
            application_url,
            "/api/v1/identity/invitations/accept",
            json!({"token": token}),
            Some(&administrator_token),
        )
        .await?;
        let status = response.status();
        let body = response.text().await.map_err(|error| error.to_string())?;
        invalid_acceptances.push((status, body));
    }
    if invalid_acceptances[0] != invalid_acceptances[1]
        || invalid_acceptances[0].0 != StatusCode::UNAUTHORIZED
    {
        return Err("another identity accepted or distinguished an invitation".to_owned());
    }
    let existing_user_acceptance = post_json(
        client,
        application_url,
        "/api/v1/identity/invitations/accept",
        json!({"token": existing_user_token}),
        Some(&foreign_user_token),
    )
    .await?;
    expect_status(
        existing_user_acceptance.status(),
        StatusCode::NO_CONTENT,
        "existing account invitation acceptance",
    )?;

    let final_members = client
        .get(format!("{application_url}/api/v1/identity/team"))
        .bearer_auth(&owner_token)
        .send()
        .await
        .map_err(|error| error.to_string())?;
    expect_status(
        final_members.status(),
        StatusCode::OK,
        "final owner team list",
    )?;
    let final_members = final_members
        .json::<Vec<Value>>()
        .await
        .map_err(|error| error.to_string())?;
    let invitee = final_members
        .iter()
        .find(|member| member["user_id"] == invitee_id.to_string())
        .ok_or_else(|| "new invitee was not listed in tenant A".to_owned())?;
    if invitee["role"] != "customer_manager"
        || !invitee["permissions"]
            .as_array()
            .is_some_and(|permissions| {
                permissions
                    .iter()
                    .any(|permission| permission == "customers.manage")
            })
    {
        return Err("team response did not expose the assigned role permissions".to_owned());
    }
    if !final_members
        .iter()
        .any(|member| member["user_id"] == fixture.foreign_member_id.to_string())
    {
        return Err("existing invited identity did not join tenant A".to_owned());
    }

    // Remoção lógica (ADR-015): um novo convite pelo e-mail real reativa o membro.
    let removal = client
        .delete(format!(
            "{application_url}/api/v1/identity/team/{}",
            fixture.foreign_member_id
        ))
        .bearer_auth(&owner_token)
        .send()
        .await
        .map_err(|error| error.to_string())?;
    expect_status(
        removal.status(),
        StatusCode::NO_CONTENT,
        "owner removes member",
    )?;
    create_invitation(
        client,
        application_url,
        &owner_token,
        &fixture.foreign_member_email,
        "catalog_manager",
        fixture.tenant_b,
    )
    .await?;
    let reinvitation_token =
        invitation_token_from_mailcatcher(client, &fixture.foreign_member_email).await?;
    if reinvitation_token == existing_user_token {
        return Err("reinvitation must deliver a new token".to_owned());
    }
    let reactivation = post_json(
        client,
        application_url,
        "/api/v1/identity/invitations/accept",
        json!({"token": reinvitation_token}),
        Some(&foreign_user_token),
    )
    .await?;
    expect_status(
        reactivation.status(),
        StatusCode::NO_CONTENT,
        "removed member accepts reinvitation",
    )?;
    let reactivated_members = client
        .get(format!("{application_url}/api/v1/identity/team"))
        .bearer_auth(&owner_token)
        .send()
        .await
        .map_err(|error| error.to_string())?
        .json::<Vec<Value>>()
        .await
        .map_err(|error| error.to_string())?;
    if !reactivated_members.iter().any(|member| {
        member["user_id"] == fixture.foreign_member_id.to_string()
            && member["role"] == "catalog_manager"
    }) {
        return Err("reinvited member was not reactivated with the invited role".to_owned());
    }

    Ok(())
}

async fn create_invitation(
    client: &Client,
    application_url: &str,
    owner_token: &str,
    email: &str,
    role: &str,
    forged_tenant: Uuid,
) -> Result<Value, String> {
    let response = post_json(
        client,
        application_url,
        "/api/v1/identity/invitations",
        json!({"email": email, "role": role, "tenant_id": forged_tenant}),
        Some(owner_token),
    )
    .await?;
    expect_status(
        response.status(),
        StatusCode::ACCEPTED,
        "create team invitation",
    )?;
    response.json().await.map_err(|error| error.to_string())
}

async fn login(
    client: &Client,
    application_url: &str,
    email: &str,
    password: &str,
) -> Result<String, String> {
    let response = post_json(
        client,
        application_url,
        "/api/v1/auth/login",
        json!({"email": email, "password": password}),
        None,
    )
    .await?;
    expect_status(response.status(), StatusCode::OK, "user login")?;
    let body = response
        .json::<Value>()
        .await
        .map_err(|error| error.to_string())?;
    body["access_token"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "login response did not contain an access token".to_owned())
}

async fn post_json(
    client: &Client,
    application_url: &str,
    path: &str,
    payload: Value,
    bearer_token: Option<&str>,
) -> Result<Response, String> {
    let request = client
        .post(format!("{application_url}{path}"))
        .json(&payload);
    let request = match bearer_token {
        Some(token) => request.bearer_auth(token),
        None => request,
    };
    request.send().await.map_err(|error| error.to_string())
}

async fn put_json(
    client: &Client,
    application_url: &str,
    path: &str,
    payload: Value,
    bearer_token: &str,
) -> Result<Response, String> {
    client
        .put(format!("{application_url}{path}"))
        .bearer_auth(bearer_token)
        .json(&payload)
        .send()
        .await
        .map_err(|error| error.to_string())
}

/// Confia no loopback como proxy, como os demais testes HTTP, para que o `x-forwarded-for` de
/// cada fixture defina o cliente do limitador de autenticação.
fn app_config() -> Result<AppConfig, String> {
    let mut config = AppConfig::from_env().map_err(|error| error.to_string())?;
    config.trusted_proxies = vec![
        "127.0.0.1/32".parse().map_err(|error| format!("{error}"))?,
        "::1/128".parse().map_err(|error| format!("{error}"))?,
    ];
    Ok(config)
}

fn app_client(fixture: &Fixture) -> Result<Client, String> {
    let mut headers = HeaderMap::new();
    headers.insert(
        "x-forwarded-for",
        HeaderValue::from_str(&fixture.client_address).map_err(|error| error.to_string())?,
    );
    Client::builder()
        .default_headers(headers)
        .build()
        .map_err(|error| error.to_string())
}

async fn wait_for_mailcatcher() -> Result<(), String> {
    let client = Client::new();
    for _ in 0..50 {
        if client
            .get("http://127.0.0.1:1080/messages")
            .send()
            .await
            .is_ok_and(|response| response.status().is_success())
        {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err("MailCatcher did not become available on localhost:1080".to_owned())
}

async fn invitation_token_from_mailcatcher(client: &Client, email: &str) -> Result<String, String> {
    for _ in 0..50 {
        let response = client
            .get("http://127.0.0.1:1080/messages")
            .send()
            .await
            .map_err(|error| error.to_string())?;
        let messages: Vec<Value> = response
            .error_for_status()
            .map_err(|error| error.to_string())?
            .json()
            .await
            .map_err(|error| error.to_string())?;
        // A mensagem mais recente para o destinatário, para suportar reconvites.
        let matching_message = messages.iter().rev().find(|message| {
            message
                .get("recipients")
                .and_then(Value::as_array)
                .is_some_and(|recipients| {
                    recipients.iter().any(|recipient| {
                        recipient
                            .as_str()
                            .is_some_and(|address| address.trim_matches(['<', '>']) == email)
                    })
                })
        });
        if let Some(message) = matching_message {
            let message_id = message["id"]
                .as_u64()
                .ok_or_else(|| "MailCatcher message has no numeric ID".to_owned())?;
            let body = client
                .get(format!("http://127.0.0.1:1080/messages/{message_id}.plain"))
                .send()
                .await
                .map_err(|error| error.to_string())?
                .error_for_status()
                .map_err(|error| error.to_string())?
                .text()
                .await
                .map_err(|error| error.to_string())?;
            return body
                .split_ascii_whitespace()
                .find(|token| {
                    token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
                .map(str::to_owned)
                .ok_or_else(|| "invitation token was not found in the captured email".to_owned());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!(
        "MailCatcher did not receive an invitation for {email}"
    ))
}

fn expect_status(actual: StatusCode, expected: StatusCode, context: &str) -> Result<(), String> {
    if actual == expected {
        Ok(())
    } else {
        Err(format!("{context} returned {actual}, expected {expected}"))
    }
}

async fn cleanup_fixture(database: &PgPool, fixture: &Fixture) -> Result<(), String> {
    for user_id in fixture.user_ids() {
        sqlx::query("DELETE FROM auth_sessions WHERE user_id = $1")
            .bind(user_id)
            .execute(database)
            .await
            .map_err(|error| error.to_string())?;
    }
    sqlx::query("DELETE FROM tenants WHERE id = $1 OR id = $2")
        .bind(fixture.tenant_a)
        .bind(fixture.tenant_b)
        .execute(database)
        .await
        .map_err(|error| error.to_string())?;
    for user_id in fixture.user_ids() {
        sqlx::query("DELETE FROM users WHERE id = $1")
            .bind(user_id)
            .execute(database)
            .await
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// ADR-019: `production_manager` pode ser convidado e atribuído, e a membership resultante lê
/// colaboradores (`resources.employees.read`).
#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL, local MailCatcher, and app environment variables"]
async fn production_manager_can_be_invited_and_assigned() {
    let database_url = env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| panic!("set TEST_DATABASE_URL to a dedicated test database"));
    let database = connect_database(&database_url)
        .await
        .unwrap_or_else(|error| panic!("test database must be available: {error}"));
    run_migrations(&database)
        .await
        .unwrap_or_else(|error| panic!("test database migrations must apply: {error}"));

    let fixture = Fixture::new();
    let result = run_production_manager_flow(&database, &fixture).await;
    let cleanup = cleanup_production_manager_fixture(&database, &fixture).await;
    database.close().await;

    cleanup.unwrap_or_else(|error| panic!("team fixture cleanup must succeed: {error}"));
    result.unwrap_or_else(|error| panic!("production manager flow failed: {error}"));
}

async fn run_production_manager_flow(database: &PgPool, fixture: &Fixture) -> Result<(), String> {
    insert_fixture(database, fixture).await?;
    wait_for_mailcatcher().await?;
    let app_config = app_config()?;
    let app = build_app(app_config)
        .await
        .map_err(|error| error.to_string())?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|error| error.to_string())?;
    let application_url = format!(
        "http://{}",
        listener.local_addr().map_err(|error| error.to_string())?
    );
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
    });
    let client = app_client(fixture)?;
    let result = production_manager_http_flow(&client, &application_url, fixture).await;
    server.abort();
    let _ = server.await;
    result
}

async fn production_manager_http_flow(
    client: &Client,
    application_url: &str,
    fixture: &Fixture,
) -> Result<(), String> {
    let owner_token = login(
        client,
        application_url,
        &fixture.owner_email,
        "owner-test-password-123",
    )
    .await?;
    select_tenant(client, application_url, &owner_token, fixture.tenant_a).await?;

    create_invitation(
        client,
        application_url,
        &owner_token,
        &fixture.invitee_email,
        "production_manager",
        fixture.tenant_b,
    )
    .await?;
    let invitation_token =
        invitation_token_from_mailcatcher(client, &fixture.invitee_email).await?;
    let accepted = post_json(
        client,
        application_url,
        "/api/v1/identity/invitations/accept",
        json!({"token": invitation_token, "new_password": "invitee-test-password-123"}),
        None,
    )
    .await?;
    expect_status(
        accepted.status(),
        StatusCode::NO_CONTENT,
        "production manager invitation acceptance",
    )?;
    let invitee_token = login(
        client,
        application_url,
        &fixture.invitee_email,
        "invitee-test-password-123",
    )
    .await?;
    select_tenant(client, application_url, &invitee_token, fixture.tenant_a).await?;
    expect_employees_readable(client, application_url, &invitee_token, "invited").await?;

    let administrator_token = login(
        client,
        application_url,
        &fixture.administrator_email,
        "administrator-test-password-123",
    )
    .await?;
    select_tenant(
        client,
        application_url,
        &administrator_token,
        fixture.tenant_a,
    )
    .await?;
    let role_change = put_json(
        client,
        application_url,
        &format!("/api/v1/identity/team/{}/role", fixture.administrator_id),
        json!({"role": "production_manager"}),
        &owner_token,
    )
    .await?;
    expect_status(
        role_change.status(),
        StatusCode::NO_CONTENT,
        "role change to production_manager",
    )?;
    expect_employees_readable(client, application_url, &administrator_token, "reassigned").await
}

async fn select_tenant(
    client: &Client,
    application_url: &str,
    token: &str,
    tenant_id: Uuid,
) -> Result<(), String> {
    let selected = put_json(
        client,
        application_url,
        "/api/v1/identity/tenant",
        json!({"tenant_id": tenant_id}),
        token,
    )
    .await?;
    expect_status(selected.status(), StatusCode::OK, "tenant selection")
}

async fn expect_employees_readable(
    client: &Client,
    application_url: &str,
    token: &str,
    context: &str,
) -> Result<(), String> {
    let employees = client
        .get(format!(
            "{application_url}/api/v1/admin/resources/employees"
        ))
        .bearer_auth(token)
        .send()
        .await
        .map_err(|error| error.to_string())?;
    expect_status(
        employees.status(),
        StatusCode::OK,
        &format!("{context} production manager reads employees"),
    )
}

async fn cleanup_production_manager_fixture(
    database: &PgPool,
    fixture: &Fixture,
) -> Result<(), String> {
    let invitee_id: Option<Uuid> = sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
        .bind(&fixture.invitee_email)
        .fetch_optional(database)
        .await
        .map_err(|error| error.to_string())?;
    if let Some(invitee_id) = invitee_id {
        sqlx::query("DELETE FROM auth_sessions WHERE user_id = $1")
            .bind(invitee_id)
            .execute(database)
            .await
            .map_err(|error| error.to_string())?;
    }
    cleanup_fixture(database, fixture).await?;
    if let Some(invitee_id) = invitee_id {
        sqlx::query("DELETE FROM users WHERE id = $1")
            .bind(invitee_id)
            .execute(database)
            .await
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}
