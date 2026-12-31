//! What a computer does when the others are not where they were, and what it says of the reason:
//! its own address, the ones it looks for, and the firewall of its Mac.

use super::*;
use crate::TeamConfig;

/// Says which addresses a computer has: the file of `ARGUS_TEAM_LAB_ADDRESSES`.
struct Addresses {
    dir: tempfile::TempDir,
}

impl Addresses {
    fn of(options: &mut TeamOptions, lines: &str) -> Addresses {
        let addresses = Addresses {
            dir: tempfile::tempdir().unwrap(),
        };
        addresses.are(lines);
        options.link.addresses = Some(addresses.dir.path().join("addresses"));
        addresses
    }

    /// In one step: the link reads the file all the time.
    fn are(&self, lines: &str) {
        let (new, file) = (self.dir.path().join("new"), self.dir.path().join("addresses"));
        std::fs::write(&new, lines).unwrap();
        std::fs::rename(new, file).unwrap();
    }
}

fn stored(computer: &Computer) -> Value {
    let text = std::fs::read_to_string(computer.daemon.data.join("team.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn listens_at(computer: &Computer, address: &str) -> bool {
    let team = computer.get("team");
    team["listening"] == true && team["address"] == address
}

#[test]
fn an_address_that_is_gone_is_said_and_the_link_binds_again_when_it_is_back() {
    let mut options = fast();
    let addresses = Addresses::of(&mut options, "en0 127.0.0.1/32 lan");
    let (bat, _root, _id) = admin_with(options);
    let team = bat.get("team");
    assert_eq!(
        (&team["listening"], &team["error"], &team["moved"]),
        (&json!(true), &Value::Null, &Value::Null),
        "{team}"
    );
    // The computer moves to another network: the chosen address is not its own any more.
    addresses.are("en0 10.254.253.252/24 lan");
    let team = bat.get("team");
    assert_eq!(
        (&team["on"], &team["listening"]),
        (&json!(true), &json!(false)),
        "{team}"
    );
    let why = team["error"].as_str().unwrap();
    assert!(why.contains("no longer has the address 127.0.0.1"), "{why}");
    let now = json!([{ "ip": "10.254.253.252", "name": "en0", "kind": "lan" }]);
    assert_eq!(team["moved"], json!({ "was": "127.0.0.1", "now": now }));
    assert_eq!(team["workspaces"][0]["online"], 0);
    wait("the socket on the old address is closed", || {
        !bat.team.link().status().listening
    });
    // No network at all: there is nothing to choose.
    addresses.are("");
    let team = bat.get("team");
    assert_eq!((&team["error"], &team["moved"]), (&json!(why), &Value::Null));
    // Back on the network: it listens again without a click.
    addresses.are("en0 127.0.0.1/32 lan");
    wait("the link listens again", || listens_at(&bat, "127.0.0.1"));
    let team = bat.get("team");
    assert_eq!((&team["error"], &team["moved"]), (&Value::Null, &Value::Null));
}

#[test]
fn with_another_address_of_a_known_network_the_link_goes_on_by_itself() {
    let (bat, root, id) = admin();
    let mut options = fast();
    let addresses = Addresses::of(&mut options, "en0 127.0.0.1/8 lan");
    let saraa = Computer::with("Saraa", options);
    saraa.switch(true);
    saraa.clone_of(&root);
    joins(&bat, &saraa, &id, "Saraa", "participant");
    let known = json!([{ "interface": "en0", "network": "127.0.0.0/8" }]);
    assert_eq!(stored(&saraa)["networks"], known);

    // Her computer had another address yesterday. (One that this Mac does not have: there the
    // link listens to nobody.)
    addresses.are("en0 127.0.0.2/8 lan");
    wait("her link follows", || saraa.get("team")["address"] == "127.0.0.2");
    let team = saraa.get("team");
    assert_eq!(team["moved"], Value::Null, "{team}");
    if cfg!(target_os = "macos") {
        wait("Bat misses her", || bat.sees(&id, &saraa) != "online");
        assert_eq!(saraa.get("team")["listening"], false);
    }
    // Today it has this one, beside one of a network nobody chose.
    addresses.are("en7 10.254.253.252/24 lan\nen0 127.0.0.1/8 lan");
    both_are_there(&bat, &saraa, &id);
    assert!(listens_at(&saraa, "127.0.0.1"));
    let kept = stored(&saraa);
    assert_eq!((&kept["address"], &kept["networks"]), (&json!("127.0.0.1"), &known));
}

#[test]
fn in_a_network_nobody_chose_the_link_waits_for_the_users_yes() {
    if std::net::UdpSocket::bind("[::1]:0").is_err() {
        // A computer without the second address this test needs.
        return;
    }
    let mut options = fast();
    let addresses = Addresses::of(&mut options, "en0 127.0.0.1/8 lan");
    let bat = Computer::with("Mac of Bat", options);
    bat.switch(true);
    addresses.are("en5 ::1/128 lan");
    wait("the link is closed", || !bat.team.link().status().listening);
    never("it goes on there by itself", || {
        bat.team.link().status().listening || bat.get("team")["moved"].is_null()
    });
    let moved = json!({ "was": "127.0.0.1", "now": [{ "ip": "::1", "name": "en5", "kind": "lan" }] });
    assert_eq!(bat.get("team")["moved"], moved);

    // The user chooses the address of this network. Both networks are known from now on.
    let team = bat.post("team", json!({ "address": "::1" })).unwrap();
    assert_eq!(
        (&team["listening"], &team["address"], &team["moved"]),
        (&json!(true), &json!("::1"), &Value::Null),
        "{team}"
    );
    addresses.are("en0 127.0.0.1/8 lan");
    wait("it goes back by itself", || listens_at(&bat, "127.0.0.1"));
    addresses.are("en5 ::1/128 lan");
    wait("and there again", || listens_at(&bat, "::1"));
    assert_eq!(stored(&bat)["networks"].as_array().unwrap().len(), 2);

    // Off is off, wherever the computer is.
    let team = bat.post("team", json!({ "on": false })).unwrap();
    assert_eq!((&team["listening"], &team["moved"]), (&json!(false), &Value::Null));
    addresses.are("en0 127.0.0.1/8 lan");
    never("the link goes on", || {
        let team = bat.get("team");
        team["listening"] == true || !team["moved"].is_null() || !team["error"].is_null()
    });
    // On again: at the address of the known network that is there now, at once.
    let team = bat.post("team", json!({ "on": true })).unwrap();
    assert_eq!(
        (&team["listening"], &team["address"], &team["error"]),
        (&json!(true), &json!("127.0.0.1"), &Value::Null),
        "{team}"
    );
}

#[test]
fn a_link_an_earlier_argus_turned_on_goes_on_and_its_network_is_known() {
    let bat = Computer::new("Mac of Bat");
    bat.team.close();
    let port = free_port();
    let earlier = json!({ "on": true, "port": port, "address": "127.0.0.1", "device_name": "Mac of Bat" });
    std::fs::write(bat.daemon.data.join("team.json"), earlier.to_string()).unwrap();
    let mut options = fast();
    let _addresses = Addresses::of(&mut options, "en0 127.0.0.1/8 lan");
    let again = Team::with_options(&bat.daemon.data, options).unwrap();
    let team = || {
        let call = Call {
            method: "GET",
            path: "team",
            query: "",
            body: &Value::Null,
            local: true,
        };
        again.handle(&bat.host, &call).unwrap()
    };
    wait("the link is on", || team()["listening"] == true);
    let mut now = earlier;
    now["networks"] = json!([{ "interface": "en0", "network": "127.0.0.0/8" }]);
    wait("its network is known", || stored(&bat) == now);
    assert_eq!(TeamConfig::load(&bat.daemon.data).unwrap().port, port);
    again.close();
}

#[test]
fn a_workspace_where_nobody_else_is_there_says_whom_it_looks_for_and_why_nobody_answers() {
    let mut options = fast();
    options.pace.lost = Duration::from_millis(300);
    options.link.dial_time = Duration::from_millis(500);
    let (bat, root, id) = admin_with(options.clone());
    let lost = |computer: &Computer| computer.workspace(&id)["lost"].clone();
    assert_eq!(lost(&bat), Value::Null, "nobody else is in it yet");
    let saraa = Computer::with("Saraa", options);
    saraa.switch(true);
    saraa.clone_of(&root);
    joins(&bat, &saraa, &id, "Saraa", "participant");
    // One more member. Nobody ever told where that one is.
    takes_places(&bat, &id, 1);
    assert_eq!((lost(&bat), lost(&saraa)), (Value::Null, Value::Null));

    let closed = |computer: &Computer| {
        format!(
            "127.0.0.1 is there, but Argus does not listen on port {}. Turn the team link on there: Settings, Team \
             link.",
            computer.port()
        )
    };
    saraa.switch(false);
    wait("Bat hears why", || lost(&bat)["hint"] == closed(&saraa).as_str());
    let bats = lost(&bat);
    has(&bats, &["since", "looks_for", "admin", "hint"]);
    let looks_for = json!([{ "name": "Member 0", "address": "" }, { "name": "Saraa", "address": "127.0.0.1" }]);
    assert_eq!((&bats["looks_for"], &bats["admin"]), (&looks_for, &json!(true)));
    assert!(bats["since"].as_str().unwrap().ends_with('Z'), "{bats}");
    assert_eq!(lost(&saraa), Value::Null, "her link is off: nobody is looked for");

    // The other way round, for a member: the admin comes first.
    bat.switch(false);
    saraa.switch(true);
    wait("Saraa hears why", || lost(&saraa)["hint"] == closed(&bat).as_str());
    let hers = lost(&saraa);
    let first = json!({ "name": "Mac of Bat", "address": "127.0.0.1" });
    assert_eq!((&hers["looks_for"][0], &hers["admin"]), (&first, &json!(false)));

    // Another computer got his address in the meantime, and Argus runs there too.
    let tomo = Computer::new("Tomo");
    let taken = json!({ "on": true, "address": "127.0.0.1", "port": bat.port() });
    assert_eq!(tomo.post("team", taken).unwrap()["listening"], true);
    wait("Saraa hears that", || {
        lost(&saraa)["hint"] == "127.0.0.1 is the address of another computer now."
    });
    tomo.team.close();

    bat.switch(true);
    both_are_there(&bat, &saraa, &id);
    assert_eq!((lost(&bat), lost(&saraa)), (Value::Null, Value::Null));

    // The admin's computer is there and does not know this one any more: the network is fine.
    takes_off_while_away(&bat, &saraa, &id);
    saraa.switch(true);
    wait("Saraa hears that", || {
        let hint = lost(&saraa)["hint"].clone();
        hint.as_str()
            .is_some_and(|hint| hint.starts_with("The admin's computer answers, but"))
    });
}

#[test]
fn a_member_that_is_away_for_a_moment_is_not_lost() {
    let mut options = fast();
    options.pace.lost = Duration::from_secs(3);
    let (bat, root, id) = admin_with(options);
    let saraa = Computer::on("Saraa");
    saraa.clone_of(&root);
    joins(&bat, &saraa, &id, "Saraa", "participant");
    let began = Instant::now();
    saraa.switch(false);
    wait("Bat misses her", || bat.sees(&id, &saraa) != "online");
    never("she is lost at once", || !bat.workspace(&id)["lost"].is_null());
    wait("she is lost", || !bat.workspace(&id)["lost"].is_null());
    // The times are whole seconds.
    assert!(began.elapsed() >= Duration::from_secs(2), "{:?}", began.elapsed());
}

#[test]
fn a_request_can_be_stopped_and_survives_another_address() {
    let mut options = fast();
    options.link.dial_time = Duration::from_millis(300);
    let (bat, root, id) = admin();
    let saraa = Computer::with("Saraa", options);
    saraa.switch(true);
    saraa.clone_of(&root);
    let mut invite = invites(&bat, &id, json!({}));
    let silent = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut nowhere = crate::InviteLink::parse(invite["link"].as_str().unwrap()).unwrap();
    nowhere.port = silent.local_addr().unwrap().port();
    let good = std::mem::replace(&mut invite["link"], json!(nowhere.to_text()));

    let join = pastes(&saraa, &invite, "Saraa", PROJECT);
    wait("it says why nobody answers", || {
        let hint = join_now(&saraa, &join)["hint"].clone();
        hint.as_str()
            .is_some_and(|hint| hint.starts_with("127.0.0.1 does not answer."))
    });
    // The user chooses another port meanwhile. The request goes on.
    saraa.post("team", json!({ "port": free_port() })).unwrap();
    let now = join_now(&saraa, &join);
    assert_eq!((&now["state"], &now["can_stop"]), (&json!("waiting"), &json!(true)));

    let stop = format!("team/joining/{}/stop", join["join"]["id"].as_str().unwrap());
    assert_eq!(saraa.post(&stop, json!({})).unwrap(), json!({ "ok": true }));
    assert_eq!(saraa.get("team")["joining"], json!([]));
    // A second click finds nothing to stop, and that is no mistake.
    assert_eq!(saraa.post(&stop, json!({})).unwrap(), json!({ "ok": true }));

    // It can be asked again at once, and one that came to an end cannot be stopped.
    invite["link"] = good;
    let again = pastes(&saraa, &invite, "Saraa", PROJECT);
    wait("the request is there", || bat.get("team")["joins"][0].is_object());
    assert_eq!(bat.get("team")["knocked"]["address"], "127.0.0.1");
    let request = bat.get("team")["joins"][0]["id"].as_str().unwrap().to_string();
    bat.post(&format!("team/joins/{request}"), json!({ "admit": false }))
        .unwrap();
    wait("she hears the no", || join_now(&saraa, &again)["state"] == "refused");
    assert_eq!(join_now(&saraa, &again)["can_stop"], false);
}

#[cfg(unix)]
#[test]
fn a_firewall_that_keeps_the_others_out_is_said_while_the_link_is_on() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (program, log) = (dir.path().join("firewall"), dir.path().join("log"));
    let answers = |word: &str| {
        let text = format!(
            "#!/bin/sh\n[ \"$1\" ] || exit 0\ncase $1 in\n--getglobalstate) echo 'Firewall is enabled. (State = 1)';;\n--getblockall) echo \
             'Firewall has block all state set to disabled.';;\n*) echo asked >> '{}'; echo \"Incoming connection to \
             $2 is {word}.\";;\nesac\n",
            log.display()
        );
        let new = dir.path().join("new");
        std::fs::write(&new, text).unwrap();
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)).unwrap();
        // The first start of a new program can take macOS some seconds, and Argus waits for two.
        assert!(std::process::Command::new(&new).status().unwrap().success());
        std::fs::rename(new, &program).unwrap();
    };
    let asked = || std::fs::read_to_string(&log).unwrap_or_default().lines().count();
    answers("blocked");
    let mut options = fast();
    options.firewall = Some(program.clone());
    let (bat, _root, id) = admin_with(options);
    let warnings = || bat.get("team")["warnings"].clone();
    let blocked = "The firewall of this Mac does not let Argus in, so the others get no answer. Allow argus in System \
                   Settings, Network, Firewall, Options. On a company Mac the IT department decides.";
    wait("it is said", || warnings() == json!([blocked]));

    // Off, nobody has to come in.
    bat.switch(false);
    assert_eq!(warnings(), json!([]));
    assert_eq!(asked(), 1);
    bat.switch(true);
    assert_eq!(warnings(), json!([blocked]));
    wait("it is looked at again", || asked() == 2);

    // The user allowed it. An invite looks again, long before the time is over.
    answers("permitted");
    never("it is asked all the time", || {
        asked() != 2 || warnings() != json!([blocked])
    });
    invites(&bat, &id, json!({}));
    wait("the warning is gone", || warnings() == json!([]));
    assert_eq!(asked(), 3);
}
