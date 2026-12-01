use serde::Serialize;
use serde_json::{Value, json};

pub const EXIT_OK: i32 = 0;
pub const EXIT_GENERIC: i32 = 1;
pub const EXIT_INVALID_ARGS: i32 = 2;
pub const EXIT_NOT_LOGGED_IN: i32 = 3;
pub const EXIT_DAEMON_NOT_RUNNING: i32 = 4;
pub const EXIT_NOT_SUPPORTED: i32 = 5;
pub const EXIT_CONFIRM_REQUIRED: i32 = 10;

pub fn error_type_to_exit_code(error_type: &str) -> i32 {
    match error_type {
        "invalid_args" => EXIT_INVALID_ARGS,
        "not_logged_in" => EXIT_NOT_LOGGED_IN,
        "daemon_not_running" => EXIT_DAEMON_NOT_RUNNING,
        "not_supported" => EXIT_NOT_SUPPORTED,
        "confirmation_required" => EXIT_CONFIRM_REQUIRED,
        _ => EXIT_GENERIC,
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CliContext {
    pub json_mode: bool,
    pub quiet: bool,
    pub dry_run: bool,
    pub no_daemon_autostart: bool,
}

impl CliContext {
    pub fn emit_ok<T: Serialize>(&self, data: &T, human: &str, quiet_value: Option<&str>) -> i32 {
        if self.quiet {
            if let Some(q) = quiet_value {
                println!("{q}");
            }
            return EXIT_OK;
        }
        if self.json_mode {
            let payload = json!({
                "ok": true,
                "data": data,
            });
            println!("{}", serde_json::to_string(&payload).unwrap_or_default());
            return EXIT_OK;
        }
        println!("{human}");
        EXIT_OK
    }

    pub fn emit_err(
        &self,
        error_type: &str,
        message: &str,
        hint: Option<&str>,
        exit_code: i32,
    ) -> i32 {
        if self.json_mode {
            let mut err_obj = serde_json::Map::new();
            err_obj.insert("type".into(), Value::String(error_type.to_owned()));
            err_obj.insert("message".into(), Value::String(message.to_owned()));
            if let Some(h) = hint.filter(|s| !s.is_empty()) {
                err_obj.insert("hint".into(), Value::String(h.to_owned()));
            }
            let payload = json!({
                "ok": false,
                "error": Value::Object(err_obj),
            });
            eprintln!("{}", serde_json::to_string(&payload).unwrap_or_default());
        } else if let Some(h) = hint.filter(|s| !s.is_empty()) {
            eprintln!("{message}\n提示: {h}");
        } else {
            eprintln!("{message}");
        }
        exit_code
    }
}
