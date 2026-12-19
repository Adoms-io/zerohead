//! Plain HTTP, pairing, the socket's rules, and each group of client protocol methods.

mod common;

use std::net::SocketAddr;
use std::time::Duration;

use common::{Client, HoldingAdapter, TestServer, fake_agent, get, next_run, post, post_text};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use zerohead_core::rpc::METHODS;
use zerohead_core::{
    Actor, AdapterKind, AgentTrust, DeviceId, TaskKind, TaskPriority, TaskStatus, WakeReason,
};
use zerohead_server::PAIRING_CODE_LIFETIME;
use zerohead_store::{NewAgent, NewTask, Store};

/// A company plus a socket that is logged in and subscribed to it.
async fn company(server: &TestServer) -> (Client, String) {
    let mut client = server.client().await;
    let company = client.ok("companies.create", json!({"name": "Acme"})).await;
    let company_id = company["company"]["id"].as_str().unwrap().to_owned();
    client
        .ok("events.subscribe", json!({"company_id": company_id}))
        .await;
    client.event_named("company.created").await;
    (client, company_id)
}

async fn agent(
    client: &mut Client,
    company_id: &str,
    name: &str,
    reports_to: Option<&Value>,
) -> Value {
    let params = json!({
        "company_id": company_id,
        "name": name,
        "title": "Engineer",
        "adapter": "claude_code",
        "reports_to": reports_to,
    });
    client.ok("agents.create", params).await["agent"].clone()
}

fn names(list: &Value, field: &str) -> Vec<String> {
    let items = list.as_array().unwrap();
    items
        .iter()
        .map(|item| item[field].as_str().unwrap().to_owned())
        .collect()
}

// Plain HTTP

#[tokio::test]
async fn health_answers_and_unknown_api_routes_do_not() {
    let server = TestServer::start().await;
    let (status, body) = get(&server.url("/api/health")).await;
    assert_eq!(status, 200);
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["ok"], true);

    let (status, body) = get(&server.url("/api/nope")).await;
    assert_eq!(status, 404);
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["error"]["code"],
        "not_found"
    );

    let (status, _) = get(&server.url("/mcp")).await;
    assert_eq!(status, 405, "the tool endpoint only takes POST");
    server.stop().await;
}

#[tokio::test]
async fn host_and_origin_must_be_allowed_before_request_handling() {
    let server = TestServer::start_with(|config| {
        config.allowed_hosts = vec!["desk.example".into()];
    })
    .await;
    let url = server.url("/api/health");
    let port = server.server.address().port();
    let evil_host_url = url.clone();
    let evil_host = tokio::task::spawn_blocking(move || {
        ureq::get(&evil_host_url)
            .header("Host", format!("evil.example:{port}"))
            .call()
            .unwrap_err()
    })
    .await
    .unwrap();
    assert!(matches!(evil_host, ureq::Error::StatusCode(403)));
    let evil_origin_url = url.clone();
    let evil_origin = tokio::task::spawn_blocking(move || {
        ureq::get(&evil_origin_url)
            .header("Origin", &format!("https://evil.example:{port}"))
            .call()
            .unwrap_err()
    })
    .await
    .unwrap();
    assert!(matches!(evil_origin, ureq::Error::StatusCode(403)));
    let allowed_url = url.clone();
    let allowed = tokio::task::spawn_blocking(move || {
        ureq::get(&allowed_url)
            .header("Host", format!("desk.example:{port}"))
            .header("Origin", "https://desk.example")
            .call()
            .unwrap()
            .status()
            .as_u16()
    })
    .await
    .unwrap();
    assert_eq!(allowed, 200);

    for (host, origin) in [
        (format!("evil.example:{port}"), "https://desk.example"),
        (format!("desk.example:{port}"), "https://evil.example"),
    ] {
        let mut request = format!("ws://{}/ws", server.server.address())
            .into_client_request()
            .unwrap();
        request.headers_mut().insert(
            axum::http::header::HOST,
            host.parse().expect("valid Host header"),
        );
        request.headers_mut().insert(
            axum::http::header::ORIGIN,
            origin.parse().expect("valid Origin header"),
        );
        let refused = tokio_tungstenite::connect_async(request).await.unwrap_err();
        let tokio_tungstenite::tungstenite::Error::Http(response) = refused else {
            panic!("expected an HTTP rejection, got {refused:?}");
        };
        assert_eq!(response.status(), 403);
    }
    server.stop().await;
}

#[tokio::test]
async fn host_and_origin_refusals_use_the_http_error_envelope() {
    let server = TestServer::start_with(|config| {
        config.allowed_hosts = vec!["desk.example".into()];
    })
    .await;
    let address = server.server.address();
    let port = address.port();

    let (status, body) = raw_http(
        address,
        &format!(
            "GET /api/health HTTP/1.1\r\nHost: evil.example:{port}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["error"]["code"],
        "forbidden"
    );

    let (status, body) = raw_http(
        address,
        &format!(
            "GET /api/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.example\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["error"]["code"],
        "forbidden"
    );

    let (status, body) = raw_http(
        address,
        &format!(
            "GET /api/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nHost: evil.example:{port}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(status, 400, "two Host headers are refused: {body}");
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["error"]["code"],
        "invalid"
    );

    let (status, body) = raw_http(
        address,
        &format!("GET /api/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(
        status, 200,
        "one allowed Host still reaches the route: {body}"
    );
    server.stop().await;
}

async fn raw_http(address: SocketAddr, request: &str) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).await.unwrap();
    let text = String::from_utf8_lossy(&bytes);
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((text.as_ref(), ""));
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap()
        .parse()
        .unwrap();
    (status, body.to_owned())
}

#[tokio::test]
async fn pairing_failures_are_rate_limited_server_wide() {
    let server = TestServer::start().await;
    for attempt in 0..10 {
        let (status, _) = post(
            &server.url("/api/pair"),
            None,
            json!({"code":"wrong", "device_name":"Phone"}),
        )
        .await;
        assert_eq!(status, 401, "failure {attempt} is below the limit");
    }
    let (status, body) = post(
        &server.url("/api/pair"),
        None,
        json!({"code":"wrong", "device_name":"Phone"}),
    )
    .await;
    assert_eq!(status, 429, "the eleventh failure is refused: {body}");
    let retry_url = server.url("/api/pair");
    let retry_header = tokio::task::spawn_blocking(move || {
        let client = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .new_agent();
        let response = client
            .post(&retry_url)
            .header("Content-Type", "application/json")
            .send(json!({"code":"wrong-again", "device_name":"Phone"}).to_string())
            .unwrap();
        response
            .headers()
            .get("retry-after")
            .map(|header| header.to_str().unwrap().to_owned())
    })
    .await
    .unwrap();
    assert_eq!(retry_header.as_deref(), Some("60"));
    let code = server
        .server
        .store()
        .create_pairing_code(PAIRING_CODE_LIFETIME)
        .unwrap();
    let (status, body) = post(
        &server.url("/api/pair"),
        None,
        json!({"code":code, "device_name":"Phone"}),
    )
    .await;
    assert_eq!(
        status, 200,
        "a successful pairing is never throttled: {body}"
    );
    server.stop().await;
}

#[tokio::test]
async fn without_a_built_web_app_a_placeholder_page_is_served() {
    let server = TestServer::start().await;
    for path in ["/", "/pair", "/some/app/route"] {
        let (status, body) = get(&server.url(path)).await;
        assert_eq!(status, 200, "{path}");
        assert!(body.contains("zerohead is running"), "{path}: {body}");
    }
    server.stop().await;
}

#[tokio::test]
async fn a_built_web_app_is_served_with_its_own_routes() {
    let web = tempfile::tempdir().unwrap();
    std::fs::write(web.path().join("index.html"), "<h1>the app</h1>").unwrap();
    std::fs::create_dir(web.path().join("assets")).unwrap();
    std::fs::write(
        web.path().join("assets").join("app.js"),
        "console.log('app')",
    )
    .unwrap();
    let web_dir = web.path().to_owned();
    let server = TestServer::start_with(move |config| config.web_dir = Some(web_dir)).await;

    assert_eq!(
        get(&server.url("/")).await,
        (200, "<h1>the app</h1>".to_owned())
    );
    assert_eq!(
        get(&server.url("/assets/app.js")).await,
        (200, "console.log('app')".to_owned())
    );
    let (status, body) = get(&server.url("/pair")).await;
    assert_eq!(
        (status, body.as_str()),
        (200, "<h1>the app</h1>"),
        "app routes get index.html"
    );
    assert_eq!(
        get(&server.url("/api/health")).await.0,
        200,
        "the API still answers"
    );
    server.stop().await;
}

/// With the `embedded-web` feature (CI builds it with ZEROHEAD_EMBED_WEB_DIR set to
/// tests/web-fixture), the app inside the program answers through the router.
#[cfg(feature = "embedded-web")]
#[tokio::test]
async fn embedded_web_app_is_served_through_the_router() {
    let server = TestServer::start_with(|config| config.web_dir = None).await;
    let (status, index) = get(&server.url("/")).await;
    assert_eq!(status, 200);
    assert!(
        !index.contains("zerohead is running"),
        "not the placeholder: {index}"
    );
    assert_eq!(
        get(&server.url("/pair")).await,
        (200, index.clone()),
        "app routes get index.html"
    );
    let asset = index
        .split('"')
        .find(|part| part.starts_with("/assets/") && part.ends_with(".js"))
        .expect("index.html names a script under /assets/");
    let (status, body) = get(&server.url(asset)).await;
    assert_eq!(status, 200, "{asset}");
    assert_ne!(body, index, "{asset} is the file, not index.html");
    assert_eq!(
        get(&server.url("/api/health")).await.0,
        200,
        "the API still answers"
    );
    server.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn static_files_cannot_escape_the_web_root_through_symlinks() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let web = dir.path().join("web");
    std::fs::create_dir(&web).unwrap();
    std::fs::write(web.join("index.html"), "app").unwrap();
    let outside = dir.path().join("secret.txt");
    std::fs::write(&outside, "secret").unwrap();
    symlink(&outside, web.join("leak")).unwrap();
    let server = TestServer::start_with(|config| config.web_dir = Some(web)).await;
    let (status, body) = get(&server.url("/leak")).await;
    assert_eq!(status, 404, "outside file is never served: {body}");
    server.stop().await;
}

// Pairing

#[tokio::test]
async fn a_pairing_code_works_exactly_once() {
    let server = TestServer::start().await;
    let code = server
        .server
        .store()
        .create_pairing_code(Duration::from_secs(600))
        .unwrap();
    let body = json!({"code": code, "device_name": "Laptop"});

    let (status, paired) = post(&server.url("/api/pair"), None, body.clone()).await;
    assert_eq!(status, 200, "{paired}");
    let token = paired["token"].as_str().unwrap();
    assert_eq!(token.len(), 64);
    assert!(paired["device_id"].is_string());

    let (status, again) = post(&server.url("/api/pair"), None, body).await;
    assert_eq!(status, 401, "a code is used up by its first use");
    assert_eq!(again["error"]["code"], "unauthenticated");

    let mut client = server.connect().await;
    let login = client.ok("auth.login", json!({"token": token})).await;
    assert_eq!(login["device"]["id"], paired["device_id"]);
    assert_eq!(login["device"]["name"], "Laptop");
    server.stop().await;
}

#[tokio::test]
async fn expired_wrong_and_malformed_pairing_requests_are_refused() {
    let server = TestServer::start().await;
    let url = server.url("/api/pair");
    let store = server.server.store();

    let expired = store.create_pairing_code(Duration::ZERO).unwrap();
    let (status, body) = post(
        &url,
        None,
        json!({"code": expired, "device_name": "Laptop"}),
    )
    .await;
    assert_eq!(
        (status, &body["error"]["code"]),
        (401, &json!("unauthenticated")),
        "expired code"
    );

    let (status, _) = post(
        &url,
        None,
        json!({"code": "AAAA-AAAA", "device_name": "Laptop"}),
    )
    .await;
    assert_eq!(status, 401, "wrong code");

    let (status, body) = post_text(&url, None, "not json".into()).await;
    assert_eq!(status, 400, "{body}");
    let (status, body) = post(&url, None, json!({"code": "AAAA-AAAA"})).await;
    assert_eq!(
        (status, &body["error"]["code"]),
        (400, &json!("invalid")),
        "no device name"
    );

    // A request that is refused for its device name does not use the code up.
    let code = store.create_pairing_code(Duration::from_secs(600)).unwrap();
    let (status, _) = post(&url, None, json!({"code": code, "device_name": "  "})).await;
    assert_eq!(status, 400);
    let (status, _) = post(&url, None, json!({"code": code, "device_name": "Laptop"})).await;
    assert_eq!(status, 200);
    assert_eq!(store.list_devices().unwrap().len(), 1);
    server.stop().await;
}

// The socket

#[tokio::test]
async fn the_first_request_must_be_auth_login() {
    let server = TestServer::start().await;
    let token = server.pair("Laptop").await;
    let mut client = server.connect().await;

    for method in [
        "companies.list",
        "events.subscribe",
        "devices.list",
        "no.such_method",
    ] {
        assert_eq!(
            client.fails(method, json!({})).await,
            "unauthenticated",
            "{method}"
        );
    }
    assert_eq!(
        client.fails("auth.login", json!({"token": "wrong"})).await,
        "unauthenticated"
    );
    assert_eq!(client.fails("auth.login", json!({})).await, "invalid");
    assert_eq!(
        client.fails("companies.list", json!({})).await,
        "unauthenticated",
        "still locked"
    );

    // Nothing is pushed to a socket that has not logged in.
    let mut other = server.client().await;
    other.ok("companies.create", json!({"name": "Acme"})).await;
    assert!(client.no_event_within(Duration::from_millis(200)).await);

    client.ok("auth.login", json!({"token": token})).await;
    assert_eq!(
        client.ok("companies.list", json!({})).await["companies"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        client.fails("auth.login", json!({"token": token})).await,
        "invalid",
        "only once"
    );
    server.stop().await;
}

#[tokio::test]
async fn an_unauthenticated_socket_is_closed_after_ten_seconds() {
    let server = TestServer::start().await;
    let mut client = server.connect().await;
    let frame = tokio::time::timeout(Duration::from_secs(12), client.frame())
        .await
        .expect("login timeout closed the socket");
    assert!(frame.is_none(), "an idle unauthenticated socket is closed");
    server.stop().await;
}

#[tokio::test]
async fn unauthenticated_sockets_are_capped_at_sixty_four() {
    let server = TestServer::start().await;
    let mut sockets = Vec::new();
    for _ in 0..64 {
        sockets.push(server.connect().await);
    }
    let url = format!("ws://{}/ws", server.server.address());
    let refused = tokio_tungstenite::connect_async(url).await.unwrap_err();
    let tokio_tungstenite::tungstenite::Error::Http(response) = refused else {
        panic!("expected an HTTP rejection, got {refused:?}");
    };
    assert_eq!(response.status(), 429);
    drop(sockets);
    server.stop().await;
}

#[tokio::test]
async fn bad_frames_get_an_error_and_the_socket_stays_usable() {
    let server = TestServer::start().await;
    let mut client = server.client().await;

    client.send_text("this is not json").await;
    let frame = client.frame().await.unwrap();
    assert_eq!(
        (&frame["ok"], &frame["error"]["code"]),
        (&json!(false), &json!("invalid"))
    );

    client.send_text(r#"{"id":"x9","params":{}}"#).await;
    let frame = client.frame().await.unwrap();
    assert_eq!(
        frame["id"], "x9",
        "the error is matched to the request when it has an ID"
    );
    assert_eq!(frame["error"]["code"], "invalid");

    assert_eq!(client.fails("no.such_method", json!({})).await, "invalid");
    assert_eq!(
        client.fails("companies.create", json!({"name": 7})).await,
        "invalid"
    );
    // params may be left out when a method takes none
    client
        .send_text(r#"{"id":"1","method":"companies.list"}"#)
        .await;
    assert_eq!(client.frame().await.unwrap()["ok"], true);
    server.stop().await;
}

#[tokio::test]
async fn every_method_in_the_design_is_implemented() {
    let server = TestServer::start().await;
    let mut client = server.connect().await;
    let token = server.pair("Laptop").await;
    for method in METHODS {
        if method == "auth.login" {
            client.ok(method, json!({"token": token})).await;
            continue;
        }
        let expects_success = matches!(
            method,
            "devices.list"
                | "companies.list"
                | "usage.windows"
                | "connectors.presets"
                | "push.public_key"
                | "push.unsubscribe"
                | "connect.status"
                | "connect.pair_cancel"
                | "remotes.list"
                | "harness.list"
                | "harness.models"
                | "harness.commands"
                | "openrouter.models"
                | "composio.status"
                | "composio.remove_key"
                | "composio.test_key"
                | "composio.cli_status"
                | "composio.cli_logout"
                | "fallback.cooldowns"
                | "templates.list"
                | "chat.status"
                | "standalone_chat.list"
                | "fs.list_dirs"
                | "personal_skills.list"
                | "personal_skills.sources.list"
                | "voice.status"
                | "voice.test"
        );
        match client.call(method, json!({})).await {
            Ok(_) => assert!(
                expects_success,
                "{method} unexpectedly accepts empty params"
            ),
            Err(error) => {
                assert!(
                    !expects_success,
                    "{method} should succeed without params: {error:?}"
                );
                assert_eq!(
                    error.code,
                    zerohead_core::ErrorCode::Invalid,
                    "{method}: {error:?}"
                );
                assert!(
                    !error.message.contains("unknown method"),
                    "{method} is not implemented"
                );
            }
        }
    }
    assert_eq!(METHODS.len(), 206);
    server.stop().await;
}

#[tokio::test]
async fn events_reach_only_subscribers_and_count_up_per_connection() {
    let server = TestServer::start().await;
    let (mut subscriber, company_id) = company(&server).await;
    let mut bystander = server.client().await;
    let create = json!({"company_id": company_id, "title": "First"});

    subscriber.ok("tasks.create", create.clone()).await;
    let first = subscriber.event().await;
    assert_eq!(
        (&first["event"], &first["company_id"]),
        (&json!("task.created"), &json!(company_id))
    );
    assert_eq!(first["data"]["task"]["title"], "First");
    subscriber.ok("tasks.create", create.clone()).await;
    let second = subscriber.event().await;
    assert_eq!(
        second["seq"].as_u64().unwrap(),
        first["seq"].as_u64().unwrap() + 1
    );
    assert!(
        bystander.no_event_within(Duration::from_millis(200)).await,
        "not subscribed"
    );

    // Company events go to every logged-in connection, each with its own count from 1.
    subscriber
        .ok(
            "companies.update",
            json!({"company_id": company_id, "name": "Acme Ltd"}),
        )
        .await;
    let update = bystander.event().await;
    assert_eq!(
        (&update["event"], update["seq"].as_u64()),
        (&json!("company.updated"), Some(1))
    );
    assert_eq!(update["data"]["company"]["name"], "Acme Ltd");
    subscriber.event_named("company.updated").await;

    subscriber
        .ok("events.unsubscribe", json!({"company_id": company_id}))
        .await;
    subscriber.ok("tasks.create", create).await;
    assert!(
        subscriber.no_event_within(Duration::from_millis(200)).await,
        "unsubscribed"
    );

    let unknown = json!({"company_id": "00000000-0000-7000-8000-000000000000"});
    assert_eq!(
        subscriber.fails("events.subscribe", unknown).await,
        "not_found"
    );
    server.stop().await;
}

// Session methods

#[tokio::test]
async fn devices_can_be_listed_and_revoked() {
    let server = TestServer::start().await;
    let phone_token = server.pair("Phone").await;
    let mut phone = server.connect().await;
    let phone_id =
        phone.ok("auth.login", json!({"token": phone_token})).await["device"]["id"].clone();
    let mut laptop = server.client().await;

    let devices = laptop.ok("devices.list", json!({})).await["devices"].clone();
    assert_eq!(names(&devices, "name"), ["Phone", "Test device"]);
    assert!(devices[0]["last_seen_at"].is_number());
    assert!(devices[0].get("token").is_none() && devices[0].get("token_hash").is_none());

    laptop
        .ok("devices.revoke", json!({"device_id": phone_id}))
        .await;
    assert_eq!(
        phone.frame().await,
        None,
        "the revoked device's socket is closed"
    );
    let mut retry = server.connect().await;
    assert_eq!(
        retry
            .fails("auth.login", json!({"token": phone_token}))
            .await,
        "unauthenticated"
    );
    let devices = laptop.ok("devices.list", json!({})).await["devices"].clone();
    assert_eq!(names(&devices, "name"), ["Test device"]);
    assert_eq!(
        laptop
            .fails("devices.revoke", json!({"device_id": phone_id}))
            .await,
        "not_found"
    );
    server.stop().await;
}

#[tokio::test]
async fn a_socket_closes_if_its_device_disappears_without_a_revoke_notice() {
    let server = TestServer::start().await;
    let token = server.pair("Phone").await;
    let mut phone = server.connect().await;
    let device_id = phone.ok("auth.login", json!({"token": token})).await["device"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Delete directly so this connection misses the normal broadcast notification.
    assert!(
        server
            .server
            .store()
            .delete_device(&DeviceId::from(device_id))
            .unwrap()
    );
    phone
        .send_text(r#"{"id":"1","method":"companies.list"}"#)
        .await;
    let frame = tokio::time::timeout(Duration::from_secs(2), phone.frame())
        .await
        .expect("revoked socket closed promptly");
    assert!(frame.is_none(), "a revoked device receives no response");
    server.stop().await;
}

// Companies

#[tokio::test]
async fn companies_can_be_created_read_and_renamed() {
    let server = TestServer::start().await;
    let mut client = server.client().await;

    let acme = client
        .ok("companies.create", json!({"name": "  Acme "}))
        .await["company"]
        .clone();
    assert_eq!(acme["name"], "Acme", "names are trimmed");
    let created = client.event().await;
    assert_eq!(
        (&created["event"], &created["data"]["company"]),
        (&json!("company.created"), &acme)
    );
    client
        .ok("companies.create", json!({"name": "Other"}))
        .await;

    let listed = client.ok("companies.list", json!({})).await["companies"].clone();
    assert_eq!(names(&listed, "name"), ["Acme", "Other"]);
    let by_id = json!({"company_id": acme["id"]});
    assert_eq!(
        client.ok("companies.get", by_id.clone()).await["company"],
        acme
    );

    let renamed = client
        .ok(
            "companies.update",
            json!({"company_id": acme["id"], "name": "Acme Ltd"}),
        )
        .await;
    assert_eq!(renamed["company"]["name"], "Acme Ltd");
    assert_eq!(
        client.ok("companies.get", by_id).await["company"]["name"],
        "Acme Ltd"
    );

    assert_eq!(
        client
            .fails("companies.create", json!({"name": "  "}))
            .await,
        "invalid"
    );
    assert_eq!(
        client
            .fails(
                "companies.update",
                json!({"company_id": acme["id"], "name": ""})
            )
            .await,
        "invalid"
    );
    assert_eq!(
        client
            .fails("companies.get", json!({"company_id": "../../etc"}))
            .await,
        "not_found"
    );
    assert_eq!(
        client
            .fails("tasks.list", json!({"company_id": "nope"}))
            .await,
        "not_found"
    );
    server.stop().await;
}

// Projects

#[tokio::test]
async fn projects_can_be_created_listed_and_updated() {
    let server = TestServer::start().await;
    let (mut client, company_id) = company(&server).await;
    let folder = server.dir.path().to_string_lossy().into_owned();

    let params = json!({"company_id": company_id, "name": "Site", "path": folder});
    let project = client.ok("projects.create", params).await["project"].clone();
    assert_eq!(
        (&project["name"], &project["path"]),
        (&json!("Site"), &json!(folder))
    );
    assert_eq!(project["environment"], "local");
    assert_eq!(client.event().await["event"], "project.created");

    let update = json!({"company_id": company_id, "project_id": project["id"], "name": "Website"});
    let updated = client.ok("projects.update", update).await["project"].clone();
    assert_eq!(
        (&updated["name"], &updated["path"]),
        (&json!("Website"), &json!(folder))
    );
    assert_eq!(client.event().await["data"]["project"]["name"], "Website");
    let listed = client
        .ok("projects.list", json!({"company_id": company_id}))
        .await["projects"]
        .clone();
    assert_eq!(listed, json!([updated]));

    let relative = json!({"company_id": company_id, "name": "Rel", "path": "some/folder"});
    assert_eq!(client.fails("projects.create", relative).await, "invalid");
    let unnamed = json!({"company_id": company_id, "name": "", "path": folder});
    assert_eq!(client.fails("projects.create", unnamed).await, "invalid");
    let unknown = json!({"company_id": company_id, "project_id": "nope", "name": "x"});
    assert_eq!(client.fails("projects.update", unknown).await, "not_found");
    server.stop().await;
}

// Agents

#[tokio::test]
async fn agents_can_be_created_and_updated_and_stay_a_tree() {
    let server = TestServer::start().await;
    let (mut client, company_id) = company(&server).await;

    let boss = agent(&mut client, &company_id, "Boss", None).await;
    assert_eq!(client.event().await["event"], "agent.created");
    let worker = agent(&mut client, &company_id, "Worker", Some(&boss["id"])).await;
    let junior = agent(&mut client, &company_id, "Junior", Some(&worker["id"])).await;
    assert_eq!(worker["reports_to"], boss["id"]);
    assert_eq!(
        (
            &worker["status"],
            &worker["trust"],
            &worker["adapter_config"]
        ),
        (&json!("active"), &json!("trusted"), &json!({}))
    );
    assert_eq!(worker["heartbeat_interval_s"], Value::Null);

    let intern = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Intern",
                "title": "Intern",
                "adapter": "claude_code",
                "trust": "low",
            }),
        )
        .await["agent"]
        .clone();
    assert_eq!(intern["trust"], "low");
    assert_eq!(
        client
            .ok(
                "agents.get",
                json!({"company_id": company_id, "agent_id": intern["id"]}),
            )
            .await["agent"]["trust"],
        "low"
    );

    let listed = client
        .ok("agents.list", json!({"company_id": company_id}))
        .await["agents"]
        .clone();
    assert_eq!(
        names(&listed, "name"),
        ["Boss", "Worker", "Junior", "Intern"]
    );
    let by_id = json!({"company_id": company_id, "agent_id": worker["id"]});
    assert_eq!(
        client.ok("agents.get", by_id.clone()).await["agent"],
        worker
    );

    let update = |changes: Value| {
        let mut params = by_id.clone();
        params
            .as_object_mut()
            .unwrap()
            .extend(changes.as_object().unwrap().clone());
        params
    };
    let changed = client
        .ok(
            "agents.update",
            update(json!({
                "title": "Designer",
                "status": "paused",
                "trust": "low",
                "heartbeat_interval_s": 600,
                "instructions": "Be kind.",
                "adapter_config": {"model": "opus"},
            })),
        )
        .await["agent"]
        .clone();
    assert_eq!(
        (&changed["title"], &changed["status"], &changed["trust"]),
        (&json!("Designer"), &json!("paused"), &json!("low"))
    );
    assert_eq!(changed["heartbeat_interval_s"], 600);
    assert_eq!(changed["adapter_config"], json!({"model": "opus"}));
    assert_eq!(
        changed["reports_to"], boss["id"],
        "fields that were not sent are kept"
    );

    let cleared = client
        .ok(
            "agents.update",
            update(json!({"heartbeat_interval_s": null, "reports_to": null})),
        )
        .await;
    assert_eq!(cleared["agent"]["heartbeat_interval_s"], Value::Null);
    assert_eq!(cleared["agent"]["reports_to"], Value::Null);
    client
        .ok("agents.update", update(json!({"reports_to": boss["id"]})))
        .await;

    // The tree stays a tree.
    let boss_under = |under: &Value| json!({"company_id": company_id, "agent_id": boss["id"], "reports_to": under});
    assert_eq!(
        client.fails("agents.update", boss_under(&boss["id"])).await,
        "invalid",
        "itself"
    );
    assert_eq!(
        client
            .fails("agents.update", boss_under(&worker["id"]))
            .await,
        "invalid",
        "a report"
    );
    assert_eq!(
        client
            .fails("agents.update", boss_under(&junior["id"]))
            .await,
        "invalid",
        "a report's report"
    );
    assert_eq!(
        client
            .fails("agents.update", boss_under(&json!("nope")))
            .await,
        "invalid",
        "nobody"
    );

    for bad in [
        json!({"name": " "}),
        json!({"heartbeat_interval_s": 0}),
        json!({"adapter_config": "claude"}),
        json!({"adapter": "telepathy"}),
        json!({"status": "asleep"}),
        json!({"trust": "root"}),
    ] {
        assert_eq!(
            client.fails("agents.update", update(bad.clone())).await,
            "invalid",
            "{bad}"
        );
    }
    let unknown = json!({"company_id": company_id, "agent_id": "nope"});
    assert_eq!(client.fails("agents.get", unknown).await, "not_found");
    let orphan = json!({"company_id": company_id, "name": "X", "title": "Y", "adapter": "codex", "reports_to": "nope"});
    assert_eq!(client.fails("agents.create", orphan).await, "invalid");
    server.stop().await;
}

// Tasks

#[tokio::test]
async fn tasks_can_be_created_listed_updated_and_commented_on() {
    let mut specs = None;
    let server =
        TestServer::start_with(|config| specs = Some(HoldingAdapter::install(config))).await;
    let (mut client, company_id) = company(&server).await;
    let ada = agent(&mut client, &company_id, "Ada", None).await;
    client.event_named("agent.created").await;

    let first = client
        .ok(
            "tasks.create",
            json!({"company_id": company_id, "title": " Design it "}),
        )
        .await["task"]
        .clone();
    assert_eq!(first["title"], "Design it");
    assert_eq!(
        (&first["status"], &first["kind"], &first["priority"]),
        (&json!("todo"), &json!("work"), &json!("medium"))
    );
    assert_eq!(
        (&first["number"], &first["created_by"]),
        (&json!(1), &json!("user"))
    );
    assert_eq!(client.event().await["event"], "task.created");

    let second = client
        .ok(
            "tasks.create",
            json!({
                "company_id": company_id,
                "title": "Build it",
                "description": "With care.",
                "status": "backlog",
                "priority": "urgent",
                "parent_task_id": first["id"],
                "blocked_by": [first["id"]],
            }),
        )
        .await["task"]
        .clone();
    assert_eq!(
        (&second["number"], &second["blocked_by"]),
        (&json!(2), &json!([first["id"]]))
    );
    assert_eq!(second["parent_task_id"], first["id"]);

    let list = |filter: Value| {
        let mut params = json!({"company_id": company_id});
        params
            .as_object_mut()
            .unwrap()
            .extend(filter.as_object().unwrap().clone());
        params
    };
    let all = client.ok("tasks.list", list(json!({}))).await["tasks"].clone();
    assert_eq!(names(&all, "title"), ["Design it", "Build it"]);
    let backlog = client
        .ok("tasks.list", list(json!({"status": "backlog"})))
        .await["tasks"]
        .clone();
    assert_eq!(names(&backlog, "title"), ["Build it"]);

    // Assigning wakes the agent: a run starts and checks the task out.
    let by_id = json!({"company_id": company_id, "task_id": second["id"]});
    let update = |changes: Value| {
        let mut params = by_id.clone();
        params
            .as_object_mut()
            .unwrap()
            .extend(changes.as_object().unwrap().clone());
        params
    };
    let assigned = client
        .ok(
            "tasks.update",
            update(json!({"assignee_agent_id": ada["id"], "status": "todo"})),
        )
        .await["task"]
        .clone();
    assert_eq!(
        (&assigned["assignee_agent_id"], &assigned["status_version"]),
        (&ada["id"], &json!(1))
    );
    next_run(specs.as_mut().unwrap()).await;
    let mine = client
        .ok("tasks.list", list(json!({"assignee_agent_id": ada["id"]})))
        .await["tasks"]
        .clone();
    assert_eq!(names(&mine, "title"), ["Build it"]);
    let run_started = client.event_named("run.started").await;
    let checked_out = client.event_named("task.updated").await;
    assert_eq!(
        checked_out["data"]["task"]["checkout_run_id"],
        run_started["data"]["run"]["id"]
    );

    let unassigned = client
        .ok(
            "tasks.update",
            update(json!({"assignee_agent_id": null, "blocked_by": [], "title": "Build it well"})),
        )
        .await["task"]
        .clone();
    assert_eq!(unassigned["assignee_agent_id"], Value::Null);
    assert_eq!(
        (&unassigned["blocked_by"], &unassigned["title"]),
        (&json!([]), &json!("Build it well"))
    );
    assert_eq!(
        client.ok("tasks.get", by_id.clone()).await["task"],
        unassigned
    );

    let comment = client
        .ok("tasks.comment", update(json!({"body": "Looks good"})))
        .await["comment"]
        .clone();
    assert_eq!(
        (&comment["author"], &comment["body"]),
        (&json!("user"), &json!("Looks good"))
    );
    assert_eq!(
        client.event_named("comment.created").await["data"]["comment"],
        comment
    );
    assert_eq!(
        client.ok("tasks.comments", by_id.clone()).await["comments"],
        json!([comment])
    );

    assert_eq!(
        client
            .fails(
                "tasks.create",
                json!({"company_id": company_id, "title": "  "})
            )
            .await,
        "invalid"
    );
    assert_eq!(
        client
            .fails(
                "tasks.create",
                json!({"company_id": company_id, "title": "x", "assignee_agent_id": "nope"})
            )
            .await,
        "not_found"
    );
    assert_eq!(
        client
            .fails("tasks.update", update(json!({"status": "finished"})))
            .await,
        "invalid"
    );
    assert_eq!(
        client
            .fails(
                "tasks.update",
                update(json!({"parent_task_id": second["id"]}))
            )
            .await,
        "invalid"
    );
    assert_eq!(
        client
            .fails("tasks.comment", update(json!({"body": ""})))
            .await,
        "invalid"
    );
    let unknown = json!({"company_id": company_id, "task_id": "nope"});
    for method in ["tasks.get", "tasks.comments", "tasks.update"] {
        assert_eq!(
            client.fails(method, unknown.clone()).await,
            "not_found",
            "{method}"
        );
    }
    server.stop().await;
}

#[tokio::test]
async fn tasks_update_cascade_closes_subtasks_emits_events_and_enforces_external_blockers() {
    let server = TestServer::start().await;
    let (mut client, company_id) = company(&server).await;

    let ext_blocker = client
        .ok(
            "tasks.create",
            json!({"company_id": company_id, "title": "External dependency"}),
        )
        .await["task"]
        .clone();
    let root = client
        .ok(
            "tasks.create",
            json!({"company_id": company_id, "title": "Parent task"}),
        )
        .await["task"]
        .clone();
    let child = client
        .ok(
            "tasks.create",
            json!({
                "company_id": company_id,
                "title": "Child task",
                "parent_task_id": root["id"],
            }),
        )
        .await["task"]
        .clone();
    let grandchild = client
        .ok(
            "tasks.create",
            json!({
                "company_id": company_id,
                "title": "Grandchild task",
                "parent_task_id": child["id"],
                "blocked_by": [ext_blocker["id"]],
            }),
        )
        .await["task"]
        .clone();
    let already_done = client
        .ok(
            "tasks.create",
            json!({
                "company_id": company_id,
                "title": "Already done child",
                "parent_task_id": root["id"],
                "status": "done",
            }),
        )
        .await["task"]
        .clone();
    // Drain task.created events.
    for _ in 0..5 {
        client.event_named("task.created").await;
    }

    // 1. Invalid: include_subtasks without status=done.
    let bad = client
        .call(
            "tasks.update",
            json!({
                "company_id": company_id,
                "task_id": root["id"],
                "status": "in_progress",
                "include_subtasks": true,
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(bad.code, zerohead_core::ErrorCode::Invalid);

    // 2. External open blocker on grandchild rejects entire cascade with Conflict naming #N <title>.
    let blocked = client
        .call(
            "tasks.update",
            json!({
                "company_id": company_id,
                "task_id": root["id"],
                "status": "done",
                "include_subtasks": true,
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(blocked.code, zerohead_core::ErrorCode::Conflict);
    let expected_name = format!(
        "#{} {}",
        ext_blocker["number"].as_i64().unwrap(),
        ext_blocker["title"].as_str().unwrap()
    );
    assert!(
        blocked.message.contains(&expected_name),
        "expected {expected_name} in {}",
        blocked.message
    );
    // Verify zero partial mutations.
    for id in [&root["id"], &child["id"], &grandchild["id"]] {
        let fetched = client
            .ok(
                "tasks.get",
                json!({"company_id": company_id, "task_id": id}),
            )
            .await["task"]
            .clone();
        assert_eq!(fetched["status"], "todo");
    }

    // 3. Close external blocker, add an internal blocker (root blocked by child), and cascade.
    client
        .ok(
            "tasks.update",
            json!({
                "company_id": company_id,
                "task_id": ext_blocker["id"],
                "status": "done",
            }),
        )
        .await;
    client.event_named("task.updated").await;
    client
        .ok(
            "tasks.update",
            json!({
                "company_id": company_id,
                "task_id": root["id"],
                "blocked_by": [child["id"]],
            }),
        )
        .await;
    client.event_named("task.updated").await;

    let result = client
        .ok(
            "tasks.update",
            json!({
                "company_id": company_id,
                "task_id": root["id"],
                "status": "done",
                "include_subtasks": true,
            }),
        )
        .await["task"]
        .clone();
    assert_eq!(result["id"], root["id"]);
    assert_eq!(result["status"], "done");

    // Expect Event::TaskUpdated for root, child, and grandchild (3 events).
    let mut event_ids = std::collections::HashSet::new();
    for _ in 0..3 {
        let ev = client.event_named("task.updated").await;
        assert_eq!(ev["data"]["task"]["status"], "done");
        event_ids.insert(ev["data"]["task"]["id"].as_str().unwrap().to_owned());
    }
    assert!(event_ids.contains(root["id"].as_str().unwrap()));
    assert!(event_ids.contains(child["id"].as_str().unwrap()));
    assert!(event_ids.contains(grandchild["id"].as_str().unwrap()));
    assert!(!event_ids.contains(already_done["id"].as_str().unwrap()));

    server.stop().await;
}

// Runs and activity

#[tokio::test]
async fn runs_can_be_listed_read_followed_and_cancelled() {
    let mut specs = None;
    let server =
        TestServer::start_with(|config| specs = Some(HoldingAdapter::install(config))).await;
    let mut specs = specs.unwrap();
    let (mut client, company_id) = company(&server).await;
    let ada = agent(&mut client, &company_id, "Ada", None).await;
    let task = client
        .ok(
            "tasks.create",
            json!({"company_id": company_id, "title": "Hold on", "assignee_agent_id": ada["id"]}),
        )
        .await["task"]
        .clone();

    let spec = next_run(&mut specs).await;
    let started = client.event_named("run.started").await["data"]["run"].clone();
    assert_eq!(started["id"], spec.run_id.as_str());
    let by_id = json!({"company_id": company_id, "run_id": started["id"]});

    // The holding run has logged two events and is still running.
    let first = client.event_named("run.event").await["data"]["entry"].clone();
    let second = client.event_named("run.event").await["data"]["entry"].clone();
    assert_eq!(
        (first["seq"].as_u64(), second["seq"].as_u64()),
        (Some(1), Some(2))
    );
    let run = client.ok("runs.get", by_id.clone()).await["run"].clone();
    assert_eq!(
        (&run["status"], &run["task_id"], &run["agent_id"]),
        (&json!("running"), &task["id"], &ada["id"])
    );
    assert_eq!(
        client.ok("runs.log", by_id.clone()).await["entries"],
        json!([first, second])
    );
    let mut after_first = by_id.clone();
    after_first["after_seq"] = json!(1);
    assert_eq!(
        client.ok("runs.log", after_first).await["entries"],
        json!([second])
    );

    let list = |filter: Value| {
        let mut params = json!({"company_id": company_id});
        params
            .as_object_mut()
            .unwrap()
            .extend(filter.as_object().unwrap().clone());
        params
    };
    for filter in [
        json!({}),
        json!({"agent_id": ada["id"]}),
        json!({"task_id": task["id"]}),
        json!({"limit": 1}),
    ] {
        let runs = client.ok("runs.list", list(filter.clone())).await["runs"].clone();
        assert_eq!(names(&runs, "id"), [spec.run_id.as_str()], "{filter}");
    }
    let nobodys = client
        .ok("runs.list", list(json!({"agent_id": "nobody"})))
        .await["runs"]
        .clone();
    assert_eq!(nobodys, json!([]));

    client.ok("runs.cancel", by_id.clone()).await;
    let finished = client.event_named("run.finished").await["data"]["run"].clone();
    assert_eq!(
        (&finished["status"], &finished["error"]),
        (&json!("cancelled"), &json!("cancelled"))
    );
    assert_eq!(
        client.fails("runs.cancel", by_id.clone()).await,
        "conflict",
        "it is no longer running"
    );
    assert_eq!(
        client.ok("runs.log", by_id).await["entries"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let unknown = json!({"company_id": company_id, "run_id": "../nope"});
    for method in ["runs.get", "runs.log", "runs.cancel"] {
        assert_eq!(
            client.fails(method, unknown.clone()).await,
            "not_found",
            "{method}"
        );
    }

    // Running an agent by hand starts a run without a task.
    client
        .ok(
            "agents.run_now",
            json!({"company_id": company_id, "agent_id": ada["id"]}),
        )
        .await;
    let manual = next_run(&mut specs).await;
    assert!(manual.prompt.contains("task_list_mine"));
    let runs = client.ok("runs.list", list(json!({}))).await["runs"].clone();
    assert_eq!(
        names(&runs, "id"),
        [manual.run_id.as_str(), spec.run_id.as_str()],
        "newest first"
    );
    assert_eq!(runs[0]["task_id"], Value::Null);

    client
        .ok(
            "agents.update",
            json!({"company_id": company_id, "agent_id": ada["id"], "status": "paused"}),
        )
        .await;
    let run_paused = json!({"company_id": company_id, "agent_id": ada["id"]});
    assert_eq!(client.fails("agents.run_now", run_paused).await, "conflict");
    let wrong_task = json!({"company_id": company_id, "agent_id": "nope"});
    assert_eq!(
        client.fails("agents.run_now", wrong_task).await,
        "not_found"
    );
    server.stop().await;
}

#[tokio::test]
async fn runs_list_can_ask_for_the_failed_runs_not_yet_seen() {
    let server = TestServer::start().await;
    let (mut client, company_id) = company(&server).await;
    let mut run_ids = std::collections::HashMap::new();
    for (name, scenario) in [("Fails", "fail"), ("Works", "text_only")] {
        let created = client
            .ok(
                "agents.create",
                json!({"company_id": company_id, "name": name, "title": "Engineer",
                       "adapter": "claude_code", "adapter_config": fake_agent(scenario)}),
            )
            .await["agent"]
            .clone();
        client
            .ok(
                "tasks.create",
                json!({"company_id": company_id, "title": name, "assignee_agent_id": created["id"]}),
            )
            .await;
        let finished = client.event_named("run.finished").await["data"]["run"].clone();
        assert_eq!(finished["agent_id"], created["id"]);
        run_ids.insert(scenario, finished);
    }
    assert_eq!(run_ids["fail"]["status"], "failed");
    assert_eq!(run_ids["text_only"]["status"], "succeeded");

    let unseen = json!({"company_id": company_id, "unseen_failed": true});
    let runs = client.ok("runs.list", unseen.clone()).await["runs"].clone();
    assert_eq!(
        names(&runs, "id"),
        vec![run_ids["fail"]["id"].as_str().unwrap()]
    );
    let everything = json!({"company_id": company_id, "unseen_failed": false});
    let all = client.ok("runs.list", everything).await["runs"].clone();
    assert_eq!(all.as_array().unwrap().len(), 2, "false is no filter");

    let by_id = json!({"company_id": company_id, "run_id": run_ids["fail"]["id"]});
    client.ok("runs.mark_seen", by_id).await;
    let runs = client.ok("runs.list", unseen).await["runs"].clone();
    assert_eq!(runs, json!([]), "opened, so it no longer needs the owner");
    server.stop().await;
}

#[tokio::test]
async fn a_finished_run_is_marked_seen_once_and_nothing_else_happens() {
    let mut specs = None;
    let server =
        TestServer::start_with(|config| specs = Some(HoldingAdapter::install(config))).await;
    let mut specs = specs.unwrap();
    let (mut client, company_id) = company(&server).await;
    let ada = agent(&mut client, &company_id, "Ada", None).await;
    client
        .ok(
            "tasks.create",
            json!({"company_id": company_id, "title": "Hold on", "assignee_agent_id": ada["id"]}),
        )
        .await;
    let spec = next_run(&mut specs).await;
    let started = client.event_named("run.started").await["data"]["run"].clone();
    let by_id = json!({"company_id": company_id, "run_id": started["id"]});
    assert_eq!(started["id"], spec.run_id.as_str());

    // Still running: nothing is recorded, and nobody is told.
    let run = client.ok("runs.mark_seen", by_id.clone()).await["run"].clone();
    assert_eq!(run["status"], "running");
    assert!(run.get("seen_at").is_none());

    client.ok("runs.cancel", by_id.clone()).await;
    let finished = loop {
        let event = client.event().await;
        let name = event["event"].as_str().unwrap().to_owned();
        assert_ne!(name, "run.updated", "a run still going was announced");
        if name == "run.finished" {
            break event["data"]["run"].clone();
        }
    };
    assert!(finished.get("seen_at").is_none(), "unseen until opened");
    let unseen = client.ok("runs.get", by_id.clone()).await["run"].clone();
    assert!(unseen.get("seen_at").is_none());

    // The first call sets it and announces it; the second changes and announces nothing.
    let seen = client.ok("runs.mark_seen", by_id.clone()).await["run"].clone();
    let seen_at = seen["seen_at"].as_i64().expect("set now");
    assert_eq!(seen["status"], "cancelled");
    let updated = client.event_named("run.updated").await["data"]["run"].clone();
    assert_eq!(updated, seen);
    let again = client.ok("runs.mark_seen", by_id.clone()).await["run"].clone();
    assert_eq!(again["seen_at"], seen_at);
    assert_eq!(
        client.ok("runs.get", by_id.clone()).await["run"]["seen_at"],
        seen_at
    );

    // Unknown runs, and runs of another company, are not found.
    let other = client
        .ok("companies.create", json!({"name": "Other"}))
        .await["company"]["id"]
        .clone();
    let elsewhere = json!({"company_id": other, "run_id": started["id"]});
    let nowhere = json!({"company_id": company_id, "run_id": "nope"});
    assert_eq!(client.fails("runs.mark_seen", elsewhere).await, "not_found");
    assert_eq!(client.fails("runs.mark_seen", nowhere).await, "not_found");

    // It started no run and woke no agent.
    while !client.no_event_within(Duration::from_millis(300)).await {
        let event = client.event().await;
        let name = event["event"].as_str().unwrap().to_owned();
        assert!(
            !["run.started", "run.updated", "run.finished"].contains(&name.as_str()),
            "unexpected {name}"
        );
    }
    assert!(specs.try_recv().is_err(), "no second run was started");
    let runs = client
        .ok("runs.list", json!({"company_id": company_id}))
        .await["runs"]
        .clone();
    assert_eq!(runs.as_array().unwrap().len(), 1);
    server.stop().await;
}

#[tokio::test]
async fn the_activity_log_lists_what_happened_newest_first() {
    let server = TestServer::start().await;
    let (mut client, company_id) = company(&server).await;
    let ada = agent(&mut client, &company_id, "Ada", None).await;
    let task = client
        .ok(
            "tasks.create",
            json!({"company_id": company_id, "title": "Do it"}),
        )
        .await["task"]
        .clone();
    client
        .ok(
            "tasks.comment",
            json!({"company_id": company_id, "task_id": task["id"], "body": "hm"}),
        )
        .await;

    let activity = client
        .ok("activity.list", json!({"company_id": company_id}))
        .await["activity"]
        .clone();
    assert_eq!(
        names(&activity, "action"),
        [
            "comment.created",
            "task.created",
            "agent.created",
            "company.created"
        ]
    );
    assert_eq!(
        (&activity[2]["entity_type"], &activity[2]["entity_id"]),
        (&json!("agent"), &ada["id"])
    );
    assert!(
        activity
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["actor"] == "user")
    );

    let latest = client
        .ok(
            "activity.list",
            json!({"company_id": company_id, "limit": 2}),
        )
        .await["activity"]
        .clone();
    assert_eq!(
        names(&latest, "action"),
        ["comment.created", "task.created"]
    );
    server.stop().await;
}

// Restart

#[tokio::test]
async fn a_starting_server_fails_the_runs_the_last_one_left_behind() {
    // What a server that died mid-run leaves in its data directory: a running run that holds
    // its task, and a wakeup that had not been picked up yet.
    let home = tempfile::tempdir().unwrap();
    let (company_id, run_id, task_id, waiting_id) = {
        let store = Store::open(home.path()).unwrap();
        let company = store.create_company("Acme").unwrap();
        let db = store.company(&company.id).unwrap();
        let agent = db
            .create_agent(NewAgent {
                name: "Ada".into(),
                title: "Engineer".into(),
                reports_to: None,
                adapter: AdapterKind::ClaudeCode,
                adapter_config: json!({}),
                trust: AgentTrust::Trusted,
                heartbeat_interval_s: None,
                instructions: String::new(),
                paused: false,
                independent: false,
                project_ids: Vec::new(),
                default_project_id: None,
                fallback_chain: Vec::new(),
                fallback_mode: None,
                workspace_mode: None,
                full_subagent_control: None,
            })
            .unwrap();
        let new_task = |title: &str| NewTask {
            title: title.into(),
            description: String::new(),
            status: TaskStatus::InProgress,
            kind: TaskKind::Work,
            priority: TaskPriority::Medium,
            project_id: None,
            assignee_agent_id: Some(agent.id.clone()),
            assignee_team_id: None,
            parent_task_id: None,
            created_by: Actor::User,
            blocked_by: Vec::new(),
            workspace_mode: None,
            model_override: None,
            effort_override: None,
            model_override_set_by: None,

            inherit_default_project: false,
            invoked_skill_path: None,
            invocation: None,
        };
        let task = db.create_task(new_task("Was running")).unwrap();
        let waiting = db.create_task(new_task("Was waiting")).unwrap();
        db.add_wakeup(&agent.id, Some(&task.id), WakeReason::Assignment)
            .unwrap();
        let wakeup = db.pending_wakeups().unwrap().remove(0);
        let run = db.claim_wakeup(&wakeup).unwrap().unwrap();
        db.mark_run_running(&run.id).unwrap();
        db.add_wakeup(&agent.id, Some(&waiting.id), WakeReason::Assignment)
            .unwrap();
        (
            company.id.to_string(),
            run.id.to_string(),
            task.id.to_string(),
            waiting.id.to_string(),
        )
    };

    // The next server starts on that directory.
    let mut specs = None;
    let data = home.path().to_owned();
    let server = TestServer::start_with(|config| {
        config.home = data;
        specs = Some(HoldingAdapter::install(config));
    })
    .await;
    let mut client = server.client().await;

    let run = client
        .ok(
            "runs.get",
            json!({"company_id": company_id, "run_id": run_id}),
        )
        .await["run"]
        .clone();
    assert_eq!(
        (&run["status"], &run["error"]),
        (&json!("failed"), &json!("orphaned"))
    );
    assert!(run["finished_at"].is_number());
    let by_task = json!({"company_id": company_id, "task_id": task_id});
    let task = client.ok("tasks.get", by_task.clone()).await["task"].clone();
    assert_eq!(
        task["checkout_run_id"],
        Value::Null,
        "the dead run's checkout is released"
    );
    let comments = client.ok("tasks.comments", by_task).await["comments"].clone();
    assert_eq!(comments.as_array().unwrap().len(), 1);
    assert_eq!(comments[0]["author"], "system");
    assert!(comments[0]["body"].as_str().unwrap().contains("orphaned"));

    // The wakeup that was still pending survived the restart and runs now. The orphaned task
    // is not picked up again.
    let resumed = next_run(specs.as_mut().unwrap()).await;
    assert!(
        resumed.prompt.contains(&format!("Task ID: {waiting_id}")),
        "{}",
        resumed.prompt
    );
    let runs = client
        .ok("runs.list", json!({"company_id": company_id}))
        .await["runs"]
        .clone();
    assert_eq!(runs.as_array().unwrap().len(), 2);
    server.stop().await;
}

// Memory

#[tokio::test]
async fn memory_api_covers_crud_search_paging_undo_conflict_proposals_and_events() {
    let server = TestServer::start().await;
    let (mut client, company_id) = company(&server).await;

    // Memory repo is opened lazily: creating the company has not created `<company>/memory` yet.
    let memory_dir = server
        .dir
        .path()
        .join("data")
        .join("companies")
        .join(&company_id)
        .join("memory");
    assert!(!memory_dir.exists(), "memory repo must open lazily");

    // Empty list opens lazily and returns no pages.
    let empty = client
        .ok("memory.list", json!({"company_id": company_id}))
        .await["pages"]
        .clone();
    assert_eq!(empty, json!([]));
    assert!(memory_dir.is_dir());

    // Write pages as the owner (authored as `user`), receiving memory.changed events.
    let first = client
        .ok(
            "memory.write",
            json!({
                "company_id": company_id,
                "path": "decisions/api.md",
                "content": "# API Style\n\nUse snake_case JSON.\n",
                "message": "Record API style",
            }),
        )
        .await["change"]
        .clone();
    assert_eq!(first["author_id"], "user");
    assert_eq!(first["author_name"], "user");
    assert_eq!(first["changed"], true);
    let ev1 = client.event_named("memory.changed").await;
    assert_eq!(ev1["data"]["change"]["id"], first["id"]);

    let second = client
        .ok(
            "memory.write",
            json!({
                "company_id": company_id,
                "path": "knowledge/billing.md",
                "content": "# Billing\n\nStripe webhooks use idempotency keys.\n",
                "message": "Document webhooks",
            }),
        )
        .await["change"]
        .clone();
    client.event_named("memory.changed").await;

    let third = client
        .ok(
            "memory.write",
            json!({
                "company_id": company_id,
                "path": "decisions/api.md",
                "content": "# API Style\n\nUse snake_case JSON and UUIDv7 IDs.\n",
                "message": "Add UUIDv7 rule",
            }),
        )
        .await["change"]
        .clone();
    client.event_named("memory.changed").await;

    // List (all and by folder), read, and search.
    let all_pages = client
        .ok("memory.list", json!({"company_id": company_id}))
        .await["pages"]
        .clone();
    assert_eq!(
        names(&all_pages, "path"),
        ["decisions/api.md", "knowledge/billing.md"]
    );
    let decisions_only = client
        .ok(
            "memory.list",
            json!({"company_id": company_id, "folder": "decisions"}),
        )
        .await["pages"]
        .clone();
    assert_eq!(names(&decisions_only, "path"), ["decisions/api.md"]);

    let page = client
        .ok(
            "memory.read",
            json!({"company_id": company_id, "path": "decisions/api.md"}),
        )
        .await["page"]
        .clone();
    assert_eq!(page["title"], "API Style");
    assert!(page["content"].as_str().unwrap().contains("UUIDv7"));

    let hits = client
        .ok(
            "memory.search",
            json!({"company_id": company_id, "query": "idempotency", "limit": 5}),
        )
        .await["hits"]
        .clone();
    assert_eq!(hits.as_array().unwrap().len(), 1);
    assert_eq!(hits[0]["path"], "knowledge/billing.md");

    // Paged changes and change_diff.
    let page1 = client
        .ok(
            "memory.changes",
            json!({"company_id": company_id, "limit": 2}),
        )
        .await;
    assert_eq!(
        names(&page1["changes"], "id"),
        [
            third["id"].as_str().unwrap(),
            second["id"].as_str().unwrap()
        ]
    );
    let next_before = page1["next_before"].as_str().unwrap().to_owned();
    let page2 = client
        .ok(
            "memory.changes",
            json!({"company_id": company_id, "limit": 2, "before": next_before}),
        )
        .await;
    assert_eq!(
        names(&page2["changes"], "id"),
        [first["id"].as_str().unwrap()]
    );
    assert!(page2.get("next_before").is_none());

    let diff = client
        .ok(
            "memory.change_diff",
            json!({"company_id": company_id, "change_id": third["id"]}),
        )
        .await;
    assert_eq!(diff["change_id"], third["id"]);
    assert!(diff["diff"].as_str().unwrap().contains("UUIDv7"));

    // Undo conflict: undoing `first` conflicts with `third` on the same line.
    assert_eq!(
        client
            .fails(
                "memory.undo",
                json!({"company_id": company_id, "change_id": first["id"]}),
            )
            .await,
        "conflict"
    );

    // Clean undo of `third` reverts to `first`'s content and emits memory.changed.
    let undone = client
        .ok(
            "memory.undo",
            json!({"company_id": company_id, "change_id": third["id"]}),
        )
        .await["change"]
        .clone();
    assert_eq!(undone["author_id"], "user");
    let undo_event = client.event_named("memory.changed").await;
    assert_eq!(undo_event["data"]["change"]["id"], undone["id"]);
    let reverted = client
        .ok(
            "memory.read",
            json!({"company_id": company_id, "path": "decisions/api.md"}),
        )
        .await["page"]
        .clone();
    assert!(!reverted["content"].as_str().unwrap().contains("UUIDv7"));

    // Delete page and verify it is gone and memory.changed is emitted.
    let deleted = client
        .ok(
            "memory.delete",
            json!({
                "company_id": company_id,
                "path": "knowledge/billing.md",
                "message": "Remove billing note",
            }),
        )
        .await["change"]
        .clone();
    let delete_event = client.event_named("memory.changed").await;
    assert_eq!(delete_event["data"]["change"]["id"], deleted["id"]);
    assert_eq!(
        client
            .fails(
                "memory.read",
                json!({"company_id": company_id, "path": "knowledge/billing.md"}),
            )
            .await,
        "not_found"
    );

    // Proposals: list, approve (commits and emits memory.changed), reject (removes without commit).
    let repo = server
        .server
        .engine()
        .memory(&zerohead_core::CompanyId::from(company_id.as_str()))
        .unwrap();
    let agent_author = zerohead_memory::Author {
        name: "Intern".into(),
        id: "agent:intern-1".into(),
    };
    let p_approve = repo
        .propose(
            "skills/testing.md",
            "# Testing\n\nAlways run cargo test.\n",
            &agent_author,
            "Add testing skill",
        )
        .unwrap();
    let p_reject = repo
        .propose(
            "skills/bad.md",
            "# Bad\n\nSkip tests.\n",
            &agent_author,
            "Bad advice",
        )
        .unwrap();

    let proposals = client
        .ok("memory.proposals", json!({"company_id": company_id}))
        .await["proposals"]
        .clone();
    assert_eq!(
        names(&proposals, "id"),
        [p_approve.id.as_str(), p_reject.id.as_str()]
    );

    let approved = client
        .ok(
            "memory.approve",
            json!({"company_id": company_id, "proposal_id": p_approve.id}),
        )
        .await["change"]
        .clone();
    assert_eq!(approved["author_id"], "agent:intern-1");
    let approve_event = client.event_named("memory.changed").await;
    assert_eq!(approve_event["data"]["change"]["id"], approved["id"]);
    let skill = client
        .ok(
            "memory.read",
            json!({"company_id": company_id, "path": "skills/testing.md"}),
        )
        .await["page"]
        .clone();
    assert!(skill["content"].as_str().unwrap().contains("cargo test"));

    client
        .ok(
            "memory.reject",
            json!({
                "company_id": company_id,
                "proposal_id": p_reject.id,
                "reason": "We never skip tests",
            }),
        )
        .await;
    assert_eq!(
        client
            .fails(
                "memory.read",
                json!({"company_id": company_id, "path": "skills/bad.md"}),
            )
            .await,
        "not_found"
    );
    let remaining = client
        .ok("memory.proposals", json!({"company_id": company_id}))
        .await["proposals"]
        .clone();
    assert_eq!(remaining, json!([]));

    // Error code mapping: bad path/input -> invalid, missing page/change/proposal -> not_found.
    assert_eq!(
        client
            .fails(
                "memory.list",
                json!({"company_id": company_id, "folder": "secrets"}),
            )
            .await,
        "invalid"
    );
    assert_eq!(
        client
            .fails(
                "memory.write",
                json!({"company_id": company_id, "path": "../escape.md", "content": "x"}),
            )
            .await,
        "invalid"
    );
    assert_eq!(
        client
            .fails(
                "memory.read",
                json!({"company_id": company_id, "path": "knowledge/missing.md"}),
            )
            .await,
        "not_found"
    );
    assert_eq!(
        client
            .fails(
                "memory.change_diff",
                json!({"company_id": company_id, "change_id": "deadbeef"}),
            )
            .await,
        "not_found"
    );
    assert_eq!(
        client
            .fails(
                "memory.approve",
                json!({"company_id": company_id, "proposal_id": "proposal-1-1"}),
            )
            .await,
        "not_found"
    );
    assert_eq!(
        client
            .fails(
                "memory.reject",
                json!({"company_id": company_id, "proposal_id": "../bad"}),
            )
            .await,
        "invalid"
    );
    assert_eq!(
        client
            .fails("memory.list", json!({"company_id": "../../nope"}))
            .await,
        "not_found"
    );

    // Paging with the repository's root (first) commit as `before` returns an empty page,
    // with no `next_before` and no error.
    let root_commit = String::from_utf8(
        std::process::Command::new("git")
            .args([
                "-C",
                memory_dir.to_str().unwrap(),
                "rev-list",
                "--max-parents=0",
                "HEAD",
            ])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_owned();
    let before_root = client
        .ok(
            "memory.changes",
            json!({"company_id": company_id, "limit": 10, "before": root_commit}),
        )
        .await;
    assert_eq!(before_root["changes"], json!([]));
    assert!(
        before_root.get("next_before").is_none(),
        "no next_before expected on empty root cursor page: {before_root}"
    );

    server.stop().await;
}

#[tokio::test]
async fn ws_memory_git_failure_redacts_paths_and_internal_detail() {
    let server = TestServer::start().await;
    let (mut client, company_id) = company(&server).await;

    let repo = server
        .server
        .engine()
        .memory(&zerohead_core::CompanyId::from(company_id.as_str()))
        .unwrap();
    let lock_file = repo.repo_path().join(".git/index.lock");
    std::fs::write(&lock_file, "locked").unwrap();

    let err = client
        .call(
            "memory.write",
            json!({
                "company_id": company_id,
                "path": "knowledge/blocked.md",
                "content": "# Blocked\nbody\n",
                "message": "try write during git failure",
            }),
        )
        .await
        .unwrap_err();
    let _ = std::fs::remove_file(&lock_file);

    assert_eq!(err.code, zerohead_core::ErrorCode::Internal);
    assert_eq!(err.message, "memory is unavailable right now");
    let data_dir = server.dir.path().to_string_lossy();
    assert!(
        !err.message.contains(data_dir.as_ref()),
        "/ws error leaked data dir path: {:?}",
        err
    );
    assert!(
        !err.message.contains("index.lock"),
        "/ws error leaked git internal detail: {:?}",
        err
    );

    server.stop().await;
}

#[tokio::test]
async fn ws_memory_methods_report_missing_git_clearly() {
    let server = TestServer::start().await;
    let (mut client, company_id) = company(&server).await;

    let missing_git = server.dir.path().join("definitely-missing-git");
    server.server.engine().set_memory_git_for_test(
        &zerohead_core::CompanyId::from(company_id.as_str()),
        &missing_git,
    );

    let list_err = client
        .call("memory.list", json!({"company_id": company_id}))
        .await
        .unwrap_err();
    assert_eq!(list_err.code, zerohead_core::ErrorCode::Internal);
    assert!(
        list_err.message.to_lowercase().contains("git is required"),
        "expected git-is-required message: {:?}",
        list_err
    );
    assert!(
        !list_err
            .message
            .contains(server.dir.path().to_string_lossy().as_ref()),
        "/ws missing-git error must not leak data dir path: {:?}",
        list_err
    );

    let write_err = client
        .call(
            "memory.write",
            json!({
                "company_id": company_id,
                "path": "knowledge/note.md",
                "content": "# Note\nbody",
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(write_err.code, zerohead_core::ErrorCode::Internal);
    assert!(
        write_err.message.to_lowercase().contains("git is required"),
        "expected git-is-required message: {:?}",
        write_err
    );

    server.stop().await;
}

#[tokio::test]
async fn ws_memory_revisions_metadata_path_filter_snippets_and_proposal_resolved_event() {
    let server = TestServer::start().await;
    let (mut client, company_id) = company(&server).await;

    // Connect a second client subscribed to the same company to verify cross-device events.
    let mut second = server.client().await;
    second
        .ok("events.subscribe", json!({"company_id": company_id}))
        .await;

    // 1. Revisions on write and delete over /ws.
    assert_eq!(
        client
            .fails(
                "memory.write",
                json!({
                    "company_id": company_id,
                    "path": "decisions/rev.md",
                    "content": "# Rev\nfirst\n",
                    "base_revision": "0000000000000000",
                }),
            )
            .await,
        "conflict"
    );

    let created = client
        .ok(
            "memory.write",
            json!({
                "company_id": company_id,
                "path": "decisions/rev.md",
                "content": "# Rev\nfirst\n",
                "message": "Create rev",
                "base_revision": "absent",
            }),
        )
        .await;
    let rev1 = created["revision"].as_str().unwrap().to_owned();
    assert!(!rev1.is_empty());
    let change1_id = created["change"]["id"].as_str().unwrap().to_owned();
    client.event_named("memory.changed").await;
    second.event_named("memory.changed").await;

    // "absent" on existing page is conflict and leaves page intact.
    assert_eq!(
        client
            .fails(
                "memory.write",
                json!({
                    "company_id": company_id,
                    "path": "decisions/rev.md",
                    "content": "# Rev\nduplicate\n",
                    "base_revision": "absent",
                }),
            )
            .await,
        "conflict"
    );

    let read1 = client
        .ok(
            "memory.read",
            json!({"company_id": company_id, "path": "decisions/rev.md"}),
        )
        .await["page"]
        .clone();
    assert_eq!(read1["revision"], rev1);
    assert_eq!(read1["changed_by"]["id"], "user");
    assert!(read1["changed_at"].is_i64());

    let listed1 = client
        .ok("memory.list", json!({"company_id": company_id}))
        .await["pages"]
        .clone();
    assert_eq!(listed1[0]["path"], "decisions/rev.md");
    assert_eq!(listed1[0]["changed_by"]["id"], "user");
    assert_eq!(listed1[0]["changed_at"], read1["changed_at"]);

    // Update with current revision succeeds and returns a new revision.
    let updated = client
        .ok(
            "memory.write",
            json!({
                "company_id": company_id,
                "path": "decisions/rev.md",
                "content": "# Rev\nsecond\n",
                "message": "Second rev",
                "base_revision": rev1,
            }),
        )
        .await;
    let rev2 = updated["revision"].as_str().unwrap().to_owned();
    assert_ne!(rev2, rev1);
    let change2_id = updated["change"]["id"].as_str().unwrap().to_owned();
    client.event_named("memory.changed").await;
    second.event_named("memory.changed").await;

    // Stale base_revision on write and delete both return conflict and change nothing.
    assert_eq!(
        client
            .fails(
                "memory.write",
                json!({
                    "company_id": company_id,
                    "path": "decisions/rev.md",
                    "content": "# Rev\nstale\n",
                    "base_revision": rev1,
                }),
            )
            .await,
        "conflict"
    );
    assert_eq!(
        client
            .fails(
                "memory.delete",
                json!({
                    "company_id": company_id,
                    "path": "decisions/rev.md",
                    "base_revision": rev1,
                }),
            )
            .await,
        "conflict"
    );
    let still_v2 = client
        .ok(
            "memory.read",
            json!({"company_id": company_id, "path": "decisions/rev.md"}),
        )
        .await["page"]
        .clone();
    assert_eq!(still_v2["revision"], rev2);

    // 2. Write another page with brackets and multi-word text to test structured snippets and path filter.
    let other_write = client
        .ok(
            "memory.write",
            json!({
                "company_id": company_id,
                "path": "knowledge/links.md",
                "content": "alpha [word](https://example.com) [[word]] nightly snapshots omega",
                "message": "Add links page",
            }),
        )
        .await;
    let _other_id = other_write["change"]["id"].as_str().unwrap().to_owned();
    client.event_named("memory.changed").await;
    second.event_named("memory.changed").await;

    let third_rev_write = client
        .ok(
            "memory.write",
            json!({
                "company_id": company_id,
                "path": "decisions/rev.md",
                "content": "# Rev\nthird\n",
                "message": "Third rev",
                "base_revision": rev2,
            }),
        )
        .await;
    let rev3 = third_rev_write["revision"].as_str().unwrap().to_owned();
    let change3_id = third_rev_write["change"]["id"].as_str().unwrap().to_owned();
    client.event_named("memory.changed").await;
    second.event_named("memory.changed").await;

    // 3. Page filter on memory.changes with paging across two pages and empty path.
    let fpage1 = client
        .ok(
            "memory.changes",
            json!({
                "company_id": company_id,
                "path": "decisions/rev.md",
                "limit": 2,
            }),
        )
        .await;
    assert_eq!(
        names(&fpage1["changes"], "id"),
        [change3_id.as_str(), change2_id.as_str()]
    );
    let next_before = fpage1["next_before"].as_str().unwrap().to_owned();
    let fpage2 = client
        .ok(
            "memory.changes",
            json!({
                "company_id": company_id,
                "path": "decisions/rev.md",
                "limit": 2,
                "before": next_before,
            }),
        )
        .await;
    assert_eq!(names(&fpage2["changes"], "id"), [change1_id.as_str()]);
    assert!(fpage2.get("next_before").is_none());

    let no_changes = client
        .ok(
            "memory.changes",
            json!({
                "company_id": company_id,
                "path": "knowledge/never-touched.md",
            }),
        )
        .await;
    assert_eq!(no_changes["changes"], json!([]));
    assert!(no_changes.get("next_before").is_none());

    // 4. Structured search snippets preserve brackets and mark matches accurately.
    let word_hits = client
        .ok(
            "memory.search",
            json!({"company_id": company_id, "query": "word"}),
        )
        .await["hits"]
        .clone();
    assert_eq!(word_hits.as_array().unwrap().len(), 1);
    let parts = word_hits[0]["snippet"].as_array().unwrap();
    let joined: String = parts.iter().map(|p| p["text"].as_str().unwrap()).collect();
    assert_eq!(
        joined,
        "alpha [word](https://example.com) [[word]] nightly snapshots omega"
    );
    let matched: Vec<&str> = parts
        .iter()
        .filter(|p| p["matched"] == true)
        .map(|p| p["text"].as_str().unwrap())
        .collect();
    assert_eq!(matched, vec!["word", "word"]);

    // 5. Proposal resolved event reaches second client on both approve and reject.
    let repo = server
        .server
        .engine()
        .memory(&zerohead_core::CompanyId::from(company_id.as_str()))
        .unwrap();
    let agent_author = zerohead_memory::Author {
        name: "Intern".into(),
        id: "agent:intern-1".into(),
    };
    let p_approve = repo
        .propose(
            "skills/approved.md",
            "# Approved\nbody\n",
            &agent_author,
            "Propose approved",
        )
        .unwrap();
    let p_reject = repo
        .propose(
            "skills/rejected.md",
            "# Rejected\nbody\n",
            &agent_author,
            "Propose rejected",
        )
        .unwrap();

    client
        .ok(
            "memory.approve",
            json!({"company_id": company_id, "proposal_id": p_approve.id}),
        )
        .await;
    let ev_approve = second.event_named("memory.proposal_resolved").await;
    assert_eq!(ev_approve["data"]["proposal_id"], p_approve.id);
    assert_eq!(ev_approve["data"]["resolution"], "approved");

    // Approved page carries proposer's last-changed metadata.
    let approved_page = client
        .ok(
            "memory.read",
            json!({"company_id": company_id, "path": "skills/approved.md"}),
        )
        .await["page"]
        .clone();
    assert_eq!(approved_page["changed_by"]["id"], "agent:intern-1");
    assert_eq!(approved_page["changed_by"]["name"], "Intern");

    client
        .ok(
            "memory.reject",
            json!({"company_id": company_id, "proposal_id": p_reject.id, "reason": "nope"}),
        )
        .await;
    let ev_reject = second.event_named("memory.proposal_resolved").await;
    assert_eq!(ev_reject["data"]["proposal_id"], p_reject.id);
    assert_eq!(ev_reject["data"]["resolution"], "rejected");

    // Delete with current revision succeeds.
    client
        .ok(
            "memory.delete",
            json!({
                "company_id": company_id,
                "path": "decisions/rev.md",
                "base_revision": rev3,
            }),
        )
        .await;
    assert_eq!(
        client
            .fails(
                "memory.read",
                json!({"company_id": company_id, "path": "decisions/rev.md"}),
            )
            .await,
        "not_found"
    );

    server.stop().await;
}

fn agent_author() -> zerohead_memory::Author {
    zerohead_memory::Author {
        name: "Intern".into(),
        id: "agent:intern-1".into(),
    }
}

#[tokio::test]
async fn memory_actions_that_happened_are_not_reported_failed_when_the_activity_log_breaks() {
    let server = TestServer::start().await;
    let (mut client, company_id) = company(&server).await;
    let id = zerohead_core::CompanyId::from(company_id.as_str());
    let repo = server.server.engine().memory(&id).unwrap();

    // Only the activity log breaks: its table is gone from under the open connection.
    rusqlite::Connection::open(
        server
            .server
            .store()
            .company_dir(&id)
            .join("company.sqlite"),
    )
    .unwrap()
    .execute_batch("DROP TABLE activity")
    .unwrap();

    // write
    let written = client
        .ok(
            "memory.write",
            json!({"company_id": company_id, "path": "knowledge/a.md", "content": "# A\n1"}),
        )
        .await;
    client.event_named("memory.changed").await;
    let write_change = written["change"]["id"].as_str().unwrap().to_owned();
    assert_eq!(repo.read("knowledge/a.md").unwrap().content, "# A\n1");

    // undo
    client
        .ok(
            "memory.undo",
            json!({"company_id": company_id, "change_id": write_change}),
        )
        .await;
    client.event_named("memory.changed").await;
    assert!(repo.read("knowledge/a.md").is_err());

    // delete
    repo.write("knowledge/b.md", "# B", &agent_author(), "b")
        .unwrap();
    client
        .ok(
            "memory.delete",
            json!({"company_id": company_id, "path": "knowledge/b.md"}),
        )
        .await;
    client.event_named("memory.changed").await;
    assert!(repo.read("knowledge/b.md").is_err());

    // approve and reject
    let approve = repo
        .propose("skills/p.md", "# P", &agent_author(), "p")
        .unwrap();
    let reject = repo
        .propose("skills/r.md", "# R", &agent_author(), "r")
        .unwrap();
    client
        .ok(
            "memory.approve",
            json!({"company_id": company_id, "proposal_id": approve.id}),
        )
        .await;
    assert_eq!(
        client.event_named("memory.proposal_resolved").await["data"]["resolution"],
        "approved"
    );
    client
        .ok(
            "memory.reject",
            json!({"company_id": company_id, "proposal_id": reject.id}),
        )
        .await;
    assert_eq!(
        client.event_named("memory.proposal_resolved").await["data"]["resolution"],
        "rejected"
    );
    assert_eq!(repo.read("skills/p.md").unwrap().content, "# P");
    assert!(repo.proposals().unwrap().is_empty());

    server.stop().await;
}

#[tokio::test]
async fn proposal_resolved_is_not_delivered_to_a_client_of_another_company() {
    let server = TestServer::start().await;
    let (mut client, company_id) = company(&server).await;
    let mut other = server.client().await;
    let other_company = other.ok("companies.create", json!({"name": "Other"})).await;
    let other_id = other_company["company"]["id"].as_str().unwrap().to_owned();
    other
        .ok("events.subscribe", json!({"company_id": other_id}))
        .await;
    other.event_named("company.created").await;
    let mut same = server.client().await;
    same.ok("events.subscribe", json!({"company_id": company_id}))
        .await;

    let repo = server
        .server
        .engine()
        .memory(&zerohead_core::CompanyId::from(company_id.as_str()))
        .unwrap();
    let approve = repo
        .propose("skills/a.md", "# A", &agent_author(), "a")
        .unwrap();
    let reject = repo
        .propose("skills/b.md", "# B", &agent_author(), "b")
        .unwrap();
    client
        .ok(
            "memory.approve",
            json!({"company_id": company_id, "proposal_id": approve.id}),
        )
        .await;
    client
        .ok(
            "memory.reject",
            json!({"company_id": company_id, "proposal_id": reject.id}),
        )
        .await;

    // The same company's second client sees both; the other company's client sees nothing.
    same.event_named("memory.proposal_resolved").await;
    same.event_named("memory.proposal_resolved").await;
    assert!(other.no_event_within(Duration::from_millis(500)).await);

    server.stop().await;
}

#[tokio::test]
async fn approving_a_stale_proposal_over_ws_is_a_conflict_and_the_proposal_stays() {
    let server = TestServer::start().await;
    let (mut client, company_id) = company(&server).await;
    let repo = server
        .server
        .engine()
        .memory(&zerohead_core::CompanyId::from(company_id.as_str()))
        .unwrap();
    client
        .ok(
            "memory.write",
            json!({"company_id": company_id, "path": "knowledge/s.md", "content": "# S\nv1"}),
        )
        .await;
    let stale = repo
        .propose("knowledge/s.md", "# S\nagent", &agent_author(), "agent")
        .unwrap();
    client
        .ok(
            "memory.write",
            json!({"company_id": company_id, "path": "knowledge/s.md", "content": "# S\nowner"}),
        )
        .await;
    assert_eq!(
        client
            .fails(
                "memory.approve",
                json!({"company_id": company_id, "proposal_id": stale.id}),
            )
            .await,
        "conflict"
    );
    assert_eq!(repo.read("knowledge/s.md").unwrap().content, "# S\nowner");
    let listed = client
        .ok("memory.proposals", json!({"company_id": company_id}))
        .await["proposals"]
        .clone();
    assert_eq!(names(&listed, "id"), [stale.id.as_str()]);

    server.stop().await;
}

#[tokio::test]
async fn fs_picker_lists_and_creates_directories_over_ws() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir(root.join("alpha")).unwrap();

    let listed = client
        .ok(
            "fs.list_dirs",
            json!({"path": root.to_string_lossy(), "show_hidden": false}),
        )
        .await;
    assert_eq!(listed["entries"].as_array().unwrap().len(), 1);
    assert_eq!(listed["entries"][0]["name"], "alpha");

    let created = client
        .ok(
            "fs.create_dir",
            json!({"parent": root.to_string_lossy(), "name": "beta"}),
        )
        .await;
    assert_eq!(created["entry"]["name"], "beta");
    assert!(root.join("beta").is_dir());

    server.stop().await;
}
