//! `zerohead connect` and `zerohead disconnect`, run as the real binary against the link crate's
//! stand-in Connect service on loopback.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use zerohead_link::testing::FakeService;

struct Run {
    ok: bool,
    stdout: String,
    stderr: String,
}

async fn zerohead(home: &Path, args: &[&str]) -> Run {
    // A port nothing listens on, so `status` sees no running server.
    let port = {
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        probe.local_addr().unwrap().port()
    };
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_zerohead"))
        .arg("--home")
        .arg(home)
        .arg("--port")
        .arg(port.to_string())
        .args(args)
        .env("ZEROHEAD_COMPUTER_NAME", "test computer")
        .kill_on_drop(true)
        .output()
        .await
        .unwrap();
    Run {
        ok: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

fn linked(home: &Path) -> bool {
    zerohead_server::connect_link::path(home).is_file()
}

#[tokio::test]
async fn an_address_that_is_not_https_is_refused_before_anything_is_contacted() {
    let dir = tempfile::tempdir().unwrap();
    for url in [
        "http://connect.example",
        "http://192.168.1.5:8787",
        "ftp://connect.example",
        "https://connect.example/base",
    ] {
        let run = zerohead(dir.path(), &["connect", "--url", url]).await;
        assert!(!run.ok, "{url}: {}", run.stdout);
        assert!(
            run.stderr.contains("service address"),
            "{url}: {}",
            run.stderr
        );
    }
    assert!(!linked(dir.path()));
}

#[tokio::test]
async fn without_an_address_it_links_to_zerohead_connect() {
    // Only the help is read: no test contacts the real service.
    let dir = tempfile::tempdir().unwrap();
    let run = zerohead(dir.path(), &["connect", "--help"]).await;
    assert!(run.ok, "{}", run.stderr);
    assert!(
        run.stdout
            .contains("[default: https://connect.zerohead.app]"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains("ZEROHEAD_CONNECT_URL"),
        "{}",
        run.stdout
    );
}

#[tokio::test]
async fn the_address_can_come_from_zerohead_connect_url() {
    let service = FakeService::start().await;
    let dir = tempfile::tempdir().unwrap();
    let url = service.url.as_str().trim_end_matches('/').to_owned();
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_zerohead"))
        .arg("--home")
        .arg(dir.path())
        .arg("connect")
        .env("ZEROHEAD_CONNECT_URL", &url)
        .env("ZEROHEAD_COMPUTER_NAME", "test computer")
        .kill_on_drop(true)
        .output()
        .await
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(stdout.contains(&format!("{url}/device")), "{stdout}");
    assert!(linked(dir.path()));
}

#[tokio::test]
async fn link_status_relink_and_disconnect_with_the_service_reachable() {
    let service = FakeService::start().await;
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let url = service.url.as_str().trim_end_matches('/').to_owned();

    let run = zerohead(home, &["connect", "--url", &url]).await;
    assert!(run.ok, "{}{}", run.stdout, run.stderr);
    assert!(
        run.stdout.contains(&format!("{url}/device")),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("ABCD1234"), "{}", run.stdout);
    assert!(run.stdout.contains(service.email()), "{}", run.stdout);
    assert!(linked(home));
    assert_eq!(
        service.sign_outs(),
        1,
        "the account session is signed out after linking"
    );
    let first = service.computer_id().expect("the computer was registered");
    let stored = std::fs::read_to_string(zerohead_server::connect_link::path(home)).unwrap();
    assert!(
        !run.stdout.contains("zhc_") && stored.contains("zhc_"),
        "the credential is stored and never printed"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(zerohead_server::connect_link::path(home))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    // Again, without --relink: nothing changes and nothing is contacted.
    let requests = service.requests();
    let run = zerohead(home, &["connect", "--url", &url]).await;
    assert!(run.ok);
    assert!(run.stdout.contains("Already linked"), "{}", run.stdout);
    assert_eq!(service.requests(), requests);
    assert_eq!(service.computer_id().as_deref(), Some(first.as_str()));

    let run = zerohead(home, &["connect", "status"]).await;
    assert!(run.ok, "{}", run.stderr);
    assert!(
        run.stdout
            .contains(&format!("linked to {}", service.email())),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains(&first), "{}", run.stdout);
    assert!(run.stdout.contains("Server: not running"), "{}", run.stdout);

    // Relink: the old registration is removed at the service (freeing the plan's one slot) and a
    // new one takes its place.
    let run = zerohead(home, &["connect", "--relink", "--url", &url]).await;
    assert!(run.ok, "{}{}", run.stdout, run.stderr);
    assert_eq!(service.unlink_requests(), 1);
    let second = service.computer_id().unwrap();
    assert_ne!(second, first);

    // A refusal from the CLI is recorded for the server, and lifted again.
    let run = zerohead(home, &["connect", "refuse", "device-1"]).await;
    assert!(run.ok, "{}", run.stderr);
    let run = zerohead(home, &["connect", "status"]).await;
    assert!(run.stdout.contains("device-1"), "{}", run.stdout);
    assert!(run.stdout.contains("(refused)"), "{}", run.stdout);
    assert!(zerohead(home, &["connect", "allow", "device-1"]).await.ok);
    assert!(!zerohead(home, &["connect", "allow", "never-seen"]).await.ok);

    let run = zerohead(home, &["disconnect"]).await;
    assert!(run.ok, "{}", run.stderr);
    assert!(
        run.stdout.contains("removed this computer"),
        "{}",
        run.stdout
    );
    assert!(!linked(home));
    assert!(service.computer_id().is_none());
    let run = zerohead(home, &["connect", "status"]).await;
    assert!(run.stdout.contains("Connect: not linked"), "{}", run.stdout);
    let run = zerohead(home, &["disconnect"]).await;
    assert!(run.ok);
    assert!(run.stdout.contains("not linked"), "{}", run.stdout);
}

#[tokio::test]
async fn disconnect_unlinks_locally_when_the_service_cannot_be_reached() {
    let service = FakeService::start().await;
    let dir = tempfile::tempdir().unwrap();
    let url = service.url.as_str().trim_end_matches('/').to_owned();
    assert!(zerohead(dir.path(), &["connect", "--url", &url]).await.ok);
    service.set_down(true);
    let run = zerohead(dir.path(), &["disconnect"]).await;
    assert!(run.ok, "{}", run.stderr);
    assert!(
        run.stdout.contains("unlinked here anyway"),
        "{}",
        run.stdout
    );
    assert!(!linked(dir.path()));

    // The service never heard of it, so the computer is still registered there and the plan's
    // one slot is taken: linking again is refused until the owner removes it in the account.
    service.set_down(false);
    let refused = zerohead(dir.path(), &["connect", "--url", &url]).await;
    assert!(!refused.ok);
    assert!(
        refused.stderr.contains("plan allows no more computers"),
        "{}",
        refused.stderr
    );
    assert!(!linked(dir.path()));
    service.unlink();

    // And with nothing listening at all.
    assert!(zerohead(dir.path(), &["connect", "--url", &url]).await.ok);
    drop(service);
    let run = zerohead(dir.path(), &["disconnect"]).await;
    assert!(run.ok, "{}", run.stderr);
    assert!(run.stdout.contains("anyway"), "{}", run.stdout);
    assert!(!linked(dir.path()));
}

#[tokio::test]
async fn a_sign_in_that_is_never_approved_links_nothing() {
    let service = FakeService::start().await;
    service.set_approve(false);
    let dir = tempfile::tempdir().unwrap();
    let url = service.url.as_str().trim_end_matches('/').to_owned();
    let run = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        zerohead(dir.path(), &["connect", "--url", &url]),
    )
    .await;
    assert!(run.is_err(), "it waits for the approval");
    assert!(!linked(dir.path()));
    assert!(service.computer_id().is_none());
}

#[tokio::test]
async fn a_relink_that_cannot_register_again_says_the_computer_is_now_unlinked() {
    let service = FakeService::start().await;
    let dir = tempfile::tempdir().unwrap();
    let url = service.url.as_str().trim_end_matches('/').to_owned();
    assert!(zerohead(dir.path(), &["connect", "--url", &url]).await.ok);
    service.set_fail_register(true);
    let run = zerohead(dir.path(), &["connect", "--relink", "--url", &url]).await;
    assert!(!run.ok);
    assert!(run.stderr.contains("now unlinked"), "{}", run.stderr);
    assert!(
        run.stderr
            .contains(&format!("zerohead connect --url {url}")),
        "{}",
        run.stderr
    );
    assert!(
        !linked(dir.path()),
        "the dead link is not left looking usable"
    );
    assert!(service.computer_id().is_none());
    assert_eq!(
        service.sign_outs(),
        2,
        "the session is signed out on failure too"
    );

    // As the message says, linking again works.
    service.set_fail_register(false);
    assert!(zerohead(dir.path(), &["connect", "--url", &url]).await.ok);
}

#[tokio::test]
async fn the_sign_in_keeps_waiting_through_a_service_that_does_not_answer_for_a_while() {
    let service = Arc::new(FakeService::start().await);
    service.set_approve(false);
    let dir = tempfile::tempdir().unwrap();
    let url = service.url.as_str().trim_end_matches('/').to_owned();
    let home = dir.path().to_path_buf();
    let linking = tokio::spawn(async move { zerohead(&home, &["connect", "--url", &url]).await });
    // The CLI has its code and polls; the service then fails for a few polls.
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    service.set_down(true);
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    service.set_down(false);
    service.set_approve(true);
    let run = tokio::time::timeout(Duration::from_secs(20), linking)
        .await
        .unwrap()
        .unwrap();
    assert!(run.ok, "{}{}", run.stdout, run.stderr);
    assert!(linked(dir.path()));
}
