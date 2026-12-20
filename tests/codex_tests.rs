use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};
use std::thread;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chelus::agent::Agent;
use chelus::approval::{ApprovalRequest, Choice};
use chelus::codex_auth::{
    self, auth_path, exchange_authorization_code, get_valid_access_token, import_codex_cli_tokens,
    jwt_account_headers, jwt_exp, load_tokens, poll_device_code, request_device_code, save_tokens,
    token_summary, CodexTokens,
};
use chelus::config::Settings;
use chelus::provider::{build_codex_payload, parse_codex_sse, ProviderClient};
use chelus::store::{now_secs, Store};
use serde_json::{json, Value};
use tempfile::TempDir;

fn temp_settings(tmp: &TempDir) -> Settings {
    let cfg = tmp.path().join("cfg");
    let data = tmp.path().join("data");
    let cache = tmp.path().join("cache");
    let work = tmp.path().join("work");
    for d in [&cfg, &data, &cache, &work] {
        fs::create_dir_all(d).unwrap();
    }
    Settings {
        config_dir: cfg,
        data_dir: data,
        cache_dir: cache,
        workdir: work.to_string_lossy().into_owned(),
        provider: "codex".to_string(),
        model: "gpt-5.4".to_string(),
        thinking: true,
        reasoning_effort: "medium".to_string(),
        ..Default::default()
    }
}

fn make_jwt(claims: &Value) -> String {
    let hdr = URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256","typ":"JWT"}"#);
    let body = URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).unwrap());
    let sig = URL_SAFE_NO_PAD.encode(b"sig");
    format!("{hdr}.{body}.{sig}")
}

fn spawn_http_mock(
    responses: Vec<(u16, &'static str, String)>,
) -> (String, Arc<Mutex<Vec<String>>>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_c = Arc::clone(&seen);
    let h = thread::spawn(move || {
        for (status, ctype, body) in responses {
            let (mut stream, _) = listener.accept().unwrap();
            let mut data = Vec::new();
            let mut buf = [0u8; 4096];
            let mut expected_total: Option<usize> = None;
            loop {
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break;
                }
                data.extend_from_slice(&buf[..n]);
                if expected_total.is_none() {
                    if let Some(hdr_end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                        let hdr_s = String::from_utf8_lossy(&data[..hdr_end]);
                        let cl = hdr_s
                            .lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.trim()
                                    .eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse::<usize>().ok())
                                    .flatten()
                            })
                            .unwrap_or(0);
                        expected_total = Some(hdr_end + 4 + cl);
                    }
                }
                if let Some(tot) = expected_total {
                    if data.len() >= tot {
                        break;
                    }
                }
            }
            seen_c
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(&data).into_owned());
            let reason = match status {
                200 => "OK",
                401 => "Unauthorized",
                403 => "Forbidden",
                _ => "Error",
            };
            let resp = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });
    (format!("http://127.0.0.1:{port}"), seen, h)
}

#[test]
fn codex_jwt_claims_headers_and_summary_never_leak_raw_token() {
    let exp = now_secs() + 3600.0;
    let tok = make_jwt(&json!({
        "email": "mike@example.com",
        "exp": exp as i64,
        "https://api.openai.com/auth": {
            "chatgpt_account_id": "acct_123",
            "chatgpt_data_residency": "us",
            "chatgpt_plan_type": "plus"
        }
    }));
    let hdrs = jwt_account_headers(&tok);
    assert!(hdrs.contains(&("ChatGPT-Account-ID".to_string(), "acct_123".to_string())));
    assert!(hdrs.contains(&(
        "x-openai-internal-codex-residency".to_string(),
        "us".to_string()
    )));
    assert!((jwt_exp(&tok).unwrap() - (exp as i64) as f64).abs() < 1.0);

    let ct = CodexTokens {
        access_token: tok.clone(),
        refresh_token: "rt_super_secret".to_string(),
        id_token: None,
        account_id: Some("acct_123".to_string()),
        last_refresh: None,
    };
    let summary = token_summary(&ct);
    assert!(summary.contains("mike@example.com"));
    assert!(summary.contains("plus"));
    assert!(summary.contains("acct_123"));
    assert!(!summary.contains(&tok));
    assert!(!summary.contains("rt_super_secret"));
}

#[test]
fn codex_device_code_flow_save_mode_and_cli_import() {
    let tmp = TempDir::new().unwrap();
    let s = temp_settings(&tmp);
    let jwt = make_jwt(&json!({
        "email": "user@test.local",
        "exp": (now_secs() + 7200.0) as i64,
        "https://api.openai.com/auth": {
            "chatgpt_account_id": "acct_xyz",
            "chatgpt_plan_type": "pro"
        }
    }));

    let (issuer, seen, server) = spawn_http_mock(vec![
        (
            200,
            "application/json",
            json!({
                "device_auth_id": "dev_1",
                "user_code": "ABCD-EFGH",
                "interval": "1"
            })
            .to_string(),
        ),
        (403, "application/json", r#"{"error":"pending"}"#.to_string()),
        (
            200,
            "application/json",
            json!({
                "authorization_code": "authcode_99",
                "code_verifier": "verifier_99"
            })
            .to_string(),
        ),
        (
            200,
            "application/json",
            json!({
                "access_token": jwt,
                "refresh_token": "rt_initial",
                "id_token": jwt
            })
            .to_string(),
        ),
    ]);

    let agent = ureq::agent();
    let dc = request_device_code(&agent, &issuer, codex_auth::CODEX_CLIENT_ID).unwrap();
    assert_eq!(dc.user_code, "ABCD-EFGH");
    assert_eq!(dc.verification_url, format!("{issuer}/codex/device"));

    let (code, verifier) = poll_device_code(&agent, &issuer, &dc, 10).unwrap();
    assert_eq!(code, "authcode_99");
    assert_eq!(verifier, "verifier_99");

    let tokens =
        exchange_authorization_code(&agent, &issuer, codex_auth::CODEX_CLIENT_ID, &code, &verifier)
            .unwrap();
    save_tokens(&s, &tokens).unwrap();
    server.join().unwrap();

    assert_eq!(seen.lock().unwrap().len(), 4);
    let loaded = load_tokens(&s).unwrap().unwrap();
    assert_eq!(loaded.refresh_token, "rt_initial");
    assert_eq!(loaded.account_id.as_deref(), Some("acct_xyz"));

    #[cfg(unix)]
    {
        let mode = fs::metadata(auth_path(&s)).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "codex_auth.json must be chmod 600");
    }

    // Test importing nested Codex CLI ~/.codex/auth.json format into a separate config dir.
    let tmp2 = TempDir::new().unwrap();
    let s2 = temp_settings(&tmp2);
    let imported = import_codex_cli_tokens(&s2, Some(&auth_path(&s))).unwrap();
    assert_eq!(imported.access_token, jwt);
    assert_eq!(imported.account_id.as_deref(), Some("acct_xyz"));
}

#[test]
fn codex_auto_refreshes_expired_token_and_rotates_refresh_token() {
    let tmp = TempDir::new().unwrap();
    let s = temp_settings(&tmp);
    let expired_jwt = make_jwt(&json!({
        "exp": (now_secs() - 60.0) as i64,
        "https://api.openai.com/auth": { "chatgpt_account_id": "acct_1" }
    }));
    let fresh_jwt = make_jwt(&json!({
        "exp": (now_secs() + 3600.0) as i64,
        "https://api.openai.com/auth": { "chatgpt_account_id": "acct_1" }
    }));
    save_tokens(
        &s,
        &CodexTokens {
            access_token: expired_jwt,
            refresh_token: "rt_old".to_string(),
            id_token: None,
            account_id: Some("acct_1".to_string()),
            last_refresh: None,
        },
    )
    .unwrap();

    let (issuer, seen, server) = spawn_http_mock(vec![(
        200,
        "application/json",
        json!({
            "access_token": fresh_jwt,
            "refresh_token": "rt_rotated"
        })
        .to_string(),
    )]);
    let tok = get_valid_access_token(&ureq::agent(), &s, None, Some(&issuer)).unwrap();
    server.join().unwrap();

    assert_eq!(tok, fresh_jwt);
    let req_txt = &seen.lock().unwrap()[0];
    assert!(req_txt.contains("refresh_token=rt_old"));
    let saved = load_tokens(&s).unwrap().unwrap();
    assert_eq!(saved.refresh_token, "rt_rotated");
    assert_eq!(saved.access_token, fresh_jwt);
}

#[test]
fn codex_payload_builder_and_sse_parser() {
    let tmp = TempDir::new().unwrap();
    let mut s = temp_settings(&tmp);
    s.reasoning_effort = "max".to_string();

    let msgs = vec![
        json!({"role": "system", "content": "Be terse."}),
        json!({"role": "user", "content": "Check file"}),
        json!({
            "role": "assistant",
            "content": "",
            "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "read_file", "arguments": "{\"path\":\"a\"}"}}]
        }),
        json!({"role": "tool", "tool_call_id": "call_1", "content": "hello"}),
        // Duplicate tool call_id across a later turn must get _dup1 wire id!
        json!({
            "role": "assistant",
            "content": "",
            "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "read_file", "arguments": "{\"path\":\"b\"}"}}]
        }),
        json!({"role": "tool", "tool_call_id": "call_1", "content": "world"}),
    ];
    let tools = vec![json!({
        "type": "function",
        "function": {
            "name": "read_file",
            "description": "Read a file",
            "parameters": {"type": "object", "properties": {"path": {"type": "string"}}}
        }
    })];
    let p = build_codex_payload(&s, &msgs, &tools);
    assert_eq!(p["instructions"], "Be terse.");
    assert_eq!(p["store"], false);
    assert_eq!(p["stream"], true);
    assert!(p.get("max_tokens").is_none());
    assert!(p.get("temperature").is_none());
    assert_eq!(p["reasoning"]["effort"], "max");
    let mut s_ultra = s.clone();
    s_ultra.reasoning_effort = "ultra".to_string();
    assert_eq!(build_codex_payload(&s_ultra, &msgs, &tools)["reasoning"]["effort"], "ultra");
    let inp = p["input"].as_array().unwrap();
    assert_eq!(inp[1]["call_id"], "call_1");
    assert_eq!(inp[2]["call_id"], "call_1");
    assert_eq!(inp[3]["call_id"], "call_1_dup1");
    assert_eq!(inp[4]["call_id"], "call_1_dup1");

    // SSE error handling.
    let err_sse = b"event: response.failed\ndata: {\"type\":\"response.failed\",\"response\":{\"error\":{\"code\":\"rate_limit_exceeded\",\"message\":\"Slow down\"}}}\n\n";
    let err = parse_codex_sse(err_sse).unwrap_err();
    assert!(err.retryable);
    assert!(err.message.contains("Slow down"));
}

#[test]
fn codex_fetch_models_and_write_config_updates() {
    let jwt = make_jwt(&json!({
        "exp": (now_secs() + 3600.0) as i64,
        "https://api.openai.com/auth": { "chatgpt_account_id": "acct_models" }
    }));
    let models_body = json!({
        "models": [
            {
                "slug": "gpt-6.3-astra",
                "display_name": "GPT-6.3-Astra",
                "description": "Most capable.",
                "default_reasoning_level": "low",
                "visibility": "list",
                "supported_reasoning_levels": [
                    {"effort": "low", "description": "Fast"},
                    {"effort": "ultra", "description": "Auto delegation"}
                ]
            },
            {
                "slug": "gpt-reserve",
                "display_name": "GPT-Reserve",
                "visibility": "hide",
                "default_reasoning_level": "medium",
                "supported_reasoning_levels": []
            }
        ]
    })
    .to_string();
    let (base, seen, server) = spawn_http_mock(vec![(200, "application/json", models_body)]);
    let models = codex_auth::fetch_models(&ureq::agent(), &base, &jwt).unwrap();
    server.join().unwrap();

    assert_eq!(models.len(), 2);
    assert_eq!(models[0].slug, "gpt-6.3-astra");
    assert!(models[0].visible);
    assert_eq!(models[0].default_effort, "low");
    assert_eq!(models[0].efforts[1].0, "ultra");
    assert!(!models[1].visible);
    assert!(seen.lock().unwrap()[0].contains("GET /models?client_version="));

    // write_config_updates preserves unrelated keys and removes profile when requested.
    let tmp = TempDir::new().unwrap();
    let s = temp_settings(&tmp);
    fs::write(
        s.config_dir.join("config.toml"),
        "profile = \"local\"\nnotes_dir = \"/tmp/my_notes\"\n",
    )
    .unwrap();
    chelus::setup::write_config_updates(
        &s,
        &[
            ("provider", toml::Value::String("codex".to_string())),
            ("model", toml::Value::String("gpt-6-luna".to_string())),
            ("reasoning_effort", toml::Value::String("medium".to_string())),
        ],
        &["profile"],
    )
    .unwrap();
    let updated = fs::read_to_string(s.config_dir.join("config.toml")).unwrap();
    assert!(!updated.contains("profile ="));
    assert!(updated.contains("notes_dir = \"/tmp/my_notes\""));
    assert!(updated.contains("provider = \"codex\""));
    assert!(updated.contains("model = \"gpt-6-luna\""));
    assert!(updated.contains("reasoning_effort = \"medium\""));
}

#[test]
fn codex_agent_end_to_end_sse_tool_loop_and_401_refresh() {
    let tmp = TempDir::new().unwrap();
    let mut s = temp_settings(&tmp);
    let store = Store::open(&s.db_path()).unwrap();
    let sid = store.new_session().unwrap();
    fs::write(std::path::Path::new(&s.workdir).join("secret.txt"), "LUNA_OK").unwrap();

    let jwt = make_jwt(&json!({
        "exp": (now_secs() + 3600.0) as i64,
        "https://api.openai.com/auth": { "chatgpt_account_id": "acct_live" }
    }));
    save_tokens(
        &s,
        &CodexTokens {
            access_token: jwt,
            refresh_token: "rt_keep".to_string(),
            id_token: None,
            account_id: Some("acct_live".to_string()),
            last_refresh: None,
        },
    )
    .unwrap();

    let sse_tool_call = concat!(
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"call_id\":\"fc_1\",\"name\":\"read_file\",\"arguments\":\"\"}}\n\n",
        "event: response.function_call_arguments.delta\n",
        "data: {\"type\":\"response.function_call_arguments.delta\",\"output_index\":0,\"delta\":\"{\\\"path\\\":\\\"secret.txt\\\"}\"}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":10,\"output_tokens\":4,\"input_tokens_details\":{\"cached_tokens\":6}}}}\n\n"
    )
    .to_string();
    let sse_final = concat!(
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Found \"}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"LUNA_OK!\"}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":20,\"output_tokens\":5,\"input_tokens_details\":{\"cached_tokens\":10}}}}\n\n"
    )
    .to_string();

    let (base, seen, server) = spawn_http_mock(vec![
        (200, "text/event-stream", sse_tool_call),
        (200, "text/event-stream", sse_final),
    ]);
    s.base_url = base;
    let client = ProviderClient::new(10.0);
    let mut approve = |_: ApprovalRequest| Choice::Once;
    let mut ev = |_: &str, _: &str| {};
    let reply = {
        let mut ag = Agent::new(&s, "", &store, &client, sid, &mut approve, &mut ev);
        ag.run_turn("Read secret.txt", None, Some(4), None).unwrap()
    };
    server.join().unwrap();

    assert_eq!(reply, "Found LUNA_OK!");
    let reqs = seen.lock().unwrap();
    assert_eq!(reqs.len(), 2);
    assert!(reqs[0].contains("POST /responses "));
    assert!(reqs[0].to_ascii_lowercase().contains("chatgpt-account-id: acct_live"));
    let totals = store.usage_totals(Some(sid));
    assert_eq!(totals.prompt, 30);
    assert_eq!(totals.completion, 9);
    assert_eq!(totals.cache_hit, 16);
}
