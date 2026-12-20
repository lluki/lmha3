mod common;
use common::TestHarness;
use ureq;
use uuid::Uuid;
use postgres::{Client, NoTls};

#[test]
fn test_admin_device_creation() {
    let harness = TestHarness::new(8007, true);
    let _admin_id = harness.create_user("admin", "admin123");
    let alice_id = harness.create_user("alice", "alice123");
    
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .build();
    let base_url = format!("http://localhost:{}", harness.port);

    // 1. Login as admin
    let login_resp = agent.post(&format!("{}/api/login", base_url))
        .send_form(&[("username", "admin"), ("password", "admin123")])
        .expect("Admin login failed");
    
    let cookie = login_resp.header("Set-Cookie").expect("No session cookie set").to_string();

    // 2. Create a device for alice as admin
    let device_name = "Alice Light";
    let device_topic = "shelly-alice-123";
    let create_resp = agent.post(&format!("{}/api/devices", base_url))
        .set("Cookie", &cookie)
        .send_form(&[
            ("tenant_id", &alice_id.to_string()),
            ("mqtt_topic", device_topic),
            ("name", device_name),
        ])
        .expect("Device creation failed");

    assert_eq!(create_resp.status(), 200);
    let json: serde_json::Value = create_resp.into_json().unwrap();
    assert_eq!(json["status"], "ok");
    let device_id_str = json["id"].as_str().expect("id field missing or not a string");
    let device_id = Uuid::parse_str(device_id_str).expect("Invalid UUID in response");

    // 3. Verify in database
    let mut db_client = Client::connect(&harness.config.database_url, NoTls).unwrap();
    let row = db_client.query_one("SELECT name, tenant_id FROM devices WHERE id = $1", &[&device_id]).expect("Device not found in DB");
    let db_name: String = row.get(0);
    let db_tenant_id: Uuid = row.get(1);
    assert_eq!(db_name, device_name);
    assert_eq!(db_tenant_id, alice_id);

    // 4. Verify non-admin (alice) cannot create a device
    let alice_login_resp = agent.post(&format!("{}/api/login", base_url))
        .send_form(&[("username", "alice"), ("password", "alice123")])
        .expect("Alice login failed");
    let alice_cookie = alice_login_resp.header("Set-Cookie").expect("No session cookie set").to_string();

    let forbidden_resp = agent.post(&format!("{}/api/devices", base_url))
        .set("Cookie", &alice_cookie)
        .send_form(&[
            ("tenant_id", &alice_id.to_string()),
            ("mqtt_topic", "stolen-topic"),
            ("name", "Stolen Device"),
        ]);
    
    match forbidden_resp {
        Err(ureq::Error::Status(403, _)) => (), // Expected
        other => panic!("Expected 403 Forbidden, got {:?}", other),
    }
}

#[test]
fn test_admin_toggle_others_device() {
    let harness = TestHarness::new(8008, true);
    let _admin_id = harness.create_user("admin", "admin123");
    let alice_id = harness.create_user("alice", "alice123");
    let device_id = harness.create_device(alice_id, "Alice Light", "shelly-alice-456");

    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .build();
    let base_url = format!("http://localhost:{}", harness.port);

    // 1. Login as admin
    let login_resp = agent.post(&format!("{}/api/login", base_url))
        .send_form(&[("username", "admin"), ("password", "admin123")])
        .expect("Admin login failed");
    let cookie = login_resp.header("Set-Cookie").expect("No session cookie set").to_string();

    // 2. Toggle Alice's device as admin
    let toggle_resp = agent.post(&format!("{}/api/devices/{}/toggle", base_url, device_id))
        .set("Cookie", &cookie)
        .call()
        .expect("Admin failed to toggle Alice's device");

    assert_eq!(toggle_resp.status(), 200);
}

#[test]
fn test_global_read_access() {
    let harness = TestHarness::new(8009, true);
    let admin_id = harness.create_user("admin", "admin123");
    let _alice_id = harness.create_user("alice", "alice123");
    
    // Create a device owned by admin
    let device_id = harness.create_device(admin_id, "Admin Device", "shelly-admin-789");
    
    // Insert telemetry for admin's device
    let mut db_client = Client::connect(&harness.config.database_url, NoTls).unwrap();
    let house_id: Uuid = db_client.query_one("SELECT house_id FROM devices WHERE id = $1", &[&device_id]).unwrap().get(0);
    db_client.execute(
        "INSERT INTO telemetry (source, device_id, value, house_id) VALUES ('DEVICE_STATE', $1, 1.0, $2)",
        &[&device_id, &house_id]
    ).expect("Failed to insert telemetry");

    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .build();
    let base_url = format!("http://localhost:{}", harness.port);

    // Login as Alice (regular user)
    let login_resp = agent.post(&format!("{}/api/login", base_url))
        .send_form(&[("username", "alice"), ("password", "alice123")])
        .expect("Alice login failed");
    let cookie = login_resp.header("Set-Cookie").expect("No session cookie set").to_string();

    // 1. Alice should see ALL devices
    let devices_resp = agent.get(&format!("{}/api/devices", base_url))
        .set("Cookie", &cookie)
        .call()
        .expect("Failed to fetch devices");
    let devices: serde_json::Value = devices_resp.into_json().unwrap();
    assert!(devices.as_array().unwrap().len() >= 1);
    
    // 2. Alice should see ALL history (even admin's device telemetry)
    let history_resp = agent.get(&format!("{}/api/history", base_url))
        .set("Cookie", &cookie)
        .call()
        .expect("Failed to fetch history");
    let history: serde_json::Value = history_resp.into_json().unwrap();
    assert!(history.as_array().unwrap().len() >= 1);
}

#[test]
fn test_admin_multi_house_device_access() {
    let harness = TestHarness::new(8019, true);
    let _admin_id = harness.create_user("admin", "admin123");
    let alice_id = harness.create_user("alice", "alice123");

    // Create a second house and a tenant + device in it
    let mut db_client = Client::connect(&harness.config.database_url, NoTls).unwrap();
    let house1_id: Uuid = db_client.query_one("SELECT house_id FROM tenants WHERE id = $1", &[&alice_id]).unwrap().get(0);
    let house2_id = Uuid::new_v4();
    db_client.execute(
        "INSERT INTO houses (id, name, ha_url, ha_token, ha_pv_entity_id, ha_consumption_entity_id) VALUES ($1, $2, $3, $4, $5, $6)",
        &[&house2_id, &"House Two", &"http://localhost:8124", &"tok2", &"sensor.pv2", &"sensor.cons2"],
    ).unwrap();

    let bob_id = Uuid::new_v4();
    let bob_hash = lmha_core::hash_password("bob123").unwrap();
    db_client.execute(
        "INSERT INTO tenants (id, username, password_hash, house_id, is_admin) VALUES ($1, $2, $3, $4, $5)",
        &[&bob_id, &"bob", &bob_hash, &house2_id, &false],
    ).unwrap();

    let alice_device_id = harness.create_device(alice_id, "Alice Boiler", "shelly-alice-h1");
    let bob_device_id = harness.create_device(bob_id, "Bob Boiler", "shelly-bob-h2");

    // Verify bob's device is in house 2
    let bob_dev_house: Uuid = db_client.query_one("SELECT house_id FROM devices WHERE id = $1", &[&bob_device_id]).unwrap().get(0);
    assert_eq!(bob_dev_house, house2_id);

    // Insert DEVICE_STATE telemetry for both houses
    db_client.execute(
        "INSERT INTO telemetry (source, device_id, value, house_id) VALUES ('DEVICE_STATE', $1, 1.0, $2)",
        &[&alice_device_id, &house1_id],
    ).unwrap();
    db_client.execute(
        "INSERT INTO telemetry (source, device_id, value, house_id) VALUES ('DEVICE_STATE', $1, 1.0, $2)",
        &[&bob_device_id, &house2_id],
    ).unwrap();

    let agent = ureq::AgentBuilder::new().redirects(0).build();
    let base_url = format!("http://localhost:{}", harness.port);

    // Login as admin (in house 1)
    let admin_login = agent.post(&format!("{}/api/login", base_url))
        .send_form(&[("username", "admin"), ("password", "admin123")])
        .expect("Admin login failed");
    let admin_cookie = admin_login.header("Set-Cookie").unwrap().to_string();

    // Admin sees both devices
    let admin_devices: serde_json::Value = agent.get(&format!("{}/api/devices", base_url))
        .set("Cookie", &admin_cookie)
        .call()
        .expect("Admin failed to list devices")
        .into_json()
        .unwrap();
    let admin_device_ids: Vec<&str> = admin_devices.as_array().unwrap()
        .iter().map(|d| d["id"].as_str().unwrap()).collect();
    assert!(admin_device_ids.contains(&alice_device_id.to_string().as_str()));
    assert!(admin_device_ids.contains(&bob_device_id.to_string().as_str()));
    assert_eq!(admin_device_ids.len(), 2);

    // Admin sees history from both houses
    let admin_history: serde_json::Value = agent.get(&format!("{}/api/history?events_only=true", base_url))
        .set("Cookie", &admin_cookie)
        .call()
        .expect("Admin failed to list history")
        .into_json()
        .unwrap();
    let admin_hist_devs: Vec<&str> = admin_history.as_array().unwrap()
        .iter().filter_map(|h| h["device_id"].as_str()).collect();
    assert!(admin_hist_devs.contains(&alice_device_id.to_string().as_str()));
    assert!(admin_hist_devs.contains(&bob_device_id.to_string().as_str()));

    // Admin can toggle Bob's device in house 2
    let toggle_resp = agent.post(&format!("{}/api/devices/{}/toggle", base_url, bob_device_id))
        .set("Cookie", &admin_cookie)
        .call()
        .expect("Admin failed to toggle Bob's device");
    assert_eq!(toggle_resp.status(), 200);

    // Admin can patch Bob's device in house 2
    let patch_resp = agent.request("PATCH", &format!("{}/api/devices/{}", base_url, bob_device_id))
        .set("Cookie", &admin_cookie)
        .send_json(serde_json::json!({ "name": "Bob Boiler Updated" }))
        .expect("Admin failed to patch Bob's device");
    assert_eq!(patch_resp.status(), 200);

    // Admin can set vacation mode on Bob's device in house 2
    let vacation_resp = agent.post(&format!("{}/api/devices/{}/vacation", base_url, bob_device_id))
        .set("Cookie", &admin_cookie)
        .send_json(serde_json::json!({ "return_date": "2027-01-15" }))
        .expect("Admin failed to set vacation on Bob's device");
    assert_eq!(vacation_resp.status(), 200);

    // Admin creating a device for Bob assigns it to Bob's house (house 2)
    let create_resp: serde_json::Value = agent.post(&format!("{}/api/devices", base_url))
        .set("Cookie", &admin_cookie)
        .send_form(&[
            ("tenant_id", &bob_id.to_string()),
            ("mqtt_topic", "shelly-bob-extra"),
            ("name", "Bob Extra"),
        ])
        .expect("Admin failed to create device for Bob")
        .into_json()
        .unwrap();
    let extra_id = Uuid::parse_str(create_resp["id"].as_str().unwrap()).unwrap();
    let extra_house: Uuid = db_client.query_one("SELECT house_id FROM devices WHERE id = $1", &[&extra_id]).unwrap().get(0);
    assert_eq!(extra_house, house2_id);

    // Login as Alice (non-admin in house 1)
    let alice_login = agent.post(&format!("{}/api/login", base_url))
        .send_form(&[("username", "alice"), ("password", "alice123")])
        .expect("Alice login failed");
    let alice_cookie = alice_login.header("Set-Cookie").unwrap().to_string();

    // Alice only sees house 1 devices
    let alice_devices: serde_json::Value = agent.get(&format!("{}/api/devices", base_url))
        .set("Cookie", &alice_cookie)
        .call()
        .expect("Alice failed to list devices")
        .into_json()
        .unwrap();
    let alice_device_ids: Vec<&str> = alice_devices.as_array().unwrap()
        .iter().map(|d| d["id"].as_str().unwrap()).collect();
    assert!(alice_device_ids.contains(&alice_device_id.to_string().as_str()));
    assert!(!alice_device_ids.contains(&bob_device_id.to_string().as_str()));
    assert!(!alice_device_ids.contains(&extra_id.to_string().as_str()));

    // Alice only sees house 1 history
    let alice_history: serde_json::Value = agent.get(&format!("{}/api/history?events_only=true", base_url))
        .set("Cookie", &alice_cookie)
        .call()
        .expect("Alice failed to list history")
        .into_json()
        .unwrap();
    let alice_hist_devs: Vec<&str> = alice_history.as_array().unwrap()
        .iter().filter_map(|h| h["device_id"].as_str()).collect();
    assert!(alice_hist_devs.contains(&alice_device_id.to_string().as_str()));
    assert!(!alice_hist_devs.contains(&bob_device_id.to_string().as_str()));
}
