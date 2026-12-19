// Tells AI agents that this terminal can show files and web pages, as an MCP server on stdin and stdout.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

use crate::links;
use crate::resident::{self, Request};

const ABOUT: &str = "The user is working in ffs, a terminal that can show things right next to this conversation: \
Markdown, PDFs, pictures, text and source files, folders, HTML files and web pages, including ones served on \
localhost. When the user asks to open, show, view or preview one of these, call show_preview instead of starting a \
browser or another viewer. Also use it when you have just made a document, a picture or a web page that the user \
wants to see. The preview follows changes of the file by itself. The user sees it, you do not get its content.";

/// The shell this process was started from.
fn session() -> u64 {
    std::env::var("FFS_SESSION").ok().and_then(|id| id.parse().ok()).unwrap_or(0)
}

pub fn show(target: &str, tab: bool) -> Result<Request, String> {
    let folder = std::env::current_dir().ok();
    let found = links::resolve(target, folder.as_deref());
    let found = found.ok_or_else(|| format!("There is no file or address {target}"))?;
    Ok(Request::Show { session: session(), tab, target: found.to_string() })
}

pub fn hide() -> Request {
    Request::Hide(session())
}

/// Some agents do not pass on our variables. Then any ffs window is better than none.
fn in_ffs() -> bool {
    match std::env::var("TERM_PROGRAM") {
        Ok(name) => name == "ffs",
        Err(_) => true,
    }
}

fn tools() -> Value {
    json!([
        {
            "name": "show_preview",
            "description": "Show a file, folder or web page to the user inside the ffs terminal, next to this \
                            conversation. Works for Markdown, PDF, pictures, text, source code, HTML and http(s) \
                            addresses including localhost.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": {
                        "type": "string",
                        "description": "Path of the file or folder, or a web address. path:12 goes to line 12."
                    },
                    "place": {
                        "type": "string",
                        "enum": ["side", "tab"],
                        "description": "Next to the conversation (default), or in a tab of its own."
                    }
                },
                "required": ["target"]
            },
            "annotations": { "title": "Show in ffs", "destructiveHint": false }
        },
        {
            "name": "close_preview",
            "description": "Close the preview next to this conversation.",
            "inputSchema": { "type": "object", "properties": {} },
            "annotations": { "title": "Close preview in ffs", "destructiveHint": false }
        }
    ])
}

fn call(params: &Value, send: &impl Fn(&Request) -> bool) -> Result<String, String> {
    let request = match params["name"].as_str() {
        Some("show_preview") => {
            let target = params["arguments"]["target"].as_str().ok_or("target is missing")?;
            show(target, params["arguments"]["place"] == "tab")?
        }
        Some("close_preview") => hide(),
        _ => return Err("There is no such tool.".into()),
    };
    if !send(&request) {
        return Err("ffs is not running.".into());
    }
    Ok(match request {
        Request::Show { target, .. } => format!("The user sees {target} now."),
        _ => "Closed.".into(),
    })
}

/// The answer to one message, if it needs one.
fn answer(message: &Value, here: bool, send: &impl Fn(&Request) -> bool) -> Option<Value> {
    let id = message.get("id")?;
    let result = match message["method"].as_str()? {
        "initialize" => {
            let version = message["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18");
            let mut result = json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "ffs", "version": env!("CARGO_PKG_VERSION") },
            });
            if here {
                result["instructions"] = ABOUT.into();
            }
            result
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": if here { tools() } else { json!([]) } }),
        "tools/call" => {
            let done = call(&message["params"], send);
            let (text, bad) = (done.as_ref().unwrap_or_else(|e| e), done.is_err());
            json!({ "content": [{ "type": "text", "text": text }], "isError": bad })
        }
        other => {
            let error = json!({ "code": -32601, "message": format!("{other} is not supported") });
            return Some(json!({ "jsonrpc": "2.0", "id": id, "error": error }));
        }
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

pub fn serve() {
    let here = in_ffs();
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { return };
        let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
        if let Some(answer) = answer(&message, here, &resident::send)
            && writeln!(out, "{answer}").and_then(|()| out.flush()).is_err()
        {
            return;
        }
    }
}

const AGENTS: [(&str, &str); 3] = [("claude", "Claude Code"), ("codex", "Codex"), ("gemini", "Gemini CLI")];

/// Where a program is. Windows needs the ending, npm installs .cmd files.
fn find(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let endings: &[&str] = if cfg!(windows) { &[".exe", ".cmd"] } else { &[""] };
    std::env::split_paths(&path)
        .flat_map(|dir| endings.iter().map(move |ending| dir.join(format!("{name}{ending}"))))
        .find(|file| file.is_file())
}

fn us() -> Result<PathBuf, String> {
    // An AppImage runs from a folder that is gone afterwards.
    if let Some(image) = std::env::var_os("APPIMAGE") {
        return Ok(image.into());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let with_console = exe.with_extension("com");
    Ok(if cfg!(windows) && with_console.is_file() { with_console } else { exe })
}

fn change(agent: &str, program: &Path, us: &Path, on: bool) -> Result<(), String> {
    let run = |args: &[&str]| {
        let mut command = Command::new(program);
        crate::platform::no_window(&mut command);
        command.args(args).stdin(std::process::Stdio::null()).output().map_err(|e| e.to_string())
    };
    let scope: &[&str] = if agent == "codex" { &[] } else { &["--scope", "user"] };
    // Adding it twice is a mistake for some of them.
    let removed = run(&[&["mcp", "remove"], scope, &["ffs"]].concat())?;
    if !on {
        return if removed.status.success() { Ok(()) } else { Err("it was not there".into()) };
    }
    let us = us.to_string_lossy();
    let separator: &[&str] = if agent == "gemini" { &[] } else { &["--"] };
    let done = run(&[&["mcp", "add"], scope, &["ffs"], separator, &[&*us, "mcp"]].concat())?;
    if done.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&done.stderr).into_owned() + &String::from_utf8_lossy(&done.stdout);
    Err(said.lines().find(|l| !l.trim().is_empty()).unwrap_or("it failed").to_owned())
}

pub fn command(value: Option<&str>) -> Result<String, String> {
    let on = match value {
        Some("on") => true,
        Some("off") => false,
        _ => {
            return Ok("ffs agents on    tell Claude Code, Codex and Gemini CLI that ffs can show files and web pages\n\
                       ffs agents off   take that back\n\n\
                       Any other agent: add the MCP server \"ffs mcp\", or tell it to run \"ffs show <file or address>\"."
                .into());
        }
    };
    let us = us()?;
    let mut lines = Vec::new();
    for (agent, name) in AGENTS {
        let Some(program) = find(agent) else { continue };
        lines.push(match change(agent, &program, &us, on) {
            Ok(()) if on => format!("{name} knows about ffs from its next start."),
            Ok(()) => format!("{name} forgot about ffs."),
            Err(e) => format!("{name}: {e}"),
        });
    }
    if lines.is_empty() {
        return Err("Found none of Claude Code, Codex and Gemini CLI on the PATH.".into());
    }
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    #[test]
    fn agents_can_ask_for_a_preview() {
        let sent = RefCell::new(Vec::new());
        let send = |request: &Request| {
            sent.borrow_mut().push(request.clone());
            true
        };
        let ask = |here, text: Value| answer(&text, here, &send);
        let hello = ask(true, json!({"id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}}));
        let hello = hello.unwrap();
        assert_eq!(hello["result"]["protocolVersion"], "2025-03-26");
        assert!(hello["result"]["instructions"].as_str().unwrap().contains("show_preview"));
        assert_eq!(ask(true, json!({"method": "notifications/initialized"})), None);

        let tools = |here| ask(here, json!({"id": "a", "method": "tools/list"})).unwrap()["result"]["tools"].clone();
        assert_eq!(tools(true).as_array().unwrap().len(), 2);
        assert_eq!(tools(false), json!([]));

        let show = |target: &str, place: &str| {
            let arguments = json!({"target": target, "place": place});
            let params = json!({"name": "show_preview", "arguments": arguments});
            ask(true, json!({"id": 2, "method": "tools/call", "params": params})).unwrap()["result"].clone()
        };
        assert_eq!(show("http://localhost:3000", "side")["isError"], false);
        assert_eq!(show("Cargo.toml:3", "tab")["isError"], false);
        assert_eq!(show("no/such.md", "side")["isError"], true);
        let sent = sent.borrow();
        assert_eq!(sent.len(), 2);
        assert!(matches!(&sent[0], Request::Show { tab: false, target, .. } if target == "http://localhost:3000"));
        assert!(matches!(&sent[1], Request::Show { tab: true, target, .. } if target.ends_with("Cargo.toml:3")));
        assert_eq!(ask(true, json!({"id": 3, "method": "resources/list"})).unwrap()["error"]["code"], -32601);
    }
}
