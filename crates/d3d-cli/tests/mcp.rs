//! MCP stdio server integration tests (`d3d-cli mcp`): handshake, tools, resources, prompts.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{Value, json};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_d3d-cli")
}

fn fixture(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel)
}

fn tiny_grid() -> PathBuf {
    fixture("tests/fixtures/tiny_grid.nc")
}

fn phase2(name: &str) -> PathBuf {
    fixture(&format!("../d3d-core/tests/fixtures/phase2/{name}"))
}

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("d3d-mcp-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

struct McpClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl McpClient {
    fn spawn() -> Self {
        Self::spawn_with_env(&[])
    }

    fn spawn_with_env(envs: &[(&str, &str)]) -> Self {
        let mut cmd = Command::new(bin());
        cmd.arg("mcp")
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().expect("spawn d3d-cli mcp");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = BufReader::new(child.stdout.take().expect("stdout"));
        Self {
            child,
            stdin,
            stdout,
            next_id: 0,
        }
    }

    fn write_msg(&mut self, msg: &Value) {
        let line = serde_json::to_string(msg).unwrap();
        writeln!(self.stdin, "{line}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn notify(&mut self, method: &str, params: Option<Value>) {
        let mut msg = json!({"jsonrpc": "2.0", "method": method});
        if let Some(p) = params {
            msg["params"] = p;
        }
        self.write_msg(&msg);
    }

    fn request(&mut self, method: &str, params: Option<Value>) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        let mut msg = json!({"jsonrpc": "2.0", "id": id, "method": method});
        if let Some(p) = params {
            msg["params"] = p;
        }
        self.write_msg(&msg);
        let mut line = String::new();
        let n = self.stdout.read_line(&mut line).expect("read response");
        assert!(n > 0, "MCP server closed stdout while waiting for {method}");
        let value: Value = serde_json::from_str(&line)
            .unwrap_or_else(|e| panic!("invalid JSON response for {method}: {e}: {line}"));
        assert_eq!(value["jsonrpc"], "2.0");
        assert_eq!(value["id"], id);
        value
    }

    fn initialize(&mut self) -> Value {
        let resp = self.request(
            "initialize",
            Some(json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "d3d-cli-test", "version": "0.1"}
            })),
        );
        self.notify("notifications/initialized", None);
        resp
    }

    fn call_tool(&mut self, name: &str, arguments: Value) -> Value {
        let resp = self.request(
            "tools/call",
            Some(json!({"name": name, "arguments": arguments})),
        );
        if let Some(err) = resp.get("error") {
            panic!("tools/call {name} returned RPC error: {err}");
        }
        resp["result"].clone()
    }

    fn finish(mut self) {
        drop(self.stdin);
        let status = self.child.wait().expect("wait mcp server");
        assert!(status.success(), "mcp server exited with {status:?}");
    }
}

fn tool_text(result: &Value) -> String {
    let content = result["content"].as_array().expect("content array");
    assert_eq!(content[0]["type"], "text");
    content[0]["text"].as_str().expect("text").to_string()
}

#[test]
fn mcp_handshake_tools_resources_prompts() {
    let mut c = McpClient::spawn();
    let init = c.initialize();
    let result = &init["result"];
    assert_eq!(result["protocolVersion"], "2025-06-18");
    assert_eq!(result["serverInfo"]["name"], "d3dview");
    assert!(result["capabilities"]["tools"].is_object());
    assert!(result["capabilities"]["resources"].is_object());
    assert!(result["capabilities"]["prompts"].is_object());
    let instructions = result["instructions"].as_str().unwrap();
    assert!(instructions.contains("d3dview"));
    assert!(instructions.contains("backend \"cpu\""));

    // 2026-07-28 probe is declined so auto-negotiating clients fall back to initialize.
    let discover = c.request("server/discover", Some(json!({})));
    assert_eq!(discover["error"]["code"], -32601);
    assert!(
        discover["error"]["message"]
            .as_str()
            .unwrap()
            .contains("server/discover")
    );

    let ping = c.request("ping", Some(json!({})));
    assert_eq!(ping["result"], json!({}));

    let tools = c.request("tools/list", Some(json!({})))["result"]["tools"].clone();
    let names: Vec<&str> = tools
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for expected in [
        "describe",
        "self_check",
        "adapters",
        "inspect",
        "probe",
        "times",
        "stations",
        "series",
        "stats",
        "validate",
        "query",
        "render",
        "screenshot",
        "animate",
        "workspace",
        "batch",
    ] {
        assert!(
            names.contains(&expected),
            "missing tool {expected}: {names:?}"
        );
    }
    let tool_list = tools.as_array().unwrap();
    let inspect = tool_list.iter().find(|t| t["name"] == "inspect").unwrap();
    assert_eq!(inspect["inputSchema"]["required"], json!(["file"]));
    assert_eq!(inspect["annotations"]["readOnlyHint"], true);
    let render = tool_list.iter().find(|t| t["name"] == "render").unwrap();
    assert_eq!(render["inputSchema"]["required"], json!(["input"]));
    assert_eq!(render["annotations"]["readOnlyHint"], false);
    assert!(
        render["inputSchema"]["properties"]
            .get("include_image")
            .is_some()
    );
    let screenshot = tool_list
        .iter()
        .find(|t| t["name"] == "screenshot")
        .unwrap();
    assert_eq!(screenshot["annotations"]["readOnlyHint"], false);
    assert!(
        screenshot["inputSchema"]["properties"]
            .get("inputs")
            .is_some()
    );
    assert!(
        screenshot["description"]
            .as_str()
            .unwrap()
            .contains("d3dview")
    );

    let resources = c.request("resources/list", Some(json!({})))["result"]["resources"].clone();
    let uris: Vec<&str> = resources
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["uri"].as_str().unwrap())
        .collect();
    assert!(uris.contains(&"d3dview://docs/skill"));
    assert!(uris.contains(&"d3dview://docs/cli"));
    assert!(uris.contains(&"d3dview://describe"));

    let skill = c.request(
        "resources/read",
        Some(json!({"uri": "d3dview://docs/skill"})),
    );
    assert_eq!(skill["result"]["contents"][0]["mimeType"], "text/markdown");
    let skill_text = skill["result"]["contents"][0]["text"].as_str().unwrap();
    assert!(skill_text.starts_with("---\nname: d3dview\n"));
    assert!(skill_text.contains("d3d-cli"));

    let describe = c.request("resources/read", Some(json!({"uri": "d3dview://describe"})));
    let describe_json: Value =
        serde_json::from_str(describe["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(describe_json["ok"], true);
    assert!(describe_json["commands"]["mcp"]["tools"].is_array());

    let missing = c.request(
        "resources/read",
        Some(json!({"uri": "d3dview://does-not-exist"})),
    );
    assert_eq!(missing["error"]["code"], -32002);

    let prompts = c.request("prompts/list", Some(json!({})))["result"]["prompts"].clone();
    let prompt_names: Vec<&str> = prompts
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert!(prompt_names.contains(&"inspect_grid"));
    assert!(prompt_names.contains(&"extract_series"));
    assert!(prompt_names.contains(&"render_preview"));
    assert!(prompt_names.contains(&"animate_map"));

    let prompt = c.request(
        "prompts/get",
        Some(json!({"name": "inspect_grid", "arguments": {"file": "demo.nc"}})),
    );
    let text = prompt["result"]["messages"][0]["content"]["text"]
        .as_str()
        .unwrap();
    assert!(text.contains("demo.nc"));
    assert!(text.contains("inspect"));

    let missing_arg = c.request(
        "prompts/get",
        Some(json!({"name": "inspect_grid", "arguments": {}})),
    );
    assert_eq!(missing_arg["error"]["code"], -32602);

    c.finish();
}

#[test]
fn mcp_tools_inspect_series_query_batch_workspace_and_errors() {
    let mut c = McpClient::spawn();
    c.initialize();

    // describe + self_check
    let describe = c.call_tool("describe", json!({}));
    assert_eq!(describe["isError"], false);
    let d: Value = serde_json::from_str(&tool_text(&describe)).unwrap();
    assert_eq!(d["ok"], true);
    assert!(d["commands"]["mcp"].is_object());

    let self_check = c.call_tool("self_check", json!({}));
    assert_eq!(self_check["isError"], false);
    let sc: Value = serde_json::from_str(&tool_text(&self_check)).unwrap();
    assert_eq!(sc["ok"], true);
    assert!(sc["version"].is_string());

    let grid = tiny_grid();
    let inspect = c.call_tool("inspect", json!({"file": grid}));
    assert_eq!(inspect["isError"], false);
    let v: Value = serde_json::from_str(&tool_text(&inspect)).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["counts"]["faces"], 4);
    assert!(
        v.get("timing").is_none(),
        "inspect tool should use --no-timing"
    );

    // CLI error object is passed through and flagged isError.
    let missing = c.call_tool("inspect", json!({"file": "/tmp/d3d-missing-xyz.nc"}));
    assert_eq!(missing["isError"], true);
    let err: Value = serde_json::from_str(&tool_text(&missing)).unwrap();
    assert_eq!(err["ok"], false);
    assert_eq!(err["error"]["code"], 5);

    // Invalid tool arguments -> tool error result (not a JSON-RPC error).
    let bad_args = c.call_tool("inspect", json!({}));
    assert_eq!(bad_args["isError"], true);
    let err: Value = serde_json::from_str(&tool_text(&bad_args)).unwrap();
    assert_eq!(err["error"]["kind"], "invalid_arguments");

    let unknown = c.request(
        "tools/call",
        Some(json!({"name": "not_a_tool", "arguments": {}})),
    );
    assert_eq!(unknown["error"]["code"], -32602);

    // times / stations / series / stats / validate / query (CPU-only)
    if phase2("tiny_map.nc").exists() {
        let times = c.call_tool("times", json!({"file": phase2("tiny_map.nc")}));
        assert_eq!(times["isError"], false);
        let v: Value = serde_json::from_str(&tool_text(&times)).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["time"]["count"], 10);
    }
    if phase2("tiny_stations.nc").exists() {
        let stations = c.call_tool("stations", json!({"file": phase2("tiny_stations.nc")}));
        assert_eq!(stations["isError"], false);
        let v: Value = serde_json::from_str(&tool_text(&stations)).unwrap();
        assert_eq!(v["stations"].as_array().unwrap().len(), 3);

        let series = c.call_tool(
            "series",
            json!({
                "file": phase2("tiny_stations.nc"),
                "var": "waterlevel",
                "station": "0",
                "time_range": "0:2"
            }),
        );
        assert_eq!(series["isError"], false);
        let v: Value = serde_json::from_str(&tool_text(&series)).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["values"].as_array().unwrap().len(), 3);
        assert_eq!(v["stats"]["count"], 3);
    }

    let stats = c.call_tool("stats", json!({"file": grid, "var": "area"}));
    assert_eq!(stats["isError"], false);
    let v: Value = serde_json::from_str(&tool_text(&stats)).unwrap();
    assert_eq!(v["ok"], true);
    assert!(v.get("timing").is_none());

    let validate = c.call_tool("validate", json!({"file": grid}));
    assert_eq!(validate["isError"], false);
    let v: Value = serde_json::from_str(&tool_text(&validate)).unwrap();
    assert_eq!(v["ok"], true);

    let query = c.call_tool("query", json!({"file": grid, "face": 0}));
    assert_eq!(query["isError"], false);
    let v: Value = serde_json::from_str(&tool_text(&query)).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["mode"], "face");

    // batch via ops array (stdin `batch -`)
    let batch = c.call_tool(
        "batch",
        json!({"ops": [
            {"op": "inspect", "file": grid},
            {"op": "stats", "file": grid, "var": "area"}
        ]}),
    );
    assert_eq!(batch["isError"], false);
    let arr: Value = serde_json::from_str(&tool_text(&batch)).unwrap();
    assert_eq!(arr.as_array().unwrap().len(), 2);
    assert_eq!(arr[0]["ok"], true);
    assert_eq!(arr[1]["ok"], true);

    // batch failure aborts with error
    let batch_err = c.call_tool(
        "batch",
        json!({"ops": [{"op": "inspect", "file": "/tmp/d3d-missing-xyz.nc"}]}),
    );
    assert_eq!(batch_err["isError"], true);

    // workspace tool maps actions/fields to CLI subcommands
    let dir = temp_dir("ws");
    let ws = dir.join("model.d3dv.json");
    let create = c.call_tool(
        "workspace",
        json!({"action": "create", "workspace": ws, "force": true}),
    );
    assert_eq!(create["isError"], false, "{}", tool_text(&create));
    let add = c.call_tool(
        "workspace",
        json!({
            "action": "add_layer", "workspace": ws, "id": "bathy",
            "source": grid, "kind": "mesh_fill", "scalar": "z"
        }),
    );
    assert_eq!(add["isError"], false, "{}", tool_text(&add));
    let style = c.call_tool(
        "workspace",
        json!({
            "action": "set_style", "workspace": ws, "id": "bathy",
            "colormap": "viridis", "stretch": "symlog", "clip": false,
            "range_min": -10.0, "range_max": 5.0
        }),
    );
    assert_eq!(style["isError"], false, "{}", tool_text(&style));
    let layer: Value = serde_json::from_str(&tool_text(&style)).unwrap();
    assert_eq!(layer["layer"]["style"]["colormap"], "viridis");
    assert_eq!(layer["layer"]["style"]["clip"], false);
    let list = c.call_tool("workspace", json!({"action": "list", "workspace": ws}));
    assert_eq!(list["isError"], false);
    let v: Value = serde_json::from_str(&tool_text(&list)).unwrap();
    assert_eq!(v["ok"], true);

    // Polyline layers default to distinct palette colors and accept a hex `color`.
    let p1 = dir.join("boundary1.pli");
    let p2 = dir.join("boundary2.pli");
    std::fs::write(&p1, "b1\n").unwrap();
    std::fs::write(&p2, "b2\n").unwrap();
    let add_b1 = c.call_tool(
        "workspace",
        json!({
            "action": "add_layer", "workspace": ws, "id": "b1",
            "source": p1, "kind": "polyline"
        }),
    );
    assert_eq!(add_b1["isError"], false, "{}", tool_text(&add_b1));
    let b1: Value = serde_json::from_str(&tool_text(&add_b1)).unwrap();
    assert_eq!(b1["layer"]["style"]["color"], "#FFB84D");
    let add_b2 = c.call_tool(
        "workspace",
        json!({
            "action": "add_layer", "workspace": ws, "id": "b2",
            "source": p2, "kind": "polyline"
        }),
    );
    assert_eq!(add_b2["isError"], false, "{}", tool_text(&add_b2));
    let b2: Value = serde_json::from_str(&tool_text(&add_b2)).unwrap();
    assert_eq!(b2["layer"]["style"]["color"], "#4DA9FF");
    let recolor = c.call_tool(
        "workspace",
        json!({
            "action": "set_style", "workspace": ws, "id": "b1",
            "color": "#00ccff"
        }),
    );
    assert_eq!(recolor["isError"], false, "{}", tool_text(&recolor));
    let b1: Value = serde_json::from_str(&tool_text(&recolor)).unwrap();
    assert_eq!(b1["layer"]["style"]["color"], "#00CCFF");
    let _ = std::fs::remove_dir_all(&dir);

    c.finish();
}

#[test]
fn mcp_screenshot_reports_missing_d3dview_binary() {
    let mut c = McpClient::spawn_with_env(&[("D3DVIEW_BIN", "/tmp/d3dview-missing-xyz")]);
    c.initialize();
    let res = c.call_tool(
        "screenshot",
        json!({"inputs": [tiny_grid()], "backend": "cpu"}),
    );
    assert_eq!(res["isError"], true);
    let v: Value = serde_json::from_str(&tool_text(&res)).unwrap();
    assert_eq!(v["ok"], false);
    assert_eq!(v["error"]["kind"], "d3dview_not_found");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("D3DVIEW_BIN")
    );
    c.finish();
}

#[test]
fn mcp_render_returns_image_and_auto_out() {
    let mut c = McpClient::spawn();
    c.initialize();
    let grid = tiny_grid();

    // No `out`: server generates a temp path and embeds the PNG image content.
    let result = c.call_tool(
        "render",
        json!({
            "input": grid, "width": 160, "height": 120,
            "colorbar": true, "backend": "cpu"
        }),
    );
    assert_eq!(result["isError"], false, "{}", tool_text(&result));
    let content = result["content"].as_array().unwrap();
    assert_eq!(content.len(), 2, "expected text + image content");
    assert_eq!(content[1]["type"], "image");
    assert_eq!(content[1]["mimeType"], "image/png");
    let data = content[1]["data"].as_str().unwrap();
    assert!(data.len() > 1000);
    let v: Value = serde_json::from_str(&tool_text(&result)).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["width"], 160);
    assert_eq!(v["height"], 120);
    assert!(v["pixel_hash"].is_string());
    let out = PathBuf::from(v["out"].as_str().unwrap());
    assert!(out.is_file(), "render output missing: {}", out.display());
    assert_eq!(
        std::fs::metadata(&out).unwrap().len(),
        v["png_bytes"].as_u64().unwrap()
    );
    let _ = std::fs::remove_file(&out);

    // Explicit `out` + include_image:false -> only the JSON text content.
    let dir = temp_dir("render");
    let explicit = dir.join("explicit.png");
    let result = c.call_tool(
        "render",
        json!({
            "input": grid, "out": explicit, "width": 96, "height": 64,
            "backend": "cpu", "include_image": false
        }),
    );
    assert_eq!(result["isError"], false, "{}", tool_text(&result));
    let content = result["content"].as_array().unwrap();
    assert_eq!(content.len(), 1);
    let v: Value = serde_json::from_str(&tool_text(&result)).unwrap();
    assert_eq!(v["out"], explicit.display().to_string());
    assert!(explicit.is_file());
    let _ = std::fs::remove_dir_all(&dir);

    c.finish();
}
