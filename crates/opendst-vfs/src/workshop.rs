// License: LicenseRef-Freeware-Non-Commercial

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{is_within_root, DstInstallation, VfsError};

/// Maximum bytes read from a single `modinfo.lua` file (2 MiB).
pub const MAX_MODINFO_BYTES: usize = 2 * 1024 * 1024;

const WORKSHOP_APP_ID: &str = "322330";
const ASSET_DIR_NAMES: &[&str] = &[
    "images",
    "anim",
    "sound",
    "bigportraits",
    "fonts",
    "shaders",
];

/// Parsed top-level metadata extracted from a mod's `modinfo.lua` without executing Lua.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ParsedModInfo {
    pub name: Option<String>,
    pub author: Option<String>,
    pub version: Option<String>,
    pub api_version: Option<u32>,
    pub api_version_dst: Option<u32>,
    pub dst_compatible: Option<bool>,
    pub client_only_mod: Option<bool>,
    pub all_clients_require_mod: Option<bool>,
    pub priority: Option<f64>,
}

/// Discovered Steam Workshop mod directory and its parsed read-only metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkshopModInfo {
    pub workshop_id: String,
    pub mod_dir_name: String,
    pub root_path: PathBuf,
    pub name: String,
    pub author: String,
    pub version: String,
    pub api_version: Option<u32>,
    pub dst_compatible: bool,
    pub client_only_mod: bool,
    pub all_clients_require_mod: bool,
    pub priority: f64,
    pub has_modmain: bool,
    pub has_modworldgenmain: bool,
    pub has_scripts_dir: bool,
    pub asset_files_count: usize,
}

/// Registry of scanned Steam Workshop mods sorted deterministically by `(priority desc, workshop_id asc)`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkshopModRegistry {
    workshop_root: PathBuf,
    mods: Vec<WorkshopModInfo>,
}

impl WorkshopModRegistry {
    /// Enumerates `workshop-<id>` and numeric `<id>` mod directories directly under `workshop_root`,
    /// enforces root containment against escaping symlinks, parses `modinfo.lua` safely, and sorts
    /// deterministically by `(priority desc, workshop_id asc)`.
    pub fn scan(workshop_root: &Path) -> Result<Self, VfsError> {
        if !workshop_root.is_dir() {
            return Err(VfsError::NotFound(workshop_root.display().to_string()));
        }
        let canon_root = fs::canonicalize(workshop_root)?;
        let mut mods = Vec::new();
        let mut seen_ids = std::collections::HashSet::new();

        for entry_res in fs::read_dir(&canon_root)? {
            let entry = entry_res?;
            let path = entry.path();
            if !path.is_dir() || !is_within_root(&canon_root, &path) {
                continue;
            }
            let dir_name = entry.file_name().to_string_lossy().into_owned();
            let Some(workshop_id) = extract_workshop_id(&dir_name) else {
                continue;
            };
            if !seen_ids.insert(workshop_id.to_owned()) {
                return Err(VfsError::Io(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("duplicate canonical workshop mod id '{workshop_id}' ({dir_name})"),
                )));
            }
            let canon_mod_root = match fs::canonicalize(&path) {
                Ok(p) if p.starts_with(&canon_root) && p.is_dir() => p,
                _ => continue,
            };
            let modinfo_path = canon_mod_root.join("modinfo.lua");
            if !modinfo_path.is_file() || !is_within_root(&canon_mod_root, &modinfo_path) {
                continue;
            }
            let raw = match read_file_capped(&modinfo_path, MAX_MODINFO_BYTES) {
                Ok(bytes) => bytes,
                Err(_) => continue,
            };
            let parsed = parse_modinfo_metadata(&raw);
            let name = parsed
                .name
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| dir_name.clone());
            let priority = parsed
                .priority
                .filter(|p| p.is_finite())
                .unwrap_or(0.0);
            let modmain = canon_mod_root.join("modmain.lua");
            let modworldgenmain = canon_mod_root.join("modworldgenmain.lua");
            let scripts_dir = canon_mod_root.join("scripts");

            mods.push(WorkshopModInfo {
                workshop_id: workshop_id.to_owned(),
                mod_dir_name: dir_name,
                name,
                author: parsed.author.unwrap_or_default(),
                version: parsed.version.unwrap_or_default(),
                api_version: parsed.api_version_dst.or(parsed.api_version),
                dst_compatible: parsed.dst_compatible.unwrap_or(false),
                client_only_mod: parsed.client_only_mod.unwrap_or(false),
                all_clients_require_mod: parsed.all_clients_require_mod.unwrap_or(false),
                priority,
                has_modmain: modmain.is_file() && is_within_root(&canon_mod_root, &modmain),
                has_modworldgenmain: modworldgenmain.is_file()
                    && is_within_root(&canon_mod_root, &modworldgenmain),
                has_scripts_dir: scripts_dir.is_dir()
                    && is_within_root(&canon_mod_root, &scripts_dir),
                asset_files_count: count_asset_files(&canon_mod_root),
                root_path: canon_mod_root,
            });
        }

        mods.sort_by(|a, b| {
            b.priority
                .total_cmp(&a.priority)
                .then_with(|| a.workshop_id.cmp(&b.workshop_id))
        });

        Ok(Self {
            workshop_root: canon_root,
            mods,
        })
    }

    pub fn workshop_root(&self) -> &Path {
        &self.workshop_root
    }

    pub fn mods(&self) -> &[WorkshopModInfo] {
        &self.mods
    }

    /// Finds a scanned mod by numeric ID or `workshop-<id>`.
    pub fn find_by_id(&self, id: &str) -> Option<&WorkshopModInfo> {
        let needle = id.strip_prefix("workshop-").unwrap_or(id);
        self.mods.iter().find(|m| m.workshop_id == needle)
    }

    /// Finds all scanned mods whose display name contains `needle` (case-insensitive).
    pub fn find_by_name_contains(&self, needle: &str) -> Vec<&WorkshopModInfo> {
        if needle.is_empty() {
            return self.mods.iter().collect();
        }
        let lower = needle.to_lowercase();
        self.mods
            .iter()
            .filter(|m| m.name.to_lowercase().contains(&lower))
            .collect()
    }
}

/// Locates `steamapps/workshop/content/322330` relative to `install.root`,
/// honoring the optional `OPENDST_WORKSHOP_DIR` environment variable override.
pub fn discover_workshop_root(install: &DstInstallation) -> Option<PathBuf> {
    if let Some(override_dir) = std::env::var_os("OPENDST_WORKSHOP_DIR") {
        if !override_dir.is_empty() {
            let p = PathBuf::from(override_dir);
            return p.is_dir().then_some(p);
        }
    }

    let suffix = Path::new("workshop").join("content").join(WORKSHOP_APP_ID);
    if let Some(steamapps) = install.root.parent().and_then(Path::parent) {
        let candidate = steamapps.join(&suffix);
        if candidate.is_dir() {
            return Some(candidate);
        }
    }
    if let Ok(canon_root) = fs::canonicalize(&install.root) {
        if let Some(steamapps) = canon_root.parent().and_then(Path::parent) {
            let candidate = steamapps.join(&suffix);
            if candidate.is_dir() {
                return Some(candidate);
            }
        }
    }
    None
}

fn extract_workshop_id(dir_name: &str) -> Option<&str> {
    let raw = dir_name.strip_prefix("workshop-").unwrap_or(dir_name);
    if !raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit()) {
        Some(raw)
    } else {
        None
    }
}

fn read_file_capped(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let file = File::open(path)?;
    let mut buf = Vec::new();
    file.take(limit as u64).read_to_end(&mut buf)?;
    Ok(buf)
}

fn count_asset_files(mod_root: &Path) -> usize {
    let mut count = 0usize;
    for dir_name in ASSET_DIR_NAMES {
        let base = mod_root.join(dir_name);
        if !base.is_dir() || !is_within_root(mod_root, &base) {
            continue;
        }
        let mut stack = vec![base];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                // Skip symlinks explicitly to prevent cycles or escapes during asset counting.
                if ft.is_symlink() {
                    continue;
                }
                if ft.is_file() {
                    count += 1;
                } else if ft.is_dir() {
                    stack.push(entry.path());
                }
            }
        }
    }
    count
}

/// Safely extracts top-level `modinfo.lua` fields in pure Rust without executing any Lua code.
/// Caps input at [`MAX_MODINFO_BYTES`] (2 MiB) and never panics on invalid UTF-8 / Latin-1 bytes.
pub fn parse_modinfo_metadata(src: &[u8]) -> ParsedModInfo {
    let mut slice = &src[..src.len().min(MAX_MODINFO_BYTES)];
    if slice.starts_with(b"\xef\xbb\xbf") {
        slice = &slice[3..];
    }
    let text = decode_lua_bytes(slice);
    let tokens = tokenize(&text);

    let mut info = ParsedModInfo::default();
    let mut block_stack: Vec<BlockKind> = Vec::new();
    let mut brace_depth = 0usize;
    let mut paren_depth = 0usize;
    let mut i = 0usize;

    while i < tokens.len() {
        let tok = &tokens[i];
        match tok {
            Token::LBrace => {
                brace_depth += 1;
                i += 1;
            }
            Token::RBrace => {
                brace_depth = brace_depth.saturating_sub(1);
                i += 1;
            }
            Token::LParen => {
                paren_depth += 1;
                i += 1;
            }
            Token::RParen => {
                paren_depth = paren_depth.saturating_sub(1);
                i += 1;
            }
            Token::Ident(kw) => match kw.as_str() {
                "function" => {
                    block_stack.push(BlockKind::Function);
                    i += 1;
                }
                "if" => {
                    block_stack.push(BlockKind::Conditional);
                    i += 1;
                }
                "for" | "while" => {
                    block_stack.push(BlockKind::ExpectDo);
                    i += 1;
                }
                "do" => {
                    if let Some(BlockKind::ExpectDo) = block_stack.last_mut() {
                        *block_stack.last_mut().unwrap() = BlockKind::Loop;
                    } else {
                        block_stack.push(BlockKind::Loop);
                    }
                    i += 1;
                }
                "repeat" => {
                    block_stack.push(BlockKind::Repeat);
                    i += 1;
                }
                "until" => {
                    while let Some(kind) = block_stack.pop() {
                        if kind == BlockKind::Repeat {
                            break;
                        }
                    }
                    i += 1;
                }
                "end" => {
                    block_stack.pop();
                    i += 1;
                }
                "local" => {
                    i += 1;
                    // Leave `local function ...` for the next iteration so `function` pushes depth.
                    if matches!(tokens.get(i), Some(Token::Ident(s)) if s == "function") {
                        continue;
                    }
                    // Consume strictly comma-separated `local a, b [= ...]` declarations so an
                    // uninitialized `local label` on one line never swallows `name = "..."` next.
                    while i < tokens.len() {
                        match &tokens[i] {
                            Token::Ident(_) => {
                                i += 1;
                                match tokens.get(i) {
                                    Some(Token::Comma) => {
                                        i += 1;
                                    }
                                    Some(Token::Eq) => {
                                        i += 1;
                                        break;
                                    }
                                    _ => break,
                                }
                            }
                            _ => break,
                        }
                    }
                }
                field_name
                    if brace_depth == 0
                        && paren_depth == 0
                        && !block_stack.contains(&BlockKind::Function)
                        && matches!(tokens.get(i + 1), Some(Token::Eq))
                        && !is_member_prefix(i.checked_sub(1).and_then(|p| tokens.get(p))) =>
                {
                    let in_conditional = block_stack.contains(&BlockKind::Conditional);
                    let rhs_start = i + 2;
                    let consumed = apply_assignment(
                        &mut info,
                        field_name,
                        &tokens[rhs_start..],
                        in_conditional,
                    );
                    i = rhs_start + consumed;
                }
                _ => i += 1,
            },
            _ => i += 1,
        }
    }

    info
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockKind {
    Function,
    Conditional,
    ExpectDo,
    Loop,
    Repeat,
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Ident(String),
    Str(String),
    Number(f64),
    Eq,
    LParen,
    RParen,
    Comma,
    Semi,
    DotDot,
    Dot,
    Colon,
    LBrace,
    RBrace,
    Minus,
    Plus,
    Other,
}

fn is_member_prefix(prev: Option<&Token>) -> bool {
    matches!(prev, Some(Token::Dot | Token::Colon))
}

fn apply_assignment(
    info: &mut ParsedModInfo,
    field: &str,
    rhs: &[Token],
    in_conditional: bool,
) -> usize {
    match field {
        "name" => assign_str(&mut info.name, rhs, in_conditional),
        "author" => assign_str(&mut info.author, rhs, in_conditional),
        "version" => assign_str(&mut info.version, rhs, in_conditional),
        "api_version" => assign_u32(&mut info.api_version, rhs, in_conditional),
        "api_version_dst" => assign_u32(&mut info.api_version_dst, rhs, in_conditional),
        "dst_compatible" => assign_bool(&mut info.dst_compatible, rhs, in_conditional),
        "client_only_mod" => assign_bool(&mut info.client_only_mod, rhs, in_conditional),
        "all_clients_require_mod" => {
            assign_bool(&mut info.all_clients_require_mod, rhs, in_conditional)
        }
        "priority" => assign_f64(&mut info.priority, rhs, in_conditional),
        _ => 0,
    }
}

fn assign_str(slot: &mut Option<String>, rhs: &[Token], in_conditional: bool) -> usize {
    let Some((val, used)) = parse_string_expr(rhs) else {
        return 0;
    };
    if !in_conditional || slot.is_none() {
        *slot = Some(val);
    }
    used
}

fn assign_bool(slot: &mut Option<bool>, rhs: &[Token], in_conditional: bool) -> usize {
    let Some((val, used)) = parse_bool_expr(rhs) else {
        return 0;
    };
    if !in_conditional || slot.is_none() {
        *slot = Some(val);
    }
    used
}

fn assign_f64(slot: &mut Option<f64>, rhs: &[Token], in_conditional: bool) -> usize {
    let Some((val, used)) = parse_number_expr(rhs) else {
        return 0;
    };
    if val.is_finite() && (!in_conditional || slot.is_none()) {
        *slot = Some(val);
    }
    used
}

fn assign_u32(slot: &mut Option<u32>, rhs: &[Token], in_conditional: bool) -> usize {
    let Some((val, used)) = parse_number_expr(rhs) else {
        return 0;
    };
    if val.is_finite()
        && val >= 0.0
        && val.fract() == 0.0
        && val <= u32::MAX as f64
        && (!in_conditional || slot.is_none())
    {
        *slot = Some(val as u32);
    }
    used
}

fn parse_string_expr(rhs: &[Token]) -> Option<(String, usize)> {
    match rhs.first()? {
        Token::Str(first) => {
            let mut out = first.clone();
            let mut idx = 1usize;
            while matches!(rhs.get(idx), Some(Token::DotDot)) {
                if let Some(Token::Str(next)) = rhs.get(idx + 1) {
                    out.push_str(next);
                    idx += 2;
                } else {
                    break;
                }
            }
            Some((out, idx))
        }
        // Helper call like `en_zh("Combined Status", "...")` -> take first string literal arg.
        Token::Ident(_) if matches!(rhs.get(1), Some(Token::LParen)) => {
            if let Some(Token::Str(arg)) = rhs.get(2) {
                Some((arg.clone(), 3))
            } else {
                None
            }
        }
        // Ternary like `L and "Show Me (New)" or "Show Me (...)"` -> take string after `and`.
        _ => {
            let mut idx = 0usize;
            while idx < rhs.len() && idx < 16 {
                match &rhs[idx] {
                    Token::Ident(kw) if kw == "and" => {
                        if let Some(Token::Str(s)) = rhs.get(idx + 1) {
                            return Some((s.clone(), idx + 2));
                        }
                        idx += 1;
                    }
                    Token::Semi | Token::Eq | Token::LBrace | Token::RBrace => break,
                    _ => idx += 1,
                }
            }
            None
        }
    }
}

fn parse_bool_expr(rhs: &[Token]) -> Option<(bool, usize)> {
    match rhs.first()? {
        Token::Ident(kw) if kw == "true" => Some((true, 1)),
        Token::Ident(kw) if kw == "false" => Some((false, 1)),
        _ => {
            let mut idx = 0usize;
            while idx < rhs.len() && idx < 16 {
                match &rhs[idx] {
                    Token::Ident(kw) if kw == "and" => match rhs.get(idx + 1) {
                        Some(Token::Ident(b)) if b == "true" => return Some((true, idx + 2)),
                        Some(Token::Ident(b)) if b == "false" => return Some((false, idx + 2)),
                        _ => idx += 1,
                    },
                    Token::Semi | Token::Eq | Token::LBrace | Token::RBrace => break,
                    _ => idx += 1,
                }
            }
            None
        }
    }
}

fn parse_number_expr(rhs: &[Token]) -> Option<(f64, usize)> {
    match rhs.first()? {
        Token::Number(n) => Some((*n, 1)),
        Token::Minus => match rhs.get(1) {
            Some(Token::Number(n)) => Some((-*n, 2)),
            _ => None,
        },
        Token::Plus => match rhs.get(1) {
            Some(Token::Number(n)) => Some((*n, 2)),
            _ => None,
        },
        _ => None,
    }
}

/// Decodes valid UTF-8 sequences verbatim and maps stray non-UTF-8 bytes (e.g. Latin-1) as U+00xx.
fn decode_lua_bytes(bytes: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_owned();
    }
    let mut out = String::with_capacity(bytes.len());
    let mut rest = bytes;
    while !rest.is_empty() {
        match std::str::from_utf8(rest) {
            Ok(valid) => {
                out.push_str(valid);
                break;
            }
            Err(err) => {
                let valid_up_to = err.valid_up_to();
                if valid_up_to > 0 {
                    // Safety: `from_utf8` verified `[..valid_up_to]` is valid UTF-8.
                    out.push_str(unsafe { std::str::from_utf8_unchecked(&rest[..valid_up_to]) });
                }
                let invalid_len = err.error_len().unwrap_or(1);
                for &b in &rest[valid_up_to..valid_up_to + invalid_len] {
                    out.push(b as char);
                }
                rest = &rest[valid_up_to + invalid_len..];
            }
        }
    }
    out
}

fn tokenize(text: &str) -> Vec<Token> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Comments: `--[=[...]=]` or `-- ... \n`
        if b == b'-' && bytes.get(i + 1) == Some(&b'-') {
            i += 2;
            if let Some(eq_count) = match_long_bracket_open(bytes, i) {
                i = skip_long_bracket_body(bytes, i, eq_count).1;
            } else {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            continue;
        }
        // Long bracket string: `[=[...]=]`
        if b == b'[' {
            if let Some(eq_count) = match_long_bracket_open(bytes, i) {
                let (content, next) = skip_long_bracket_body(bytes, i, eq_count);
                tokens.push(Token::Str(content.to_owned()));
                i = next;
                continue;
            }
            tokens.push(Token::Other);
            i += 1;
            continue;
        }
        // Short string literal: `'...'` or `"..."`
        if b == b'"' || b == b'\'' {
            let (s, next) = read_short_string(bytes, i, b);
            tokens.push(Token::Str(s));
            i = next;
            continue;
        }
        // Identifier or keyword (ASCII)
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            tokens.push(Token::Ident(text[start..i].to_owned()));
            continue;
        }
        // Number literal (integer, float, exponent, or hex `0x...`)
        if b.is_ascii_digit() {
            let (num, next) = read_number(text, i);
            if let Some(v) = num {
                tokens.push(Token::Number(v));
            } else {
                tokens.push(Token::Other);
            }
            i = next;
            continue;
        }
        // Multi-char punctuation & relational operators
        match b {
            b'=' => {
                if bytes.get(i + 1) == Some(&b'=') {
                    tokens.push(Token::Other);
                    i += 2;
                } else {
                    tokens.push(Token::Eq);
                    i += 1;
                }
            }
            b'~' | b'<' | b'>' => {
                tokens.push(Token::Other);
                if bytes.get(i + 1) == Some(&b'=') {
                    i += 2;
                } else {
                    i += 1;
                }
            }
            b'.' => {
                if bytes.get(i + 1) == Some(&b'.') {
                    if bytes.get(i + 2) == Some(&b'.') {
                        tokens.push(Token::Other);
                        i += 3;
                    } else {
                        tokens.push(Token::DotDot);
                        i += 2;
                    }
                } else {
                    tokens.push(Token::Dot);
                    i += 1;
                }
            }
            b'(' => {
                tokens.push(Token::LParen);
                i += 1;
            }
            b')' => {
                tokens.push(Token::RParen);
                i += 1;
            }
            b'{' => {
                tokens.push(Token::LBrace);
                i += 1;
            }
            b'}' => {
                tokens.push(Token::RBrace);
                i += 1;
            }
            b',' => {
                tokens.push(Token::Comma);
                i += 1;
            }
            b';' => {
                tokens.push(Token::Semi);
                i += 1;
            }
            b':' => {
                tokens.push(Token::Colon);
                i += 1;
            }
            b'-' => {
                tokens.push(Token::Minus);
                i += 1;
            }
            b'+' => {
                tokens.push(Token::Plus);
                i += 1;
            }
            _ => {
                // Advance one UTF-8 character safely (handles non-ASCII outside quotes/comments).
                let ch_len = text[i..].chars().next().map_or(1, char::len_utf8);
                tokens.push(Token::Other);
                i += ch_len;
            }
        }
    }

    tokens
}

fn match_long_bracket_open(bytes: &[u8], start: usize) -> Option<usize> {
    if bytes.get(start) != Some(&b'[') {
        return None;
    }
    let mut eq = 0usize;
    let mut i = start + 1;
    while bytes.get(i) == Some(&b'=') {
        eq += 1;
        i += 1;
    }
    (bytes.get(i) == Some(&b'[')).then_some(eq)
}

fn skip_long_bracket_body(bytes: &[u8], start: usize, eq_count: usize) -> (&str, usize) {
    let mut body_start = start + 2 + eq_count;
    if bytes.get(body_start) == Some(&b'\r') && bytes.get(body_start + 1) == Some(&b'\n') {
        body_start += 2;
    } else if bytes.get(body_start) == Some(&b'\n') {
        body_start += 1;
    }
    let mut i = body_start;
    while i < bytes.len() {
        if bytes[i] == b']' {
            let mut j = i + 1;
            let mut matched = 0usize;
            while matched < eq_count && bytes.get(j) == Some(&b'=') {
                matched += 1;
                j += 1;
            }
            if matched == eq_count && bytes.get(j) == Some(&b']') {
                let slice = &bytes[body_start..i];
                let text = std::str::from_utf8(slice).unwrap_or("");
                return (text, j + 1);
            }
        }
        i += 1;
    }
    let slice = &bytes[body_start..];
    let text = std::str::from_utf8(slice).unwrap_or("");
    (text, bytes.len())
}

fn read_short_string(bytes: &[u8], start: usize, quote: u8) -> (String, usize) {
    let mut raw = Vec::new();
    let mut i = start + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b == quote {
            return (decode_lua_bytes(&raw), i + 1);
        }
        if b == b'\n' || b == b'\r' {
            // Unclosed short string terminates at end of line without panicking.
            return (decode_lua_bytes(&raw), i);
        }
        if b == b'\\' {
            i += 1;
            let Some(&esc) = bytes.get(i) else {
                break;
            };
            match esc {
                b'n' => {
                    raw.push(b'\n');
                    i += 1;
                }
                b'r' => {
                    raw.push(b'\r');
                    i += 1;
                }
                b't' => {
                    raw.push(b'\t');
                    i += 1;
                }
                b'a' => {
                    raw.push(0x07);
                    i += 1;
                }
                b'b' => {
                    raw.push(0x08);
                    i += 1;
                }
                b'f' => {
                    raw.push(0x0c);
                    i += 1;
                }
                b'v' => {
                    raw.push(0x0b);
                    i += 1;
                }
                b'\\' | b'"' | b'\'' => {
                    raw.push(esc);
                    i += 1;
                }
                b'\n' => {
                    raw.push(b'\n');
                    i += 1;
                }
                b'\r' => {
                    raw.push(b'\n');
                    i += 1;
                    if bytes.get(i) == Some(&b'\n') {
                        i += 1;
                    }
                }
                b'z' => {
                    i += 1;
                    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                        i += 1;
                    }
                }
                b'x' => {
                    if let (Some(&h1), Some(&h2)) = (bytes.get(i + 1), bytes.get(i + 2)) {
                        if let (Some(d1), Some(d2)) = (hex_val(h1), hex_val(h2)) {
                            raw.push((d1 << 4) | d2);
                            i += 3;
                            continue;
                        }
                    }
                    raw.push(b'x');
                    i += 1;
                }
                b'0'..=b'9' => {
                    let mut val = (esc - b'0') as u32;
                    i += 1;
                    for _ in 0..2 {
                        if let Some(&d) = bytes.get(i).filter(|c| c.is_ascii_digit()) {
                            val = val * 10 + (d - b'0') as u32;
                            i += 1;
                        } else {
                            break;
                        }
                    }
                    raw.push((val.min(255)) as u8);
                }
                other => {
                    raw.push(other);
                    i += 1;
                }
            }
            continue;
        }
        raw.push(b);
        i += 1;
    }
    (decode_lua_bytes(&raw), i)
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn read_number(text: &str, start: usize) -> (Option<f64>, usize) {
    let bytes = text.as_bytes();
    let mut i = start;
    if bytes[i] == b'0' && matches!(bytes.get(i + 1), Some(b'x' | b'X')) {
        i += 2;
        let hex_start = i;
        while i < bytes.len() && bytes[i].is_ascii_hexdigit() {
            i += 1;
        }
        let val = u64::from_str_radix(&text[hex_start..i], 16)
            .ok()
            .map(|n| n as f64);
        return (val, i);
    }
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if bytes.get(i) == Some(&b'.') && bytes.get(i + 1) != Some(&b'.') {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        let mut j = i + 1;
        if matches!(bytes.get(j), Some(b'+' | b'-')) {
            j += 1;
        }
        if bytes.get(j).is_some_and(u8::is_ascii_digit) {
            i = j;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
        }
    }
    (text[start..i].parse::<f64>().ok(), i)
}

#[cfg(test)]
mod r3_tests {
    use super::*;

    #[test]
    fn uninitialized_local_does_not_swallow_next_top_level_field() {
        let src = b"local label\nname = \"Forest\"\nlocal a, b\nauthor = \"Klei\"\npriority = 7\n";
        let parsed = parse_modinfo_metadata(src);
        assert_eq!(parsed.name.as_deref(), Some("Forest"));
        assert_eq!(parsed.author.as_deref(), Some("Klei"));
        assert_eq!(parsed.priority, Some(7.0));
    }

    #[test]
    fn registry_rejects_duplicate_canonical_workshop_ids() {
        let tmp = std::env::temp_dir().join(format!(
            "opendst_ws_dup_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("12345")).unwrap();
        fs::create_dir_all(tmp.join("workshop-12345")).unwrap();
        fs::write(tmp.join("12345/modinfo.lua"), b"name = 'A'").unwrap();
        fs::write(tmp.join("workshop-12345/modinfo.lua"), b"name = 'B'").unwrap();
        let err = WorkshopModRegistry::scan(&tmp).unwrap_err();
        assert!(err.to_string().contains("duplicate canonical workshop mod id"), "{err}");
        let _ = fs::remove_dir_all(&tmp);
    }
}
