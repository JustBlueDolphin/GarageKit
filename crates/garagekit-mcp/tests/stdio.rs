//! Test the shipped server through its real transport without a desktop or live game files.
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    time::Duration,
};

struct Client {
    child: Child,
    rx: Receiver<String>,
    next: u32,
}

impl Drop for Client {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Client {
    fn start(root: &Path, output: Option<&Path>, fixes: bool) -> Self {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_garagekit-mcp"));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }
        cmd.arg("--root").arg(root);
        if let Some(path) = output {
            cmd.arg("--output").arg(path);
        }
        if fixes {
            cmd.arg("--allow-fixes");
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stream = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Self { child, rx, next: 0 }
    }

    fn send(&mut self, value: Value) {
        let input = self.child.stdin.as_mut().unwrap();
        writeln!(input, "{value}").unwrap();
        input.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        self.send(json!({"jsonrpc":"2.0","method":method,"params":params,"id":self.next}));
        let line = self
            .rx
            .recv_timeout(Duration::from_secs(20))
            .expect("no MCP response");
        let reply: Value = serde_json::from_str(&line).expect("stdout must only contain JSON-RPC");
        assert_eq!(reply["id"], self.next, "{reply}");
        reply
    }

    fn initialize(&mut self) -> Vec<String> {
        let response = self.request(
            "initialize",
            json!({
                "protocolVersion":"2025-11-25","clientInfo":{"name":"garagekit-test","version":"1"},
                "capabilities":{}
            }),
        );
        assert_eq!(
            response["result"]["serverInfo"]["name"], "garagekit",
            "{response}"
        );
        self.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        let listing = self.request("tools/list", json!({}));
        listing["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().into())
            .collect()
    }

    fn call(&mut self, name: &str, arguments: Value) -> Value {
        let response = self.request("tools/call", json!({"name":name,"arguments":arguments}));
        assert!(
            response.get("error").is_none() && response["result"]["isError"] != true,
            "{response}"
        );
        response["result"]["structuredContent"].clone()
    }

    fn rejects(&mut self, name: &str, arguments: Value) {
        let response = self.request("tools/call", json!({"name":name,"arguments":arguments}));
        assert!(
            response.get("error").is_some() || response["result"]["isError"] == true,
            "{response}"
        );
    }
}

fn resources(root: &Path) {
    for name in ["coupe", "locked"] {
        let dir = root.join("[cars]").join(name);
        fs::create_dir_all(dir.join("stream")).unwrap();
        fs::write(
            dir.join("fxmanifest.lua"),
            "files { '*.meta' }\ndata_file 'VEHICLE_METADATA_FILE' 'vehicles.meta'\n",
        )
        .unwrap();
        fs::write(dir.join("vehicles.meta"),format!("<CVehicleModelInfo__InitDataList><InitDatas><Item><modelName>{name}</modelName></Item></InitDatas></CVehicleModelInfo__InitDataList>")).unwrap();
        fs::write(dir.join(format!("stream/{name}.yft")), b"RSC7 marker").unwrap();
        if name == "locked" {
            fs::write(dir.join(".fxap"), b"").unwrap();
        }
    }
}

#[test]
fn read_only_scan_and_inspection_use_explicit_ids() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("véhicules [test]");
    resources(&root);
    let mut client = Client::start(&root, None, false);
    let mut tools = client.initialize();
    tools.sort();
    assert_eq!(
        tools,
        [
            "inspect_car",
            "list_cars",
            "list_conflicts",
            "list_resources",
            "preview_fix",
            "preview_pack",
            "scan"
        ]
    );
    let summary = client.call("scan", json!({}));
    assert_eq!(summary["cars"], 2);
    assert_eq!(summary["escrowed_resources"], 1);
    assert_eq!(summary["incomplete_resources"], 0);
    let page = client.call("list_resources", json!({"limit":1}));
    assert_eq!(page["next_offset"], 1);
    assert_eq!(page["items"][0]["id"], "[cars]/coupe");
    assert_eq!(client.call("list_cars", json!({"query":"cou"}))["total"], 1);
    assert_eq!(
        client.call("inspect_car", json!({"spawn":"COUPE"}))["resource"],
        "[cars]/coupe"
    );
    client.rejects("list_resources", json!({"limit":0}));
    client.rejects(
        "preview_pack",
        json!({"resources":["unknown"],"name":"demo"}),
    );
    client.rejects("build_pack", json!({"preview_id":"unavailable"}));
    client.rejects("apply_fix", json!({"preview_id":"unavailable","change":1}));
    let preview = client.call(
        "preview_pack",
        json!({"resources":["[cars]/coupe"],"name":"demo"}),
    );
    assert!(preview["preview_id"].is_null());
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
}

#[test]
fn pack_writes_are_explicit_fresh_single_use_and_escrow_aware() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("cars");
    let output = dir.path().join("output");
    resources(&root);
    fs::create_dir(&output).unwrap();
    let mut client = Client::start(&root, Some(&output), false);
    let tools = client.initialize();
    assert!(tools.contains(&"build_pack".into()) && !tools.contains(&"apply_fix".into()));
    let args = json!({"name":"demo","resources":["[cars]/coupe","[cars]/locked"]});
    let mut blocked = args.clone();
    blocked["ignore_escrowed"] = json!(false);
    assert_eq!(client.call("preview_pack", blocked)["ready"], false);
    let initial = client.call("preview_pack", args.clone());
    assert_eq!(initial["skipped_escrowed"], json!(["[cars]/locked"]));
    fs::write(
        root.join("[cars]/coupe/stream/coupe.yft"),
        b"RSC7 changed post-preview",
    )
    .unwrap();
    client.rejects("build_pack", json!({"preview_id":initial["preview_id"]}));
    assert_eq!(fs::read_dir(&output).unwrap().count(), 0);
    let fresh = client.call("preview_pack", args.clone());
    let build = json!({"preview_id":fresh["preview_id"]});
    let done = client.call("build_pack", build.clone());
    assert_eq!(done["server_cfg"], json!(["ensure demo"]));
    client.rejects("build_pack", build);
    let repeat = client.call("preview_pack", args);
    client.rejects("build_pack", json!({"preview_id":repeat["preview_id"]}));
    assert_eq!(
        fs::read_to_string(output.join("demo/vehicle_spawn_names.txt")).unwrap(),
        "coupe\n"
    );
    assert_eq!(fs::read_dir(output.join("demo/stream")).unwrap().count(), 1);
    assert!(root.join("[cars]/locked/.fxap").is_file());
}

#[test]
fn invalid_kit_ids_are_visible_in_both_scan_and_pack_preview() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("cars");
    let output = dir.path().join("build");
    fs::create_dir(&output).unwrap();
    resources(&root);
    let coupe = root.join("[cars]/coupe");
    let manifest = "files { '*.meta' }\ndata_file 'VEHICLE_METADATA_FILE' 'vehicles.meta'\ndata_file 'CARCOLS_FILE' 'carcols.meta'\n";
    fs::write(coupe.join("fxmanifest.lua"), manifest).unwrap();
    let xml = r#"<CVehicleModelInfoVarGlobal><Kits><Item><kitName>kit</kitName><id value="210626"/></Item></Kits></CVehicleModelInfoVarGlobal>"#;
    fs::write(coupe.join("carcols.meta"), xml).unwrap();
    let mut client = Client::start(&root, Some(&output), false);
    client.initialize();
    let conflicts = client.call("list_conflicts", json!({"query":"ModKitRange"}));
    assert_eq!(conflicts["total"], 1);
    let checked = client.call(
        "preview_pack",
        json!({"name":"demo","resources":["[cars]/coupe"]}),
    );
    assert_eq!(checked["ready"], false);
    assert!(checked["preview_id"].is_null());
    assert!(checked["issues"].to_string().contains("210626"));
    assert_eq!(fs::read_to_string(coupe.join("carcols.meta")).unwrap(), xml);
    assert_eq!(fs::read_dir(output).unwrap().count(), 0);
}

#[test]
fn packs_with_ambiguous_names_or_inactive_files_stay_preview_only() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("cars");
    let output = dir.path().join("build");
    fs::create_dir(&output).unwrap();
    resources(&root);
    let coupe = root.join("[cars]/coupe");
    let other = root.join("[cars]/locked");
    fs::remove_file(other.join(".fxap")).unwrap();
    let manifest = "files { '*.meta' }\ndata_file 'VEHICLE_METADATA_FILE' 'vehicles.meta'\ndata_file 'CARCOLS_FILE' 'carcols.meta'\n";
    for (folder, id) in [(&coupe, 7), (&other, 8)] {
        fs::write(folder.join("fxmanifest.lua"), manifest).unwrap();
        let xml = format!(
            r#"<CVehicleModelInfoVarGlobal><Kits><Item><kitName>shared</kitName><id value="{id}"/></Item></Kits></CVehicleModelInfoVarGlobal>"#
        );
        fs::write(folder.join("carcols.meta"), xml).unwrap();
    }
    let mut client = Client::start(&root, Some(&output), true);
    client.initialize();
    let both = json!({"name":"demo","resources":["[cars]/coupe","[cars]/locked"]});
    let one = json!({"name":"demo","resources":["[cars]/coupe"]});
    let conflict = client.call("preview_pack", both);
    assert_eq!(conflict["ready"], false, "{conflict}");
    assert!(
        conflict["review_required"]
            .to_string()
            .contains("shared mod kit")
    );
    assert!(conflict["preview_id"].is_null());
    let ok = client.call("preview_pack", one.clone());
    assert_eq!(ok["ready"], true, "{ok}");
    fs::write(
        coupe.join("old_labels.lua"),
        "AddTextEntry('COUPE', 'Old name')\n",
    )
    .unwrap();
    client.call("scan", json!({}));
    client.rejects("build_pack", json!({"preview_id":ok["preview_id"]}));
    let inactive = client.call("preview_pack", one.clone());
    assert!(
        inactive["review_required"]
            .to_string()
            .contains("label scripts"),
        "{inactive}"
    );
    assert!(inactive["preview_id"].is_null());
    fs::write(coupe.join("fxmanifest.lua"), "files { '*.meta' }\ndata_file 'VEHICLE_METADATA_FILE' 'vehicles.meta'\nclient_script 'old_labels.lua'\n").unwrap();
    client.call("scan", json!({}));
    let unregistered = client.call("preview_pack", one);
    assert!(
        unregistered["review_required"]
            .to_string()
            .contains("unregistered metadata"),
        "{unregistered}"
    );
    assert!(unregistered["preview_id"].is_null());
    assert_eq!(fs::read_dir(output).unwrap().count(), 0);
}

#[test]
fn supports_modern_discovery_and_separate_fix_permission() {
    let dir = tempfile::tempdir().unwrap();
    let mut client = Client::start(dir.path(), None, true);
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion":"2026-07-28",
        "io.modelcontextprotocol/clientInfo":{"name":"garagekit-test","version":"1"},
        "io.modelcontextprotocol/clientCapabilities":{}
    });
    let discover = client.request("server/discover", json!({"_meta":meta}));
    assert!(
        discover["result"]["supportedVersions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "2026-07-28"),
        "{discover}"
    );
    let listed = client.request("tools/list", json!({"_meta":meta}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|v| v["name"] == "apply_fix"));
    assert!(!tools.iter().any(|v| v["name"] == "build_pack"));
}
