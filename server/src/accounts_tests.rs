use super::*;
use crate::testdb::{TestDb, TestServer};

const PASSWORD: &str = "a good password";

fn token(answer: &Value) -> String {
    answer["token"].as_str().unwrap_or_else(|| panic!("no token in {answer}")).to_string()
}

fn error(answer: &(u16, Value)) -> (u16, String) {
    (answer.0, answer.1["error"].as_str().unwrap_or("").to_string())
}

impl TestServer {
    async fn post(&self, token: Option<&str>, path: &str, body: Value) -> (u16, Value) {
        self.json(token, "POST", path, body).await
    }

    async fn ok(&self, token: Option<&str>, method: &str, path: &str, body: Value) -> Value {
        let (status, v) = self.json(token, method, path, body).await;
        assert_eq!(status, 200, "{method} {path}: {v}");
        v
    }

    async fn setup(&self) -> String {
        let body = json!({ "setup_token": "setup-token", "email": " Admin@Example.com ", "name": "Ada", "password": PASSWORD });
        token(&self.ok(None, "POST", "/api/setup", body).await)
    }

    /// Invites a user, who accepts. Returns the id and a session.
    async fn member(&self, admin: &str, email: &str) -> (String, String) {
        let link = self.ok(Some(admin), "POST", "/api/admin/invites", json!({})).await;
        let body = json!({ "token": link["token"], "email": email, "name": "M", "password": PASSWORD });
        let answer = self.ok(None, "POST", "/api/auth/accept-invite", body).await;
        (answer["user"]["id"].as_str().unwrap().to_string(), token(&answer))
    }

    async fn signs_in(&self, email: &str, password: &str) -> u16 {
        self.post(None, "/api/auth/sign-in", json!({ "email": email, "password": password })).await.0
    }

    async fn works(&self, token: &str) -> bool {
        let status = self.json(Some(token), "GET", "/api/me", json!(null)).await.0;
        assert!(status == 200 || status == 401, "{status}");
        status == 200
    }
}

/// The last step of the migration test in db.rs: the first account gets the library that was there before.
pub async fn setup_claims_the_library(db: TestDb) {
    let owner: String = sqlx::query_scalar("SELECT id FROM users").fetch_one(&db.pool).await.unwrap();
    let s = TestServer::new(db);
    let admin = s.setup().await;
    let me = s.ok(Some(&admin), "GET", "/api/me", json!(null)).await;
    assert_eq!((me["id"].as_str().unwrap(), me["role"].as_str().unwrap()), (owner.as_str(), "admin"));
    let docs = s.ok(Some(&admin), "GET", "/api/documents", json!(null)).await;
    assert_eq!(docs.as_array().unwrap().len(), 2);
    assert_eq!(s.ok(Some(&admin), "GET", "/api/documents/a/highlights", json!(null)).await[0]["id"], "h");
    assert_eq!(s.ok(Some(&admin), "GET", "/api/feeds", json!(null)).await[0]["id"], "f");
    assert_eq!(s.ok(Some(&admin), "GET", "/api/views", json!(null)).await[0]["name"], "Mine");
    assert_eq!(s.ok(Some(&admin), "GET", "/api/settings", json!(null)).await, json!({ "font": "mono" }));
    assert_eq!(s.ok(Some(&admin), "GET", "/api/imports", json!(null)).await[0]["processing"], 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_works_once() {
    let db = TestDb::new().await;
    db::prepare(&db.pool).await.unwrap();
    let s = TestServer::new(db);
    let status = s.ok(None, "GET", "/api/status", json!(null)).await;
    assert_eq!((&status["setup_required"], &status["registration_open"]), (&json!(true), &json!(false)));
    let body = |t: &str| json!({ "setup_token": t, "email": "a@example.com", "name": "A", "password": PASSWORD });
    for wrong in ["", "setup-toke", "setup-token-", "SETUP-TOKEN"] {
        assert_eq!(error(&s.post(None, "/api/setup", body(wrong)).await), (400, "The setup token is not correct.".into()));
    }
    for (field, value) in [("email", "nobody"), ("email", "a b@example.com"), ("name", " "), ("password", "too short")] {
        let mut b = body("setup-token");
        b[field] = json!(value);
        assert_eq!(s.post(None, "/api/setup", b).await.0, 400, "{field}");
    }
    // Nobody can sign in or register before the setup.
    assert_eq!(s.signs_in("", "").await, 401);
    assert_eq!(s.post(None, "/api/auth/register", json!({ "email": "a@example.com", "name": "A", "password": PASSWORD })).await.0, 400);
    assert_eq!(s.db.count("SELECT count(*) FROM users WHERE email IS NOT NULL").await, 0);
    // Two at the same time: one wins.
    let (one, two) = tokio::join!(s.post(None, "/api/setup", body("setup-token")), s.post(None, "/api/setup", body("setup-token")));
    assert_eq!([one.0, two.0].iter().filter(|c| **c == 200).count(), 1);
    assert_eq!(s.db.count("SELECT count(*) FROM users").await, 1);
    assert_eq!(s.db.count("SELECT count(*) FROM users WHERE role = 'admin' AND email = 'a@example.com'").await, 1);
    // The setup token does nothing now, not even as a session.
    assert_eq!(error(&s.post(None, "/api/setup", body("setup-token")).await), (400, "This server is set up already. Sign in.".into()));
    assert!(!s.works("setup-token").await);
    assert_eq!(s.ok(None, "GET", "/api/status", json!(null)).await["setup_required"], false);
    // What is stored is not what was sent.
    let hash: String = sqlx::query_scalar("SELECT password_hash FROM users").fetch_one(&s.db.pool).await.unwrap();
    assert!(hash.starts_with("$argon2id$"));
    let good = if one.0 == 200 { one } else { two };
    let stored: Vec<u8> = sqlx::query_scalar("SELECT token_hash FROM sessions").fetch_one(&s.db.pool).await.unwrap();
    assert_eq!(stored, auth::hash_token(&token(&good.1)));
}

#[tokio::test]
async fn setup_attempts_are_limited() {
    let s = TestServer::new(TestDb::new().await);
    let body = |t: &str| json!({ "setup_token": t, "email": "a@example.com", "name": "A", "password": PASSWORD });
    for _ in 0..auth::SETUP.max {
        assert_eq!(s.post(None, "/api/setup", body("guess")).await.0, 400);
    }
    assert_eq!(s.post(None, "/api/setup", body("setup-token")).await.0, 429);
}

#[tokio::test]
async fn sign_in_says_nothing_about_who_has_an_account() {
    let s = TestServer::new(TestDb::new().await);
    s.setup().await;
    assert_eq!(s.signs_in("admin@example.com", PASSWORD).await, 200);
    assert_eq!(s.signs_in("  ADMIN@example.COM ", PASSWORD).await, 200);
    let wrong = s.post(None, "/api/auth/sign-in", json!({ "email": "admin@example.com", "password": "not the password" })).await;
    let nobody = s.post(None, "/api/auth/sign-in", json!({ "email": "nobody@example.com", "password": "not the password" })).await;
    assert_eq!(wrong, nobody);
    assert_eq!(error(&wrong), (401, "The email address or the password is not correct.".into()));
    // The limit answers in the same way too.
    let mut answers = vec![];
    for email in ["admin@example.com", "other@example.com"] {
        let mut codes = vec![];
        for _ in 0..12 {
            codes.push(s.signs_in(email, "not the password").await);
        }
        answers.push(codes);
    }
    assert_eq!(answers[1].iter().filter(|c| **c == 401).count(), auth::SIGN_IN_ACCOUNT.max as usize);
    assert_eq!(answers[1].last(), Some(&429));
    assert_eq!(answers[0].last(), Some(&429));
    // The right password does not help now.
    assert_eq!(s.signs_in("admin@example.com", PASSWORD).await, 429);
}

#[tokio::test]
async fn sign_ins_from_one_address_are_limited() {
    let s = TestServer::new(TestDb::new().await);
    s.setup().await;
    for i in 0..auth::SIGN_IN_CLIENT.max {
        assert_eq!(s.signs_in(&format!("{i}@example.com"), "x").await, 401);
    }
    assert_eq!(s.signs_in("new@example.com", "x").await, 429);
}

#[tokio::test]
async fn good_sign_ins_do_not_count() {
    let s = TestServer::new(TestDb::new().await);
    s.setup().await;
    for _ in 0..(auth::SIGN_IN_ACCOUNT.max + 2) {
        assert_eq!(s.signs_in("admin@example.com", PASSWORD).await, 200);
    }
}

#[tokio::test]
async fn sessions_end() {
    let s = TestServer::new(TestDb::new().await);
    let first = s.setup().await;
    let body = json!({ "email": "admin@example.com", "password": PASSWORD, "device": "Safari\u{0} on macOS" });
    let second = token(&s.ok(None, "POST", "/api/auth/sign-in", body.clone()).await);
    let third = token(&s.ok(None, "POST", "/api/auth/sign-in", body.clone()).await);
    let list = s.ok(Some(&second), "GET", "/api/me/sessions", json!(null)).await;
    assert_eq!(list.as_array().unwrap().len(), 3);
    assert!(!list.to_string().contains(&first[..20]));
    let current: Vec<&Value> = list.as_array().unwrap().iter().filter(|x| x["current"] == true).collect();
    assert_eq!((current.len(), &current[0]["device"]), (1, &json!("Safari on macOS")));

    // Sign out ends the own session only.
    s.ok(Some(&third), "POST", "/api/auth/sign-out", json!({})).await;
    assert!(!s.works(&third).await && s.works(&second).await && s.works(&first).await);
    // Another one by its id.
    let other = list.as_array().unwrap().iter().find(|x| x["device"] == "Unknown device").unwrap()["id"].as_str().unwrap();
    s.ok(Some(&second), "DELETE", &format!("/api/me/sessions/{other}"), json!(null)).await;
    assert!(!s.works(&first).await && s.works(&second).await);
    assert_eq!(s.json(Some(&second), "DELETE", &format!("/api/me/sessions/{other}"), json!(null)).await.0, 404);
    // All others.
    let fourth = token(&s.ok(None, "POST", "/api/auth/sign-in", body.clone()).await);
    assert_eq!(s.ok(Some(&fourth), "POST", "/api/me/sessions/end-others", json!({})).await["ended"], 1);
    assert!(!s.works(&second).await && s.works(&fourth).await);

    // Use moves the end of a session. A session that is not used ends.
    s.db.run("UPDATE sessions SET last_used_at = now() - interval '80 days', expires_at = now() + interval '10 days'").await;
    assert!(s.works(&fourth).await);
    assert_eq!(
        s.db.count(
            "SELECT count(*) FROM sessions WHERE expires_at > now() + interval '89 days' AND last_used_at > now() - interval '1 minute'"
        )
        .await,
        1
    );
    s.db.run("UPDATE sessions SET expires_at = now() - interval '1 second'").await;
    assert!(!s.works(&fourth).await);
    auth::prune(&mut s.db.pool.acquire().await.unwrap()).await.unwrap();
    assert_eq!(s.db.count("SELECT count(*) FROM sessions").await, 0);
}

#[tokio::test]
async fn a_new_password_ends_the_other_sessions() {
    let s = TestServer::new(TestDb::new().await);
    let first = s.setup().await;
    let second = token(&s.ok(None, "POST", "/api/auth/sign-in", json!({ "email": "admin@example.com", "password": PASSWORD })).await);
    let change = |current: &str, new: &str| json!({ "current_password": current, "new_password": new });
    // A wrong current password is not a lost session.
    assert_eq!(
        error(&s.post(Some(&second), "/api/me/password", change("wrong wrong", "another password")).await),
        (400, "The current password is not correct.".into())
    );
    assert_eq!(s.post(Some(&second), "/api/me/password", change(PASSWORD, "short")).await.0, 400);
    assert!(s.works(&first).await);
    s.ok(Some(&second), "POST", "/api/admin/invites", json!({})).await;
    s.ok(Some(&second), "POST", "/api/me/password", change(PASSWORD, "another password")).await;
    assert!(s.works(&second).await && !s.works(&first).await);
    assert_eq!(s.signs_in("admin@example.com", PASSWORD).await, 401);
    assert_eq!(s.signs_in("admin@example.com", "another password").await, 200);
    // Invitations to others are still good.
    assert_eq!(s.ok(Some(&second), "GET", "/api/admin/invites", json!(null)).await.as_array().unwrap().len(), 1);
    // Guesses are limited here too.
    for _ in 0..auth::OWN_PASSWORD.max {
        s.post(Some(&second), "/api/me/password", change("wrong wrong", "another password")).await;
    }
    assert_eq!(s.post(Some(&second), "/api/me/password", change("another password", "a third password")).await.0, 429);
    let me = s.ok(Some(&second), "PATCH", "/api/me", json!({ "name": " Grace " })).await;
    assert_eq!((&me["name"], s.ok(Some(&second), "GET", "/api/me", json!(null)).await), (&json!("Grace"), me.clone()));
}

#[tokio::test]
async fn an_invitation_works_once_and_not_for_ever() {
    let s = TestServer::new(TestDb::new().await);
    let admin = s.setup().await;
    let invite = |body: Value| s.ok(Some(&admin), "POST", "/api/admin/invites", body);
    let accept = |t: &Value, email: &str| json!({ "token": t, "email": email, "name": "B", "password": PASSWORD });

    let link = invite(json!({})).await;
    let shown = s.ok(None, "POST", "/api/auth/link", json!({ "token": link["token"] })).await;
    assert_eq!(shown, json!({ "kind": "invite", "email": null, "name": "Ada" }));
    // The database and the list do not have the token.
    let list = s.ok(Some(&admin), "GET", "/api/admin/invites", json!(null)).await;
    assert!(list.as_array().unwrap().len() == 1 && !list.to_string().contains(link["token"].as_str().unwrap()));
    // A bad try does not use the link up.
    assert_eq!(s.post(None, "/api/auth/accept-invite", accept(&link["token"], "not an address")).await.0, 400);
    assert_eq!(s.post(None, "/api/auth/accept-invite", accept(&link["token"], "ADMIN@example.com")).await.0, 400);
    let b = s.ok(None, "POST", "/api/auth/accept-invite", accept(&link["token"], "B@example.com")).await;
    assert_eq!((&b["user"]["email"], &b["user"]["role"]), (&json!("b@example.com"), &json!("member")));
    assert!(s.works(&token(&b)).await);
    let views = s.ok(Some(&token(&b)), "GET", "/api/views", json!(null)).await;
    assert_eq!(views.as_array().unwrap().len(), db::BUILT_IN_VIEWS.len());
    let again = s.post(None, "/api/auth/accept-invite", accept(&link["token"], "c@example.com")).await;
    assert!(again.0 == 400 && error(&again).1.contains("does not work any more"));
    assert_eq!(s.ok(Some(&admin), "GET", "/api/admin/invites", json!(null)).await, json!([]));

    // For one address and as an admin.
    let link = invite(json!({ "email": " Carol@Example.com", "role": "admin" })).await;
    assert_eq!(s.ok(None, "POST", "/api/auth/link", json!({ "token": link["token"] })).await["email"], "carol@example.com");
    assert_eq!(s.post(None, "/api/auth/accept-invite", accept(&link["token"], "mallory@example.com")).await.0, 400);
    assert_eq!(s.ok(None, "POST", "/api/auth/accept-invite", accept(&link["token"], "carol@example.com")).await["user"]["role"], "admin");
    assert_eq!(s.post(Some(&admin), "/api/admin/invites", json!({ "email": "carol@example.com" })).await.0, 400);
    assert_eq!(s.post(Some(&admin), "/api/admin/invites", json!({ "role": "owner" })).await.0, 400);

    // Removed, and too old.
    let link = invite(json!({})).await;
    let path = format!("/api/admin/invites/{}", link["id"].as_str().unwrap());
    s.ok(Some(&admin), "DELETE", &path, json!(null)).await;
    assert_eq!(s.json(Some(&admin), "DELETE", &path, json!(null)).await.0, 404);
    assert_eq!(s.post(None, "/api/auth/accept-invite", accept(&link["token"], "d@example.com")).await.0, 400);
    let link = invite(json!({})).await;
    // The server made the time with its own clock, and the database in a container can be a little behind: a minute of room.
    assert_eq!(s.db.count("SELECT count(*) FROM account_links WHERE expires_at BETWEEN now() + interval '6 days 23 hours' AND now() + interval '7 days 1 minute'").await, 1);
    s.db.run("UPDATE account_links SET expires_at = now()").await;
    assert_eq!(s.post(None, "/api/auth/accept-invite", accept(&link["token"], "d@example.com")).await.0, 400);
    assert_eq!(s.post(None, "/api/auth/link", json!({ "token": link["token"] })).await.0, 400);
    // An invitation cannot change a password.
    let link = invite(json!({})).await;
    assert_eq!(s.post(None, "/api/auth/reset-password", json!({ "token": link["token"], "password": PASSWORD })).await.0, 400);
    // Guesses are limited.
    for _ in 0..auth::LINKS.max {
        s.post(None, "/api/auth/link", json!({ "token": "guess" })).await;
    }
    assert_eq!(s.post(None, "/api/auth/link", json!({ "token": link["token"] })).await.0, 429);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_invitation_that_is_used_twice_at_once_makes_one_account() {
    let s = TestServer::new(TestDb::new().await);
    let admin = s.setup().await;
    let link = s.ok(Some(&admin), "POST", "/api/admin/invites", json!({})).await;
    let accept = |email: &str| {
        s.post(None, "/api/auth/accept-invite", json!({ "token": link["token"], "email": email, "name": "B", "password": PASSWORD }))
    };
    let (a, b, c) = tokio::join!(accept("a@example.com"), accept("b@example.com"), accept("c@example.com"));
    assert_eq!([a.0, b.0, c.0].iter().filter(|x| **x == 200).count(), 1);
    assert_eq!(s.db.count("SELECT count(*) FROM users").await, 2);
}

#[tokio::test]
async fn a_reset_link_sets_a_new_password() {
    let s = TestServer::new(TestDb::new().await);
    let admin = s.setup().await;
    let (id, member) = s.member(&admin, "b@example.com").await;
    let path = format!("/api/admin/users/{id}/reset-link");
    let old = s.ok(Some(&admin), "POST", &path, json!({})).await;
    let link = s.ok(Some(&admin), "POST", &path, json!({})).await;
    assert_eq!(s.db.count("SELECT count(*) FROM account_links WHERE expires_at BETWEEN now() + interval '23 hours' AND now() + interval '24 hours 1 minute'").await, 1);
    // It is not in the list of invitations.
    assert_eq!(s.ok(Some(&admin), "GET", "/api/admin/invites", json!(null)).await, json!([]));
    let shown = s.ok(None, "POST", "/api/auth/link", json!({ "token": link["token"] })).await;
    assert_eq!(shown, json!({ "kind": "reset", "email": "b@example.com", "name": "M" }));
    let reset = |t: &Value, p: &str| json!({ "token": t, "password": p });
    // Only the newest link works.
    assert_eq!(s.post(None, "/api/auth/reset-password", reset(&old["token"], "a new password")).await.0, 400);
    assert_eq!(s.post(None, "/api/auth/reset-password", reset(&link["token"], "short")).await.0, 400);
    assert!(s.works(&member).await);
    let fresh = token(&s.ok(None, "POST", "/api/auth/reset-password", reset(&link["token"], "a new password")).await);
    assert!(!s.works(&member).await && s.works(&fresh).await && s.works(&admin).await);
    assert_eq!(s.post(None, "/api/auth/reset-password", reset(&link["token"], "a newer password")).await.0, 400);
    assert_eq!((s.signs_in("b@example.com", PASSWORD).await, s.signs_in("b@example.com", "a new password").await), (401, 200));
    // A password that the user changes themselves makes a link useless, and so does time.
    let link = s.ok(Some(&admin), "POST", &path, json!({})).await;
    s.ok(Some(&fresh), "POST", "/api/me/password", json!({ "current_password": "a new password", "new_password": PASSWORD })).await;
    assert_eq!(s.post(None, "/api/auth/link", json!({ "token": link["token"] })).await.0, 400);
    let link = s.ok(Some(&admin), "POST", &path, json!({})).await;
    s.db.run("UPDATE account_links SET expires_at = now()").await;
    assert_eq!(s.post(None, "/api/auth/reset-password", reset(&link["token"], "a new password")).await.0, 400);
    assert_eq!(s.post(Some(&admin), "/api/admin/users/nobody/reset-link", json!({})).await.0, 404);
}

#[tokio::test]
async fn no_reset_link_for_another_administrator() {
    let s = TestServer::new(TestDb::new().await);
    let admin = s.setup().await;
    let (id, other) = s.member(&admin, "b@example.com").await;
    let path = format!("/api/admin/users/{id}/reset-link");
    s.ok(Some(&admin), "PATCH", &format!("/api/admin/users/{id}"), json!({ "role": "admin" })).await;
    let (status, answer) = s.post(Some(&admin), &path, json!({})).await;
    assert_eq!(status, 400);
    assert!(answer["error"].as_str().unwrap().starts_with("You cannot make a reset link for another administrator."), "{answer}");
    assert_eq!(s.db.count("SELECT count(*) FROM account_links WHERE kind = 'reset'").await, 0);
    // An administrator can make one for their own account.
    s.ok(Some(&other), "POST", &path, json!({})).await;
}

#[tokio::test]
async fn the_command_line_resets_a_password() {
    let s = TestServer::new(TestDb::new().await);
    let pool = &s.db.pool;
    assert_eq!(list_users_cli(pool).await.unwrap(), "This server has no users yet.");
    let admin = s.setup().await;
    let (id, member) = s.member(&admin, "b@example.com").await;
    let password = |text: &str| text.lines().find_map(|l| l.strip_prefix("    ")).unwrap().to_string();
    s.ok(Some(&admin), "POST", &format!("/api/admin/users/{id}/reset-link"), json!({})).await;

    let e = reset_password_cli(pool, "nobody@example.com", true).await.unwrap_err().to_string();
    assert!(e.starts_with("There is no user with the email address nobody@example.com."), "{e}");
    // The owner of a server that is not set up has no address, and nothing finds it.
    assert!(reset_password_cli(pool, "", true).await.is_err());
    assert!(s.works(&member).await && s.works(&admin).await);

    let text = reset_password_cli(pool, " B@Example.com ", false).await.unwrap();
    assert!(!text.contains("turned off"), "{text}");
    assert_eq!((s.signs_in("b@example.com", PASSWORD).await, s.signs_in("b@example.com", &password(&text)).await), (401, 200));
    assert!(!s.works(&member).await && s.works(&admin).await);
    assert_eq!(s.db.count("SELECT count(*) FROM account_links").await, 0);

    // An account that is turned off stays off, unless the person asks.
    s.db.run("UPDATE users SET disabled_at = now()").await;
    let text = reset_password_cli(pool, "admin@example.com", false).await.unwrap();
    assert!(text.contains("--enable"), "{text}");
    assert_eq!(s.signs_in("admin@example.com", &password(&text)).await, 403);
    let text = reset_password_cli(pool, "admin@example.com", true).await.unwrap();
    assert!(text.contains("It is on again."), "{text}");
    assert_eq!(s.signs_in("admin@example.com", &password(&text)).await, 200);
    assert_eq!(s.db.count("SELECT count(*) FROM users WHERE role = 'admin' AND disabled_at IS NULL").await, 1);

    s.db.run("UPDATE users SET name = E'M\\x1b[2J' WHERE role = 'member'").await;
    let list = list_users_cli(pool).await.unwrap();
    let words: Vec<Vec<&str>> = list.lines().map(|l| l.split_whitespace().collect()).collect();
    assert_eq!(
        words,
        [["EMAIL", "NAME", "ROLE", "STATUS"], ["admin@example.com", "Ada", "admin", "on"], ["b@example.com", "M[2J", "member", "off"]]
    );
}

#[test]
fn arguments_of_the_password_reset() {
    let parse = |args: &[&str]| reset_arguments(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>()).ok();
    assert_eq!(parse(&["a@b.c"]), Some(("a@b.c".into(), false)));
    assert_eq!(parse(&["--enable", "a@b.c"]), Some(("a@b.c".into(), true)));
    assert_eq!(parse(&["a@b.c", "--enable"]), Some(("a@b.c".into(), true)));
    for wrong in [&[] as &[&str], &["--enable"], &["a@b.c", "a password"], &["a@b.c", "--password"]] {
        assert_eq!(parse(wrong), None);
    }
}

#[tokio::test]
async fn a_user_who_is_turned_off_is_out_at_once() {
    let s = TestServer::new(TestDb::new().await);
    let admin = s.setup().await;
    let (id, member) = s.member(&admin, "b@example.com").await;
    let user = format!("/api/admin/users/{id}");
    let link = s.ok(Some(&admin), "POST", &format!("{user}/reset-link"), json!({})).await;
    s.ok(Some(&admin), "PATCH", &user, json!({ "disabled": true })).await;
    assert!(!s.works(&member).await);
    // Only someone with the right password hears why.
    assert_eq!(s.signs_in("b@example.com", "wrong password").await, 401);
    assert_eq!(s.signs_in("b@example.com", PASSWORD).await, 403);
    assert_eq!(s.post(None, "/api/auth/reset-password", json!({ "token": link["token"], "password": PASSWORD })).await.0, 400);
    assert_eq!(s.post(Some(&admin), &format!("{user}/reset-link"), json!({})).await.0, 400);
    let users = s.ok(Some(&admin), "GET", "/api/admin/users", json!(null)).await;
    assert_eq!((&users[1]["disabled"], &users[1]["role"]), (&json!(true), &json!("member")));
    s.ok(Some(&admin), "PATCH", &user, json!({ "disabled": false })).await;
    // The old session does not come back.
    assert!(!s.works(&member).await);
    assert_eq!(s.signs_in("b@example.com", PASSWORD).await, 200);
    // Also when only the column says so, as if the session were still there.
    let again = s.session(&UserId::from(id.as_str())).await;
    s.db.run("UPDATE users SET disabled_at = now() WHERE role = 'member'").await;
    assert!(!s.works(&again).await);
}

#[tokio::test]
async fn registration_is_closed_until_an_admin_opens_it() {
    let s = TestServer::new(TestDb::new().await);
    let admin = s.setup().await;
    let register = |email: &str| json!({ "email": email, "name": "R", "password": PASSWORD, "role": "admin" });
    assert_eq!(s.post(None, "/api/auth/register", register("r@example.com")).await.0, 403);
    s.ok(Some(&admin), "PATCH", "/api/admin/settings", json!({ "registration_open": true })).await;
    assert_eq!(s.ok(None, "GET", "/api/status", json!(null)).await["registration_open"], true);
    let r = s.ok(None, "POST", "/api/auth/register", register("r@example.com")).await;
    // Nobody can choose to be an admin.
    assert_eq!(r["user"]["role"], "member");
    assert_eq!(s.ok(Some(&token(&r)), "GET", "/api/views", json!(null)).await.as_array().unwrap().len(), 4);
    assert_eq!(s.post(None, "/api/auth/register", register("R@example.com")).await.0, 400);
    s.ok(Some(&admin), "PATCH", "/api/admin/settings", json!({ "registration_open": false })).await;
    assert_eq!(s.post(None, "/api/auth/register", register("q@example.com")).await.0, 403);
    s.ok(Some(&admin), "PATCH", "/api/admin/settings", json!({ "registration_open": true })).await;
    let mut codes = vec![];
    for i in 0..auth::REGISTER.max {
        codes.push(s.post(None, "/api/auth/register", register(&format!("{i}@example.com"))).await.0);
    }
    assert_eq!(codes.last(), Some(&429));
}

#[tokio::test]
async fn the_environment_gives_the_first_value_of_open_registration() {
    let mut s = TestServer::new(TestDb::new().await);
    s.state.open_registration = true;
    // Not before the setup.
    assert_eq!(s.ok(None, "GET", "/api/status", json!(null)).await["registration_open"], false);
    let admin = s.setup().await;
    assert_eq!(s.ok(None, "GET", "/api/status", json!(null)).await["registration_open"], true);
    // What an admin chooses counts more.
    s.ok(Some(&admin), "PATCH", "/api/admin/settings", json!({ "registration_open": false })).await;
    assert_eq!(s.ok(None, "GET", "/api/status", json!(null)).await["registration_open"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn there_is_always_an_admin() {
    let s = TestServer::new(TestDb::new().await);
    let admin = s.setup().await;
    let (id, _) = s.member(&admin, "b@example.com").await;
    let me = s.ok(Some(&admin), "GET", "/api/me", json!(null)).await["id"].as_str().unwrap().to_string();
    let path = |id: &str| format!("/api/admin/users/{id}");
    assert_eq!(s.json(Some(&admin), "PATCH", &path(&me), json!({ "role": "member" })).await.0, 400);
    assert_eq!(s.json(Some(&admin), "PATCH", &path(&me), json!({ "disabled": true })).await.0, 400);
    assert_eq!(s.json(Some(&admin), "DELETE", &path(&me), json!(null)).await.0, 400);
    let refused = s.post(Some(&admin), "/api/me/delete", json!({ "password": PASSWORD })).await;
    assert!(refused.0 == 400 && error(&refused).1.contains("only administrator"));
    // An admin who is turned off does not count.
    s.ok(Some(&admin), "PATCH", &path(&id), json!({ "role": "admin", "disabled": true })).await;
    assert_eq!(s.json(Some(&admin), "PATCH", &path(&me), json!({ "role": "member" })).await.0, 400);
    s.ok(Some(&admin), "PATCH", &path(&id), json!({ "disabled": false })).await;
    // Two admins who take the role from each other at the same moment: one of them keeps it.
    let other = s.session(&UserId::from(id.as_str())).await;
    let invite = s.ok(Some(&other), "POST", "/api/admin/invites", json!({ "role": "admin" })).await;
    for _ in 0..5 {
        let demote = json!({ "role": "member" });
        let (path_a, path_b) = (path(&me), path(&id));
        tokio::join!(s.json(Some(&other), "PATCH", &path_a, demote.clone()), s.json(Some(&admin), "PATCH", &path_b, demote.clone()));
        assert_eq!(s.db.count("SELECT count(*) FROM users WHERE role = 'admin'").await, 1);
        s.db.run("UPDATE users SET role = 'admin'").await;
    }
    // The invitations of someone who is not an admin any more do not work.
    s.ok(Some(&admin), "PATCH", &path(&id), json!({ "role": "member" })).await;
    assert_eq!(s.post(None, "/api/auth/link", json!({ "token": invite["token"] })).await.0, 400);
    assert_eq!(s.json(Some(&other), "GET", "/api/admin/users", json!(null)).await.0, 403);
    assert_eq!(s.json(Some(&admin), "PATCH", &path("nobody"), json!({ "role": "member" })).await.0, 404);
    assert_eq!(s.json(Some(&admin), "PATCH", &path(&id), json!({ "role": "king" })).await.0, 400);
}

#[tokio::test]
async fn deleting_a_user_removes_their_rows_and_files() {
    use crate::testdb::Send;
    let s = TestServer::new(TestDb::new().await);
    let admin = s.setup().await;
    let (id, member) = s.member(&admin, "b@example.com").await;
    let pdf = || Send::Form(vec![("file", Some("a.pdf"), "%PDF-1.4 something".into())]);
    assert_eq!(s.send(Some(&admin), "POST", "/api/documents/upload", pdf()).await.0, 200);
    assert_eq!(s.send(Some(&member), "POST", "/api/documents/upload", pdf()).await.0, 200);
    let made = s.ok(Some(&member), "POST", "/api/documents", json!({ "url": "https://x.example.com", "tags": ["t"] })).await;
    let highlights = format!("/api/documents/{}/highlights", made["id"].as_str().unwrap());
    s.ok(Some(&member), "POST", &highlights, json!({ "text": "t", "start_offset": 0, "end_offset": 1 })).await;
    s.ok(Some(&member), "POST", "/api/account/tokens", json!({ "name": "Phone" })).await;
    let import = Send::Form(vec![("file", Some("a.txt"), "https://y.example.com/1\nhttps://y.example.com/2".into())]);
    assert_eq!(s.send(Some(&member), "POST", "/api/import", import).await.0, 200);
    // A file from before there were users is not in a folder of its own.
    std::fs::write(s.state.data_dir.join("files/old.pdf"), "x").unwrap();
    let folder = s.state.data_dir.join(crate::blobs::user_folder(&UserId::from(id.as_str())));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("older.pdf"), "x").unwrap();
    sqlx::query(
        "INSERT INTO documents (user_id, id, title, file_path, saved_at, updated_at) VALUES ($1, 'old', '', 'files/old.pdf', now(), now())",
    )
    .bind(&id)
    .execute(&s.db.pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO feeds (user_id, id, url, title, created_at) VALUES ($1, 'f', 'https://f', '', now())")
        .bind(&id)
        .execute(&s.db.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO digests (user_id, day, feed_ids, later_ids) VALUES ($1, '2026-01-31', '{}', '{old}')")
        .bind(&id)
        .execute(&s.db.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO reviews (user_id, day, highlight_ids) VALUES ($1, '2026-01-31', '{h}')")
        .bind(&id)
        .execute(&s.db.pool)
        .await
        .unwrap();
    db::measure_files(&s.db.pool, &s.state.data_dir).await.unwrap();

    let users = s.ok(Some(&admin), "GET", "/api/admin/users", json!(null)).await;
    assert_eq!((&users[1]["documents"], &users[1]["storage"]), (&json!(5), &json!(19)));
    assert_eq!((&users[0]["documents"], &users[0]["storage"], &users[0]["you"]), (&json!(1), &json!(18), &json!(true)));

    s.ok(Some(&admin), "DELETE", &format!("/api/admin/users/{id}"), json!(null)).await;
    assert!(!folder.exists() && !s.state.data_dir.join("files/old.pdf").exists());
    assert!(!s.works(&member).await && s.works(&admin).await);
    assert_eq!(s.signs_in("b@example.com", PASSWORD).await, 401);
    // Only the rows of the admin are left, in every table.
    for (sql, n) in [
        ("SELECT count(*) FROM users", 1),
        ("SELECT count(*) FROM documents", 1),
        ("SELECT count(*) FROM document_search", 1),
        ("SELECT count(*) FROM jobs", 1),
        ("SELECT count(*) FROM highlights", 0),
        ("SELECT count(*) FROM doc_tags", 0),
        ("SELECT count(*) FROM feeds", 0),
        ("SELECT count(*) FROM imports", 0),
        ("SELECT count(*) FROM sessions", 1),
        ("SELECT count(*) FROM api_tokens", 0),
        ("SELECT count(DISTINCT user_id) FROM user_settings", 0),
        ("SELECT count(*) FROM views", 0),
        ("SELECT count(*) FROM digests", 0),
        ("SELECT count(*) FROM reviews", 0),
    ] {
        // The admin of this test has no views and settings: the server did not start in the ordinary way.
        assert_eq!(s.db.count(sql).await, n, "{sql}");
    }
    let hash: String = sqlx::query_scalar("SELECT file_hash FROM documents").fetch_one(&s.db.pool).await.unwrap();
    assert!(crate::blobs::path(&s.state.data_dir, &hash).exists());
    assert_eq!(s.json(Some(&admin), "DELETE", &format!("/api/admin/users/{id}"), json!(null)).await.0, 404);
}

#[tokio::test]
async fn users_delete_their_own_account() {
    let s = TestServer::new(TestDb::new().await);
    let admin = s.setup().await;
    let (_, member) = s.member(&admin, "b@example.com").await;
    assert_eq!(s.post(Some(&member), "/api/me/delete", json!({ "password": "wrong password" })).await.0, 400);
    s.ok(Some(&member), "POST", "/api/me/delete", json!({ "password": PASSWORD })).await;
    assert!(!s.works(&member).await);
    assert_eq!(s.db.count("SELECT count(*) FROM users").await, 1);
    // The only user can go too. Then the server is new again.
    s.ok(Some(&admin), "POST", "/api/documents", json!({ "url": "https://x.example.com" })).await;
    s.ok(Some(&admin), "POST", "/api/me/delete", json!({ "password": PASSWORD })).await;
    assert!(!s.works(&admin).await);
    assert_eq!(s.ok(None, "GET", "/api/status", json!(null)).await["setup_required"], true);
    let admin = s.setup().await;
    assert_eq!(s.ok(Some(&admin), "GET", "/api/documents", json!(null)).await, json!([]));
    assert_eq!(s.ok(Some(&admin), "GET", "/api/views", json!(null)).await.as_array().unwrap().len(), 4);
}
