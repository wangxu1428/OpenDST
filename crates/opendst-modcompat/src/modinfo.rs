//! Reader for a workshop mod's `modinfo.lua` file.
//!
//! `modinfo.lua` is Lua source rather than a data format, so parsing it with a
//! line-oriented extractor is both brittle and unsafe.  This module evaluates
//! the file in a short-lived Lua 5.1 state with only the small standard-library
//! subset commonly used by DST metadata files exposed to the chunk.  The
//! resulting metadata is copied into owned Rust values before the VM is
//! dropped.

use mlua::{HookTriggers, Lua, LuaOptions, StdLib, Table, Value};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use serde_json::{Number, Value as JsonValue};
use std::fs;
use std::path::{Path, PathBuf};

/// Metadata used to identify and gate a DST workshop mod.
///
/// The fields mirror the subset consumed by the mod-compatibility layer.  In
/// particular, `configuration_defaults` contains only primitive defaults from
/// `configuration_options`; nested option descriptions are intentionally not
/// retained because they are presentation data, not runtime configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModInfo {
    pub workshop_id: String,
    pub path: PathBuf,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    pub api_version: i32,
    pub dst_compatible: bool,
    pub client_only_mod: bool,
    pub all_clients_require_mod: bool,
    pub server_only_mod: bool,
    pub configuration_defaults: FxHashMap<String, JsonValue>,
}

/// Parse `<mod_dir>/modinfo.lua` in an isolated Lua 5.1 state.
///
/// The `workshop_id` is supplied by the directory scanner because it is not a
/// reliable field in `modinfo.lua`.  All filesystem access is limited to the
/// one source file read before the Lua VM is created; the Lua environment does
/// not expose `io`, `os`, `package`, `debug`, `_G`, or dynamic file loaders.
pub fn parse_modinfo(workshop_id: &str, mod_dir: &Path) -> Result<ModInfo, String> {
    let source_path = mod_dir.join("modinfo.lua");
    let source = fs::read_to_string(&source_path)
        .map_err(|error| format!("failed to read {}: {error}", source_path.display()))?;

    // `new_with` is safe and, unlike `unsafe_new`, does not load the unsafe
    // debug/FFI libraries.  The explicit set also leaves out IO/OS/PACKAGE;
    // those libraries are not needed for metadata and would widen the attack
    // surface of an untrusted workshop file.
    let lua = Lua::new_with(
        StdLib::TABLE | StdLib::STRING | StdLib::MATH,
        LuaOptions::default(),
    )
    .map_err(|error| format!("failed to create Lua 5.1 state: {error}"))?;

    // A malformed or hostile metadata file must not be able to spin forever.
    // The hook is attached to this short-lived state and therefore cannot leak
    // into any simulation VM.
    lua.set_hook(HookTriggers::new().every_nth_instruction(100_000), |_lua, _debug| {
        Err(mlua::Error::RuntimeError(
            "modinfo.lua instruction limit exceeded".to_owned(),
        ))
    });

    let environment = make_environment(&lua, workshop_id).map_err(|error| {
        format!(
            "failed to initialize modinfo.lua environment for {}: {error}",
            source_path.display()
        )
    })?;

    lua.load(&source)
        .set_name(format!("@{}", source_path.display()))
        .set_environment(environment.clone())
        .exec()
        .map_err(|error| format!("failed to execute {}: {error}", source_path.display()))?;

    let configuration_defaults = extract_configuration_defaults(&environment).map_err(|error| {
        format!(
            "invalid configuration_options in {}: {error}",
            source_path.display()
        )
    })?;

    Ok(ModInfo {
        workshop_id: workshop_id.to_owned(),
        path: mod_dir.to_path_buf(),
        name: string_field(&environment, "name")?,
        version: string_field(&environment, "version")?,
        author: string_field(&environment, "author")?,
        description: string_field(&environment, "description")?,
        api_version: integer_field(&environment, "api_version")?,
        dst_compatible: bool_field(&environment, "dst_compatible")?,
        client_only_mod: bool_field(&environment, "client_only_mod")?,
        all_clients_require_mod: bool_field(&environment, "all_clients_require_mod")?,
        server_only_mod: bool_field(&environment, "server_only_mod")?,
        configuration_defaults,
    })
}

/// Build a small per-file environment instead of running a chunk in globals.
///
/// Lua's base library is available in every state and contains file-loading
/// helpers.  Copying only the harmless conversion/iteration functions is more
/// restrictive than using a metatable fallback to the global table.  Library
/// tables are shallow-copied as well, so a mod cannot monkey-patch the tables
/// kept by the host state (the state is short-lived, but this is cheap).
fn make_environment(lua: &Lua, workshop_id: &str) -> mlua::Result<Table> {
    let globals = lua.globals();
    let environment = lua.create_table()?;

    // These are the base operations used by real metadata files for simple
    // conditional defaults and table construction.  Deliberately omitted are
    // dofile/loadfile/loadstring/require, raw global access, and all process or
    // filesystem APIs.
    for name in [
        "assert", "error", "ipairs", "next", "pairs", "pcall", "select", "tonumber",
        "tostring", "type", "unpack", "xpcall",
    ] {
        let value: Value = globals.get(name)?;
        if !value.is_nil() {
            environment.set(name, value)?;
        }
    }

    for name in ["math", "string", "table"] {
        let source: Table = globals.get(name)?;
        let copy = lua.create_table()?;
        for pair in source.pairs::<Value, Value>() {
            let (key, value) = pair?;
            copy.raw_set(key, value)?;
        }
        environment.set(name, copy)?;
    }

    // A few mods call print while constructing metadata.  Keep it harmless and
    // avoid routing workshop text into the host process's stdout.
    environment.set(
        "print",
        lua.create_function(|_, _: mlua::MultiValue| Ok(()))?,
    )?;

    // Some older modinfo files spell helper references as GLOBAL.foo.  Expose
    // an environment-local GLOBAL alias; it cannot reach the host globals or
    // any filesystem primitive, and writes remain local to this table.
    environment.set("GLOBAL", environment.clone())?;
    environment.set("locale", "zh")?;
    environment.set("folder_name", format!("workshop-{workshop_id}"))?;
    environment.set(
        "ChooseTranslationTable",
        lua.create_function(|_, table: Table| {
            for key in ["zh", "chs"] {
                let value: Value = table.get(key)?;
                if !value.is_nil() {
                    return Ok(value);
                }
            }
            let value: Value = table.raw_get(1)?;
            Ok(value)
        })?,
    )?;
    Ok(environment)
}

fn string_field(table: &Table, key: &str) -> Result<String, String> {
    let value: Value = table
        .get(key)
        .map_err(|error| format!("cannot read {key}: {error}"))?;
    match value {
        Value::Nil => Ok(String::new()),
        Value::String(value) => value
            .to_str()
            .map(|value| value.to_owned())
            .map_err(|error| format!("{key} is not valid UTF-8: {error}")),
        Value::Integer(value) => Ok(value.to_string()),
        Value::Number(value) if value.is_finite() => Ok(value.to_string()),
        other => Err(format!("{key} must be a string, got {}", value_kind(&other))),
    }
}

fn integer_field(table: &Table, key: &str) -> Result<i32, String> {
    let value: Value = table
        .get(key)
        .map_err(|error| format!("cannot read {key}: {error}"))?;
    match value {
        Value::Nil => Ok(0),
        Value::Integer(value) => i32::try_from(value)
            .map_err(|_| format!("{key} is outside the i32 range: {value}")),
        Value::Number(value) if value.is_finite() && value.fract() == 0.0 => {
            if value < i32::MIN as f64 || value > i32::MAX as f64 {
                Err(format!("{key} is outside the i32 range: {value}"))
            } else {
                Ok(value as i32)
            }
        }
        other => Err(format!("{key} must be an integer, got {}", value_kind(&other))),
    }
}

fn bool_field(table: &Table, key: &str) -> Result<bool, String> {
    let value: Value = table
        .get(key)
        .map_err(|error| format!("cannot read {key}: {error}"))?;
    match value {
        Value::Nil => Ok(false),
        Value::Boolean(value) => Ok(value),
        other => Err(format!("{key} must be a boolean, got {}", value_kind(&other))),
    }
}

fn extract_configuration_defaults(table: &Table) -> Result<FxHashMap<String, JsonValue>, String> {
    let Some(options) = table
        .get::<Option<Table>>("configuration_options")
        .map_err(|error| format!("cannot read configuration_options: {error}"))?
    else {
        return Ok(FxHashMap::default());
    };

    let mut defaults = FxHashMap::default();
    for entry in options.sequence_values::<Table>() {
        let entry = entry.map_err(|error| format!("invalid configuration option: {error}"))?;
        let Some(name) = entry
            .get::<Option<String>>("name")
            .map_err(|error| format!("cannot read configuration option name: {error}"))?
        else {
            continue;
        };
        let value: Value = entry
            .get("default")
            .map_err(|error| format!("cannot read default for {name}: {error}"))?;
        if let Some(value) = primitive_json_value(value) {
            defaults.insert(name, value);
        }
    }
    Ok(defaults)
}

fn primitive_json_value(value: Value) -> Option<JsonValue> {
    match value {
        Value::Nil => None,
        Value::Boolean(value) => Some(JsonValue::Bool(value)),
        Value::Integer(value) => Some(JsonValue::Number(Number::from(value))),
        Value::Number(value) if value.is_finite() => {
            Number::from_f64(value).map(JsonValue::Number)
        }
        Value::String(value) => value.to_str().ok().map(|value| JsonValue::String(value.to_string())),
        _ => None,
    }
}

fn value_kind(value: &Value) -> &'static str {
    match value {
        Value::Nil => "nil",
        Value::Boolean(_) => "boolean",
        Value::LightUserData(_) => "lightuserdata",
        Value::Integer(_) => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Table(_) => "table",
        Value::Function(_) => "function",
        Value::Thread(_) => "thread",
        Value::UserData(_) => "userdata",
        Value::Error(_) => "error",
        #[allow(unreachable_patterns)]
        _ => "value",
    }
}
