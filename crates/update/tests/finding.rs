//! `plan/10` §8, "Finding": later, equal and older versions, an odd `latest/`, no server.
mod common;
use common::*;
use zerohead_update::{Outcome, Updater};

fn setup(published: &str) -> (Bucket, Server) {
    let bucket = Bucket::new();
    bucket.publish(Release::good(published));
    let server = Server::start(bucket.dir.path());
    (bucket, server)
}

#[test]
fn a_later_version_signed_by_zerohead_is_available() {
    let (bucket, server) = setup("0.2.0");
    let outcome = server.updater("0.1.4", &[bucket.key.public]).check();
    let Outcome::Available(release) = outcome else {
        panic!("expected available, got {outcome:?}");
    };
    assert_eq!(release.version().to_string(), "0.2.0");
    assert_eq!(release.file(), "zerohead-0.2.0-linux-x86_64.tar.gz");
    assert_eq!(
        server.requests(),
        [
            "latest/linux-x86_64".to_owned(),
            "releases/0.2.0/zerohead-0.2.0-linux-x86_64.tar.gz.signed".to_owned(),
            "releases/0.2.0/notes.json.signed".to_owned(),
        ]
    );
    assert_eq!(
        outcome_words(&server, &bucket, "0.1.4"),
        "0.2.0 is available."
    );
}

fn outcome_words(server: &Server, bucket: &Bucket, running: &str) -> String {
    server
        .updater(running, &[bucket.key.public])
        .check()
        .to_string()
}

#[test]
fn the_same_version_is_up_to_date_and_asks_for_no_statement() {
    let (bucket, server) = setup("0.1.4");
    let outcome = server.updater("0.1.4", &[bucket.key.public]).check();
    assert_eq!(outcome, Outcome::UpToDate);
    assert_eq!(outcome.to_string(), "Up to date.");
    assert_eq!(server.requests(), ["latest/linux-x86_64"]);
}

#[test]
fn an_older_version_is_up_to_date_the_updater_never_moves_back() {
    let (bucket, server) = setup("0.1.3");
    assert_eq!(
        server.updater("0.1.4", &[bucket.key.public]).check(),
        Outcome::UpToDate
    );
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn versions_compare_as_numbers_not_text() {
    let (bucket, server) = setup("0.10.0");
    assert!(matches!(
        server.updater("0.9.0", &[bucket.key.public]).check(),
        Outcome::Available(_)
    ));
    let (bucket, server) = setup("0.9.0");
    assert_eq!(
        server.updater("0.10.0", &[bucket.key.public]).check(),
        Outcome::UpToDate
    );
}

#[test]
fn an_odd_latest_is_could_not_read_and_nothing_else() {
    let sha = "a".repeat(64);
    let file = file_name("0.2.0");
    let odd = [
        "".to_owned(),
        "not a list of releases".to_owned(),
        format!("version=0.2.0\nfile={file}\n"),
        format!("version=0.2\nfile=zerohead-0.2-{PLATFORM}.tar.gz\nsha256={sha}\n"),
        format!(
            "version=0.2.0-beta.1\nfile=zerohead-0.2.0-beta.1-{PLATFORM}.tar.gz\nsha256={sha}\n"
        ),
        format!("version=v0.2.0\nfile={file}\nsha256={sha}\n"),
        format!("version=0.2.0\nfile=zerohead-0.2.1-{PLATFORM}.tar.gz\nsha256={sha}\n"),
        format!("version=0.2.0\nfile=../{file}\nsha256={sha}\n"),
        format!("version=0.2.0\nfile={file}\nsha256=short\n"),
        format!("version=0.2.0\nfile={file}\nsha256={sha}\nextra=1\n"),
        format!("version=0.2.0\nversion=0.3.0\nfile={file}\nsha256={sha}\n"),
        "\u{0}\u{1}\u{2}".to_owned(),
    ];
    for body in odd {
        let (bucket, server) = setup("0.2.0");
        std::fs::write(bucket.path("latest/linux-x86_64"), &body).unwrap();
        let outcome = server.updater("0.1.4", &[bucket.key.public]).check();
        assert_eq!(outcome, Outcome::CouldNotRead, "for {body:?}");
        assert_eq!(outcome.to_string(), "Could not read the list of releases.");
        assert!(outcome.skip_version().is_none());
        assert_eq!(
            server.requests().len(),
            1,
            "no statement is asked for after an odd answer"
        );
    }
}

#[test]
fn no_server_is_could_not_reach() {
    // A port nothing listens on: bind, note it, close.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let updater = Updater::for_test(
        "0.1.4",
        &format!("http://127.0.0.1:{port}/download"),
        &[Key::new().public],
    );
    let outcome = updater.check();
    assert_eq!(
        outcome,
        Outcome::CouldNotReach {
            host: "127.0.0.1".to_owned()
        }
    );
    assert_eq!(outcome.to_string(), "Could not reach 127.0.0.1.");
    assert!(outcome.skip_version().is_none());
}

#[test]
fn a_500_a_missing_list_a_slow_answer_and_a_huge_body_are_could_not_reach() {
    for kind in ["500", "404", "slow", "huge"] {
        let (bucket, server) = setup("0.2.0");
        let latest = "latest/linux-x86_64";
        match kind {
            "500" => server.behave(latest, Behaviour::Status(500)),
            "404" => std::fs::remove_file(bucket.path(latest)).unwrap(),
            "slow" => server.behave(latest, Behaviour::Slow(std::time::Duration::from_secs(3))),
            _ => std::fs::write(bucket.path(latest), vec![b'x'; 10_000]).unwrap(),
        }
        let updater = server
            .updater("0.1.4", &[bucket.key.public])
            .with_tuning(server.quick());
        assert!(
            matches!(updater.check(), Outcome::CouldNotReach { .. }),
            "for {kind}"
        );
    }
}

#[test]
fn a_redirect_is_not_followed() {
    let (bucket, server) = setup("0.2.0");
    server.behave("latest/linux-x86_64", Behaviour::Status(302));
    assert!(matches!(
        server.updater("0.1.4", &[bucket.key.public]).check(),
        Outcome::CouldNotReach { .. }
    ));
}

#[test]
fn a_running_version_that_is_not_a_version_is_refused_up_front() {
    assert!(zerohead_update::Updater::new("nonsense").is_err());
}
