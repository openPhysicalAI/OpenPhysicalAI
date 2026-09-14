//! Bounded inspection of authored USDA text, not OpenUSD composition or rendering.
//! No resolver, Python, archive extraction, user code, or external asset request is used.
use super::*;
use dataset_preview::ObjectRequest;

const MAX_BYTES: usize = 512 * 1024;
const MAX_TOKENS: usize = 65_536;
const MAX_LITERAL: usize = 8_192;
const MAX_DEPTH: usize = 128;
const MAX_PRIMS: usize = 256;
const MAX_DEPENDENCIES: usize = 128;

const LIMITATIONS: [&str; 4] = [
    "Checks only the current USDA text level statement; it is not a complete OpenUSD syntax validation or grouped scene.",
    "Do not parse, download or execute references / payloads / subLayers/ asset expressions; depend on existence unverified.",
    "Do not expand variants, examples, inheritances or external layers; do not calculate transformations, grids, materials and physical properties.",
    "No 3D images or robots are generated; USDC / USDZ needs an openUSD operating environment to be isolated.",
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind<'a> {
    Word(&'a str),
    Quoted(&'a str),
    Asset(&'a str),
    ScenePath,
    Symbol(u8),
}

#[derive(Clone, Copy, Debug)]
struct Token<'a> {
    kind: Kind<'a>,
    line: usize,
}

#[derive(Debug)]
struct ScanError {
    message: &'static str,
    line: usize,
    limited: bool,
}

fn issue(message: &'static str, line: usize, limited: bool) -> ScanError {
    ScanError {
        message,
        line,
        limited,
    }
}

fn symbol(byte: u8) -> bool {
    b"{}()[]=,;:".contains(&byte)
}

/// Delimited values are a single token: keywords and punctuation inside them can
/// never create prims or dependency entries. This deliberately does not evaluate
/// escapes or asset expressions; returned strings are authored literal contents.
fn lex(source: &str) -> Result<Vec<Token<'_>>, ScanError> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut pos = 0;
    let mut line = 1;
    while pos < bytes.len() {
        let byte = bytes[pos];
        if byte.is_ascii_whitespace() {
            line += usize::from(byte == b'\n');
            pos += 1;
            continue;
        }
        if byte == b'#' || bytes[pos..].starts_with(b"//") {
            while pos < bytes.len() && bytes[pos] != b'\n' {
                pos += 1;
            }
            continue;
        }
        if bytes[pos..].starts_with(b"/*") {
            let start_line = line;
            pos += 2;
            while pos < bytes.len() && !bytes[pos..].starts_with(b"*/") {
                line += usize::from(bytes[pos] == b'\n');
                pos += 1;
            }
            if pos == bytes.len() {
                return Err(issue("Comment not closed", start_line, false));
            }
            pos += 2;
            continue;
        }
        if tokens.len() == MAX_TOKENS {
            return Err(issue(
                "The syntax exceeding the read-only check limit",
                line,
                true,
            ));
        }
        let start_line = line;
        let kind = if matches!(byte, b'\'' | b'"' | b'@' | b'<') {
            let end = if byte == b'<' { b'>' } else { byte };
            let triple = byte != b'<' && bytes[pos..].starts_with(&[byte, byte, byte]);
            let width = if triple { 3 } else { 1 };
            pos += width;
            let start = pos;
            loop {
                if pos >= bytes.len() {
                    return Err(issue(
                        "Unclosed string, asset path, or scene path",
                        start_line,
                        false,
                    ));
                }
                if pos - start > MAX_LITERAL {
                    return Err(issue(
                        "A text value exceeds the 8 KiB inspection limit",
                        start_line,
                        true,
                    ));
                }
                if bytes[pos] == end && (!triple || bytes[pos..].starts_with(&[end, end, end])) {
                    break;
                }
                if bytes[pos] == b'\\' {
                    pos += 1;
                    if pos >= bytes.len() {
                        return Err(issue("Incomplete escape sequence", start_line, false));
                    }
                }
                line += usize::from(bytes[pos] == b'\n');
                pos += 1;
            }
            let value = &source[start..pos];
            pos += width;
            match byte {
                b'@' => Kind::Asset(value),
                b'<' => Kind::ScenePath,
                _ => Kind::Quoted(value),
            }
        } else if symbol(byte) {
            pos += 1;
            Kind::Symbol(byte)
        } else {
            let start = pos;
            while pos < bytes.len()
                && !bytes[pos].is_ascii_whitespace()
                && !symbol(bytes[pos])
                && !matches!(bytes[pos], b'\'' | b'"' | b'@' | b'<' | b'#')
                && !bytes[pos..].starts_with(b"//")
                && !bytes[pos..].starts_with(b"/*")
            {
                pos += 1;
                if pos - start > MAX_LITERAL {
                    return Err(issue(
                        "Single word method exceeding check limit",
                        start_line,
                        true,
                    ));
                }
            }
            Kind::Word(&source[start..pos])
        };
        tokens.push(Token {
            kind,
            line: start_line,
        });
    }
    Ok(tokens)
}

/// Linear delimiter matching also bounds nesting before any structural inspection.
fn pairs(tokens: &[Token<'_>]) -> Result<Vec<usize>, ScanError> {
    let mut stack = Vec::new();
    let mut matching = vec![usize::MAX; tokens.len()];
    for (index, token) in tokens.iter().enumerate() {
        match token.kind {
            Kind::Symbol(open @ (b'{' | b'(' | b'[')) => {
                if stack.len() == MAX_DEPTH {
                    return Err(issue(
                        "Embedded over the 128-story check limit",
                        token.line,
                        true,
                    ));
                }
                stack.push((index, open));
            }
            Kind::Symbol(close @ (b'}' | b')' | b']')) => {
                let Some((start, open)) = stack.pop() else {
                    return Err(issue("Exists unmatched closed brackets", token.line, false));
                };
                if !matches!((open, close), (b'{', b'}') | (b'(', b')') | (b'[', b']')) {
                    return Err(issue("Bracket type does not match", token.line, false));
                }
                matching[start] = index;
                matching[index] = start;
            }
            _ => {}
        }
    }
    if let Some((index, _)) = stack.last() {
        return Err(issue(
            "Exists unclosed brackets",
            tokens[*index].line,
            false,
        ));
    }
    Ok(matching)
}

fn format(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"PXR-USDC") {
        return "usdc";
    }
    if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") {
        return "usdz_candidate";
    }
    let header = b"#usda 1.0";
    if bytes.starts_with(header) && bytes.get(header.len()).is_none_or(u8::is_ascii_whitespace) {
        return "usda";
    }
    "unknown"
}

fn base_result(format: &str, size: u64) -> Value {
    json!({
        "pluginId":"builtin.usd", "status":"inspected", "format":format,
        "readOnly":true, "composed":false, "rendered":false, "semanticsVerified":false,
        "sourceSizeBytes":size, "valueEncoding":"authored_literal",
        "summary":{"primCount":0,"dependencyCount":0,"complete":false},
        "metadata":{}, "prims":[], "dependencies":[], "warnings":[], "limitations":LIMITATIONS,
        "limits":{"bytes":MAX_BYTES,"tokens":MAX_TOKENS,"nesting":MAX_DEPTH,"prims":MAX_PRIMS,"dependencies":MAX_DEPENDENCIES}
    })
}

fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value.chars().all(|c| c.is_alphanumeric() || c == '_')
        && value.chars().next().is_some_and(|c| !c.is_ascii_digit())
}

fn scalar(token: &Token<'_>) -> Option<Value> {
    match token.kind {
        Kind::Quoted(value) if value.len() <= 2048 => Some(json!(value)),
        Kind::Word("true") => Some(json!(true)),
        Kind::Word("false") => Some(json!(false)),
        Kind::Word(value) => value
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| json!(v)),
        _ => None,
    }
}

fn layer_metadata(tokens: &[Token<'_>], matching: &[usize]) -> Map<String, Value> {
    let mut result = Map::new();
    if tokens.first().is_none_or(|t| t.kind != Kind::Symbol(b'(')) {
        return result;
    }
    let end = matching[0];
    let mut i = 1;
    while i < end {
        if let Kind::Symbol(b'(' | b'[' | b'{') = tokens[i].kind {
            i = matching[i] + 1;
            continue;
        }
        if let Kind::Word(
            name @ ("defaultPrim" | "upAxis" | "metersPerUnit" | "startTimeCode" | "endTimeCode"
            | "framesPerSecond" | "timeCodesPerSecond"),
        ) = tokens[i].kind
        {
            if i + 2 < end && tokens[i + 1].kind == Kind::Symbol(b'=') {
                if let Some(value) = scalar(&tokens[i + 2]) {
                    result.insert(name.to_string(), value);
                }
                i += 3;
                continue;
            }
        }
        i += 1;
    }
    result
}

fn asset_kind(tokens: &[Token<'_>], index: usize) -> &'static str {
    // Report likely authored use only, never a resolved dependency graph.
    for pos in (index.saturating_sub(128)..index).rev() {
        match tokens[pos].kind {
            Kind::Symbol(b'=') => {
                return match pos.checked_sub(1).map(|p| tokens[p].kind) {
                    Some(Kind::Word("references")) => "references",
                    Some(Kind::Word("payload")) => "payload",
                    Some(Kind::Word("subLayers")) => "subLayers",
                    _ => "asset_literal",
                };
            }
            Kind::Symbol(b'{' | b'}' | b';') => break,
            _ => {}
        }
    }
    "asset_literal"
}

fn asset_class(value: &str) -> &'static str {
    if value.is_empty() {
        "empty"
    } else if value.contains('`') || value.contains("${") {
        "expression"
    } else if value.starts_with('/')
        || value.starts_with('\\')
        || (value.len() > 1 && value.as_bytes()[1] == b':')
    {
        "absolute_path"
    } else if value.contains("://") {
        "external_uri"
    } else if value.split('/').any(|part| part == "..") {
        "relative_parent"
    } else {
        "relative"
    }
}

fn text_inspection(source: &str, result: &mut Value) -> Result<(), ScanError> {
    let tokens = lex(source)?;
    let matching = pairs(&tokens)?;
    let mut dependencies = Vec::new();
    let mut dependency_count = 0;
    let mut limited = false;
    for (index, token) in tokens.iter().enumerate() {
        if let Kind::Asset(asset) = token.kind {
            dependency_count += 1;
            if dependencies.len() == MAX_DEPENDENCIES || asset.len() > 2048 {
                limited = true;
                continue;
            }
            dependencies.push(json!({"assetPath":asset,"kind":asset_kind(&tokens,index),"classification":asset_class(asset),
                "line":token.line,"resolved":false,"access":"not_requested"}));
        }
    }
    let metadata = layer_metadata(&tokens, &matching);
    let mut prims = Vec::new();
    let mut scope: Vec<(usize, String)> = Vec::new();
    let mut variants = false;
    let mut skipped_declarations = false;
    let mut i = 0;
    while i < tokens.len() {
        while scope.last().is_some_and(|(end, _)| *end <= i) {
            scope.pop();
        }
        if tokens[i].kind == Kind::Word("variantSet") {
            variants = true;
        }
        let boundary = i == 0
            || (tokens[i].line > tokens[i - 1].line
                && !matches!(tokens[i - 1].kind, Kind::Symbol(b'=' | b',')))
            || matches!(tokens[i - 1].kind, Kind::Symbol(b'{' | b'}' | b';'));
        if boundary {
            if let Kind::Word(specifier @ ("def" | "over" | "class")) = tokens[i].kind {
                let mut cursor = i + 1;
                let type_name = if let Some(Token {
                    kind: Kind::Word(name),
                    ..
                }) = tokens.get(cursor)
                {
                    cursor += 1;
                    Some(*name)
                } else {
                    None
                };
                if let Some(Token {
                    kind: Kind::Quoted(name),
                    ..
                }) = tokens.get(cursor)
                {
                    cursor += 1;
                    if tokens
                        .get(cursor)
                        .is_some_and(|t| t.kind == Kind::Symbol(b'('))
                    {
                        cursor = matching[cursor] + 1;
                    }
                    if tokens
                        .get(cursor)
                        .is_some_and(|t| t.kind == Kind::Symbol(b'{'))
                    {
                        if !identifier(name) || type_name.is_some_and(|name| !identifier(name)) {
                            skipped_declarations = true;
                            i = matching[cursor] + 1;
                            continue;
                        }
                        let parent = scope.last().map(|(_, path)| path.as_str()).unwrap_or("");
                        let path = format!("{parent}/{name}");
                        if prims.len() == MAX_PRIMS || path.len() > 2048 {
                            limited = true;
                            break;
                        }
                        prims.push(json!({"path":path,"name":name,"typeName":type_name,"specifier":specifier,"line":tokens[i].line}));
                        scope.push((matching[cursor], path));
                        i = cursor + 1;
                        continue;
                    }
                }
                skipped_declarations = true;
            }
        }
        // Unknown blocks include attribute dictionaries and variant branches.
        // They must not be mistaken for ordinary parent/child prim declarations.
        if matches!(tokens[i].kind, Kind::Symbol(b'(' | b'[' | b'{')) {
            i = matching[i] + 1;
        } else {
            i += 1;
        }
    }
    let mut warnings =
        vec!["The availability or extension of references has not yet been verified, relying on the list of asset paths written only in the document.".to_string()];
    if variants {
        warnings.push("There is varantset; the branch of Prim is not active and does not represent the final scene structure.".into());
    }
    if skipped_declarations {
        warnings.push("There is a Prim declaration that is not supported by this static checker and it is not counted as an object.".into());
    }
    if limited {
        warnings.push("The result is the maximum number or length of the path, showing only a subset of the boundary.".into());
    }
    result["status"] = json!(if limited { "limited" } else { "inspected" });
    result["metadata"] = json!(metadata);
    result["summary"] = json!({"primCount":prims.len(),"dependencyCount":dependencies.len(),
        "authoredAssetLiteralCount":dependency_count,"complete":!limited && !variants && !skipped_declarations,
        "scope":"authored_nonvariant_prim_declarations","compositionVerified":false,"variantsOmitted":variants});
    result["prims"] = json!(prims);
    result["dependencies"] = json!(dependencies);
    result["warnings"] = json!(warnings);
    Ok(())
}

fn inspect_bytes(bytes: &[u8], source_size: u64) -> Value {
    let detected = format(bytes);
    let mut result = base_result(detected, source_size);
    if detected == "usdc" || detected == "usdz_candidate" {
        result["status"] = json!("needs_runtime");
        result["warnings"] = json!([if detected == "usdc" {
            "PXR-USDC binary header detected; no Crate content was deciphered, requiring an OpenUSD operating environment."
        } else {
            "ZIP container header detected, probably USDZ; unverified USDZ binding, depression or reading of package files."
        }]);
        return result;
    }
    if detected == "unknown" {
        result["status"] = json!("invalid");
        result["warnings"] = json!([
            "Content is not an identifiable USDA / USDC / ZIP container; it cannot be determined on the basis of an extension only."
        ]);
        return result;
    }
    if source_size > MAX_BYTES as u64
        || bytes.len() > MAX_BYTES
        || source_size != bytes.len() as u64
    {
        result["status"] = json!("limited");
        result["warnings"] = json!([
            "USDA exceeds the 512 KiB ceiling or object length change without structural checks; a boundary index is required Reader."
        ]);
        return result;
    }
    match std::str::from_utf8(bytes) {
        Ok(source) if !source.contains('\0') => {
            if let Err(error) = text_inspection(source, &mut result) {
                result["status"] = json!(if error.limited { "limited" } else { "invalid" });
                result["warnings"] = json!([format!("Line {}: {}", error.line, error.message)]);
            }
        }
        _ => {
            result["status"] = json!("invalid");
            result["warnings"] = json!(["USDA is not a valid UTF-8 text or contains NUL bytes."]);
        }
    }
    result
}

fn validate_key(key: &str) -> Result<(), ApiError> {
    dataset_preview::safe_relative(key)?;
    let name = key.to_ascii_lowercase();
    if ![".usd", ".usda", ".usdc", ".usdz"]
        .iter()
        .any(|suffix| name.ends_with(suffix))
    {
        return Err(ApiError::bad_request(
            "Please select a USD/ USDA/ USDC/USDZ file",
        ));
    }
    Ok(())
}

pub(crate) async fn inspect(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(request): Json<ObjectRequest>,
) -> Result<Json<Value>, ApiError> {
    let plugin = plugins::ensure_enabled(&state, "builtin.usd").await?;
    validate_key(&request.key)?;
    let (storage, key, file) = dataset_preview::resolve_object(&state, &id, &request).await?;
    let size = file["Size"].as_u64().ok_or_else(|| {
        ApiError::bad_request("Object length unknown, security check not possible")
    })?;
    let bytes = dataset_preview::get(
        &storage,
        &key,
        if size > MAX_BYTES as u64 {
            Some("0-63")
        } else {
            None
        },
    )
    .await?;
    if size > MAX_BYTES as u64 && bytes.len() > 64 {
        return Err(ApiError::bad_request(
            "Target service does not comply with restricted Renge reading, check stopped",
        ));
    }
    let mut result = inspect_bytes(&bytes, size);
    result["key"] = json!(request.key);
    result["etag"] = file["ETag"].clone();
    result["pluginVersion"] = plugin["version"].clone();
    result["pluginDigest"] = plugin["digest"].clone();
    Ok(Json(result))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(source: &str) -> Value {
        inspect_bytes(source.as_bytes(), source.len() as u64)
    }

    #[test]
    fn reads_authored_metadata_prims_and_unresolved_assets() {
        let result = check(
            r##"#usda 1.0
(
    defaultPrim = "World"
    metersPerUnit = 1
    upAxis = "Z"
    subLayers = [@./base.usda@]
)
def Xform "World" {
    def Xform "H1" (prepend references = @https://example.invalid/H1.usd@</H1>) {
        def Camera "Camera" {}
    }
    over "Floor" {}
}
"##,
        );
        assert_eq!(result["status"], "inspected");
        assert_eq!(result["metadata"]["upAxis"], "Z");
        assert_eq!(result["metadata"]["metersPerUnit"], 1.0);
        assert_eq!(result["prims"][2]["path"], "/World/H1/Camera");
        assert_eq!(result["prims"][3]["specifier"], "over");
        assert_eq!(result["summary"]["primCount"], 4);
        assert_eq!(result["dependencies"][0]["kind"], "subLayers");
        assert_eq!(result["dependencies"][1]["classification"], "external_uri");
        assert_eq!(result["dependencies"][1]["resolved"], false);
        assert_eq!(result["rendered"], false);
        assert_eq!(result["composed"], false);
    }

    #[test]
    fn comments_strings_dictionaries_and_variants_do_not_forge_prims() {
        let result = check(
            r##"#usda 1.0
# def Xform "Fake1" { references = @bad@ }
/* def Xform "Fake2" {} */
def Xform "Real" {
    string documentation = """def Xform "Fake3" { asset = @bad@ }"""
    string escaped = "\" def Xform \"Fake4\" {}"
    string single = 'def Xform "Fake5" {}'
    customData = { string def = "Fake6" }
    variantSet "shape" = { "a" { def Mesh "VariantMesh" {} } }
    def Camera "RealCamera" {}
}
"##,
        );
        assert_eq!(result["summary"]["primCount"], 2);
        assert_eq!(result["dependencies"], json!([]));
        assert_eq!(result["summary"]["variantsOmitted"], true);
        assert_eq!(result["summary"]["complete"], false);
        assert_eq!(result["prims"][1]["path"], "/Real/RealCamera");
    }

    #[test]
    fn asset_literals_are_never_resolved_and_keep_bounded_classification() {
        let result = check(
            r##"#usda 1.0
def Xform "World" {
    asset a = @../private.usda@
    asset b = @/etc/passwd@
    asset c = @@@https://example.invalid/name@domain/file.usd@@@
    asset d = @`${ASSET_ROOT}/file.usd`@
}
"##,
        );
        assert_eq!(
            result["dependencies"][0]["classification"],
            "relative_parent"
        );
        assert_eq!(result["dependencies"][1]["classification"], "absolute_path");
        assert_eq!(
            result["dependencies"][2]["assetPath"],
            "https://example.invalid/name@domain/file.usd"
        );
        assert_eq!(result["dependencies"][3]["classification"], "expression");
        assert!(
            result["dependencies"]
                .as_array()
                .unwrap()
                .iter()
                .all(|d| d["access"] == "not_requested")
        );
        for bad in [
            "../file.usd",
            "/file.usda",
            "x/../file.usdz",
            "x\\file.usda",
            "file.txt",
            "x\n.usda",
        ] {
            assert!(validate_key(bad).is_err(), "{bad:?}");
        }
        assert!(validate_key("scenes/robot.USD").is_ok());
    }

    #[test]
    fn dependency_use_does_not_leak_from_previous_assignments() {
        let result = check(
            r##"#usda 1.0
def Xform "World" (references = @robot.usd@) {
    asset image = @texture.png@
    string malicious =
        def Xform "NotAPrim" {}
    def Camera "Camera" {}
}
"##,
        );
        assert_eq!(result["dependencies"][0]["kind"], "references");
        assert_eq!(result["dependencies"][1]["kind"], "asset_literal");
        assert_eq!(result["prims"].as_array().unwrap().len(), 2);
        assert_eq!(result["prims"][1]["path"], "/World/Camera");
        // A static inspection never promotes invalid syntax to stage validity.
        assert_eq!(result["semanticsVerified"], false);
    }

    #[test]
    fn binary_and_disguised_content_never_claim_structural_parsing() {
        let usdc = inspect_bytes(b"PXR-USDC\0\0\0", 100_000_000);
        assert_eq!(usdc["status"], "needs_runtime");
        assert_eq!(usdc["format"], "usdc");
        assert_eq!(usdc["prims"], json!([]));
        let zip = inspect_bytes(b"PK\x03\x04not-validated", 20);
        assert_eq!(zip["status"], "needs_runtime");
        assert_eq!(zip["format"], "usdz_candidate");
        assert_eq!(check("not usd def Xform \"Fake\" {}")["status"], "invalid");
        assert_eq!(
            check("#usda 1.0bad\ndef Xform \"Fake\" {}")["status"],
            "invalid"
        );
        assert_eq!(check("#usda 1.0\n\0")["status"], "invalid");
        assert_eq!(inspect_bytes(b"#usda 1.0\n\xff", 11)["status"], "invalid");
    }

    #[test]
    fn malformed_and_adversarial_inputs_are_bounded() {
        for source in [
            "#usda 1.0\ndef Xform \"bad",
            "#usda 1.0\n{]",
            "#usda 1.0\n/*",
            "#usda 1.0\nasset a = @bad",
        ] {
            assert_eq!(check(source)["status"], "invalid");
        }
        let huge = format!("#usda 1.0\n{}", " ".repeat(MAX_BYTES));
        assert_eq!(check(&huge)["status"], "limited");
        let deep = format!(
            "#usda 1.0\n{}{}",
            "(".repeat(MAX_DEPTH + 1),
            ")".repeat(MAX_DEPTH + 1)
        );
        assert_eq!(check(&deep)["status"], "limited");
        let literal = format!(
            "#usda 1.0\nstring doc = \"{}\"",
            "x".repeat(MAX_LITERAL + 1)
        );
        assert_eq!(check(&literal)["status"], "limited");
        let lots = format!(
            "#usda 1.0\n{}",
            "def Xform \"A\" {}\n".repeat(MAX_PRIMS + 1)
        );
        let result = check(&lots);
        assert_eq!(result["status"], "limited");
        assert_eq!(result["prims"].as_array().unwrap().len(), MAX_PRIMS);
        let assets = format!(
            "#usda 1.0\n{}",
            "asset a = @a.usd@\n".repeat(MAX_DEPENDENCIES + 1)
        );
        let result = check(&assets);
        assert_eq!(result["status"], "limited");
        assert_eq!(
            result["dependencies"].as_array().unwrap().len(),
            MAX_DEPENDENCIES
        );
    }
}
