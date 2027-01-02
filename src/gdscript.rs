use crate::model::{normalize_res_path, DynamicLoadSite, ParsedGdScript};
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::{Node, Parser};

const MAX_CONST_DEPTH: usize = 32;

#[derive(Clone, Debug)]
enum Expr {
    String(String),
    Int(i64),
    NonString,
    Ident(String),
    Field {
        base: Box<Expr>,
        name: String,
    },
    Array(Vec<Expr>),
    Dict(Vec<(Expr, Expr)>),
    Subscript {
        base: Box<Expr>,
        index: Box<Expr>,
    },
    Binary {
        op: String,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    PathJoin {
        base: Box<Expr>,
        arg: Box<Expr>,
    },
    Opaque,
}

#[derive(Clone, Debug)]
enum ConstVal {
    Exact(String),
    Int(i64),
    NonString,
    Array(Vec<ConstVal>),
    Dict(BTreeMap<String, ConstVal>),
    ResourceLoaderRef,
    Opaque,
}

#[derive(Clone, Debug)]
struct DynamicCall {
    expr: Expr,
    shadowed: BTreeSet<String>,
    local_consts: BTreeMap<String, Expr>,
}

#[derive(Clone, Debug, Default)]
pub struct GdUnit {
    top_shadowed: BTreeSet<String>,
    consts: BTreeMap<String, Expr>,
    dynamic_calls: Vec<DynamicCall>,
}

pub struct ConstResolver {
    units: BTreeMap<String, GdUnit>,
    class_map: BTreeMap<String, String>,
    ambiguous_classes: BTreeSet<String>,
    autoloads: BTreeMap<String, String>,
}

impl ConstResolver {
    pub fn new(
        units: BTreeMap<String, GdUnit>,
        class_map: BTreeMap<String, String>,
        ambiguous_classes: BTreeSet<String>,
        autoloads: BTreeMap<String, String>,
    ) -> Self {
        Self {
            units,
            class_map,
            ambiguous_classes,
            autoloads,
        }
    }

    pub fn resolve_dynamic_sites(&self, file: &str) -> Vec<DynamicLoadSite> {
        let Some(unit) = self.units.get(file) else {
            return Vec::new();
        };
        unit.dynamic_calls
            .iter()
            .map(|call| {
                let mut visiting = BTreeSet::new();
                let val = self.eval_expr(
                    &call.expr,
                    file,
                    &call.shadowed,
                    &call.local_consts,
                    &mut visiting,
                    0,
                );
                val_to_site(&val)
            })
            .collect()
    }

    fn eval_expr(
        &self,
        expr: &Expr,
        file: &str,
        shadowed: &BTreeSet<String>,
        local_consts: &BTreeMap<String, Expr>,
        visiting: &mut BTreeSet<(String, String)>,
        depth: usize,
    ) -> ConstVal {
        if depth > MAX_CONST_DEPTH {
            return ConstVal::Opaque;
        }
        match expr {
            Expr::String(s) => ConstVal::Exact(s.clone()),
            Expr::Int(n) => ConstVal::Int(*n),
            Expr::NonString => ConstVal::NonString,
            Expr::Opaque => ConstVal::Opaque,
            Expr::Ident(name) => {
                if shadowed.contains(name) {
                    return ConstVal::Opaque;
                }
                if let Some(local_expr) = local_consts.get(name) {
                    let key = (format!("{file}::local"), name.clone());
                    if !visiting.insert(key.clone()) {
                        return ConstVal::Opaque;
                    }
                    let val = self.eval_expr(
                        local_expr,
                        file,
                        shadowed,
                        local_consts,
                        visiting,
                        depth + 1,
                    );
                    visiting.remove(&key);
                    return val;
                }
                if name == "ResourceLoader" {
                    return ConstVal::ResourceLoaderRef;
                }
                self.eval_file_const(file, name, visiting, depth + 1)
            }
            Expr::Field { base, name } => {
                let Expr::Ident(owner) = base.as_ref() else {
                    return ConstVal::Opaque;
                };
                let file_unit = self.units.get(file);
                let shadowed_at_file_scope =
                    file_unit.is_some_and(|u| u.consts.contains_key(owner));
                if shadowed.contains(owner)
                    || local_consts.contains_key(owner)
                    || shadowed_at_file_scope
                    || owner == "ResourceLoader"
                {
                    return ConstVal::Opaque;
                }
                if self.ambiguous_classes.contains(owner)
                    || (self.class_map.contains_key(owner) && self.autoloads.contains_key(owner))
                {
                    return ConstVal::Opaque;
                }
                let target_file = self
                    .class_map
                    .get(owner)
                    .or_else(|| self.autoloads.get(owner));
                let Some(target_file) = target_file else {
                    return ConstVal::Opaque;
                };
                self.eval_file_const(target_file, name, visiting, depth + 1)
            }
            Expr::Array(items) => {
                let vals = items
                    .iter()
                    .map(|item| {
                        self.eval_expr(item, file, shadowed, local_consts, visiting, depth + 1)
                    })
                    .collect();
                ConstVal::Array(vals)
            }
            Expr::Dict(pairs) => {
                let mut map = BTreeMap::new();
                for (k, v) in pairs {
                    let ConstVal::Exact(key) =
                        self.eval_expr(k, file, shadowed, local_consts, visiting, depth + 1)
                    else {
                        return ConstVal::Opaque;
                    };
                    let val = self.eval_expr(v, file, shadowed, local_consts, visiting, depth + 1);
                    map.insert(key, val);
                }
                ConstVal::Dict(map)
            }
            Expr::Subscript { base, index } => {
                let base_val =
                    self.eval_expr(base, file, shadowed, local_consts, visiting, depth + 1);
                let idx_val =
                    self.eval_expr(index, file, shadowed, local_consts, visiting, depth + 1);
                match (base_val, idx_val) {
                    (ConstVal::Array(items), ConstVal::Int(idx)) => {
                        let resolved = if idx < 0 {
                            (items.len() as i64).checked_add(idx)
                        } else {
                            Some(idx)
                        };
                        match resolved.and_then(|i| usize::try_from(i).ok()) {
                            Some(i) => items.into_iter().nth(i).unwrap_or(ConstVal::Opaque),
                            None => ConstVal::Opaque,
                        }
                    }
                    (ConstVal::Dict(mut map), ConstVal::Exact(key)) => {
                        map.remove(&key).unwrap_or(ConstVal::Opaque)
                    }
                    _ => ConstVal::Opaque,
                }
            }
            Expr::Binary { op, left, right } => match op.as_str() {
                "+" => {
                    let l = self.eval_expr(left, file, shadowed, local_consts, visiting, depth + 1);
                    let r =
                        self.eval_expr(right, file, shadowed, local_consts, visiting, depth + 1);
                    match (l, r) {
                        (ConstVal::Exact(a), ConstVal::Exact(b)) => {
                            ConstVal::Exact(format!("{a}{b}"))
                        }
                        _ => ConstVal::Opaque,
                    }
                }
                "%" => {
                    let l = self.eval_expr(left, file, shadowed, local_consts, visiting, depth + 1);
                    let r =
                        self.eval_expr(right, file, shadowed, local_consts, visiting, depth + 1);
                    match l {
                        ConstVal::Exact(template) => format_exact(&template, &r)
                            .map(ConstVal::Exact)
                            .unwrap_or(ConstVal::Opaque),
                        _ => ConstVal::Opaque,
                    }
                }
                _ => ConstVal::Opaque,
            },
            Expr::PathJoin { base, arg } => {
                let b = self.eval_expr(base, file, shadowed, local_consts, visiting, depth + 1);
                let a = self.eval_expr(arg, file, shadowed, local_consts, visiting, depth + 1);
                match (b, a) {
                    (ConstVal::Exact(base_str), ConstVal::Exact(child_str)) => {
                        join_path_string(&base_str, &child_str)
                            .map(ConstVal::Exact)
                            .unwrap_or(ConstVal::Opaque)
                    }
                    _ => ConstVal::Opaque,
                }
            }
        }
    }

    fn eval_file_const(
        &self,
        file: &str,
        name: &str,
        visiting: &mut BTreeSet<(String, String)>,
        depth: usize,
    ) -> ConstVal {
        let Some(unit) = self.units.get(file) else {
            return ConstVal::Opaque;
        };
        let Some(expr) = unit.consts.get(name) else {
            return ConstVal::Opaque;
        };
        let key = (file.to_string(), name.to_string());
        if !visiting.insert(key.clone()) {
            return ConstVal::Opaque;
        }
        let empty_local = BTreeMap::new();
        let val = self.eval_expr(
            expr,
            file,
            &unit.top_shadowed,
            &empty_local,
            visiting,
            depth,
        );
        visiting.remove(&key);
        val
    }
}

fn val_to_site(val: &ConstVal) -> DynamicLoadSite {
    let mut site = DynamicLoadSite::default();
    match val {
        ConstVal::Exact(raw) => {
            if let Some(rest) = raw.strip_prefix("uid://") {
                if !rest.is_empty() {
                    site.exact_refs.insert(raw.clone());
                    return site;
                }
            } else if raw.starts_with("res://") {
                let norm = normalize_res_path(raw);
                if !norm.is_empty() {
                    site.exact_refs.insert(norm);
                    return site;
                }
            }
            site.opaque = true;
        }
        _ => {
            site.opaque = true;
        }
    }
    site
}

fn is_windows_drive_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn is_absolute_or_scheme(path: &str) -> bool {
    path.starts_with('/')
        || path.starts_with('\\')
        || path.contains("://")
        || is_windows_drive_path(path)
}

fn has_parent_segment(path: &str) -> bool {
    path.split(['/', '\\']).any(|seg| seg == "..")
}

fn join_path_string(base: &str, child: &str) -> Option<String> {
    if !base.starts_with("res://") {
        return None;
    }
    let base_rest = &base["res://".len()..];
    if base_rest.contains('\\') || base_rest.contains("://") || has_parent_segment(base_rest) {
        return None;
    }
    if child.is_empty() {
        return Some(base.to_string());
    }
    if is_absolute_or_scheme(child) || child.contains('\\') || has_parent_segment(child) {
        return None;
    }
    if base.ends_with('/') {
        Some(format!("{base}{child}"))
    } else {
        Some(format!("{base}/{child}"))
    }
}

enum FormatArg {
    Str(String),
    Int(i64),
}

/// Evaluate `%` strictly for fully static `res://` templates with literal/const arguments.
/// Any runtime argument, width/precision modifier, traversal segment, or non-`res://` result
/// returns `None` (marked opaque).
fn format_exact(template: &str, rhs: &ConstVal) -> Option<String> {
    let args: Vec<FormatArg> = match rhs {
        ConstVal::Exact(s) => vec![FormatArg::Str(s.clone())],
        ConstVal::Int(n) => vec![FormatArg::Int(*n)],
        ConstVal::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    ConstVal::Exact(s) => out.push(FormatArg::Str(s.clone())),
                    ConstVal::Int(n) => out.push(FormatArg::Int(*n)),
                    _ => return None,
                }
            }
            out
        }
        _ => return None,
    };

    let mut out = String::new();
    let mut arg_idx = 0usize;
    let mut chars = template.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next()? {
            '%' => out.push('%'),
            's' => {
                match args.get(arg_idx)? {
                    FormatArg::Str(s) => out.push_str(s),
                    FormatArg::Int(n) => out.push_str(&n.to_string()),
                }
                arg_idx += 1;
            }
            'd' => match args.get(arg_idx)? {
                FormatArg::Int(n) => {
                    out.push_str(&n.to_string());
                    arg_idx += 1;
                }
                FormatArg::Str(_) => return None,
            },
            _ => return None,
        }
    }
    if arg_idx != args.len() {
        return None;
    }
    let rest = out.strip_prefix("res://")?;
    if rest.is_empty()
        || normalize_res_path(&out).is_empty()
        || rest.contains('\\')
        || rest.contains("://")
        || has_parent_segment(rest)
    {
        return None;
    }
    Some(out)
}

/// Parse a `.gd` file using `tree-sitter-gdscript` and extract declarations,
/// static `res://`/`uid://` references, identifiers, immutable `const` bindings,
/// and dynamic load call sites.
pub fn parse_gdscript_unit(source: &str) -> (ParsedGdScript, GdUnit) {
    let mut parsed = ParsedGdScript::default();
    let mut unit = GdUnit::default();

    let mut parser = Parser::new();
    if parser
        .set_language(&tree_sitter_gdscript::LANGUAGE.into())
        .is_err()
    {
        parsed.has_parse_error = true;
        return (parsed, unit);
    }

    let Some(tree) = parser.parse(source, None) else {
        parsed.has_parse_error = true;
        return (parsed, unit);
    };

    let root = tree.root_node();
    parsed.has_parse_error = root.has_error();
    let bytes = source.as_bytes();

    collect_decl_bindings(root, bytes, &mut unit.top_shadowed, &mut unit.consts);

    let mut ctx = WalkCtx {
        parsed: &mut parsed,
        unit: &mut unit,
        bytes,
        class_depth: 0,
        scopes: Vec::new(),
    };
    ctx.walk_node(root);
    (parsed, unit)
}

#[derive(Default)]
struct ScopeFrame {
    shadowed: BTreeSet<String>,
    local_consts: BTreeMap<String, Expr>,
    is_class_frame: bool,
}

struct WalkCtx<'a> {
    parsed: &'a mut ParsedGdScript,
    unit: &'a mut GdUnit,
    bytes: &'a [u8],
    class_depth: usize,
    scopes: Vec<ScopeFrame>,
}

impl<'a> WalkCtx<'a> {
    fn walk_node(&mut self, node: Node<'_>) {
        match node.kind() {
            "class_name_statement" if self.class_depth == 0 => {
                if let Some(name_node) = node
                    .child_by_field_name("name")
                    .or_else(|| first_child_of_kind(node, "name"))
                    .or_else(|| first_child_of_kind(node, "identifier"))
                {
                    let name = node_text(name_node, self.bytes).trim();
                    if !name.is_empty() {
                        self.parsed.class_name = Some(name.to_string());
                    }
                }
            }
            "extends_statement" => {
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    match child.kind() {
                        "string" => {
                            if let Some(s) = literal_value(child, self.bytes) {
                                if s.starts_with("res://") {
                                    let path = normalize_res_path(&s);
                                    if !path.is_empty() {
                                        if self.class_depth == 0 {
                                            self.parsed.extends_path = Some(path.clone());
                                        }
                                        self.parsed.resource_refs.insert(path);
                                    }
                                } else if s.starts_with("uid://") && s.len() > "uid://".len() {
                                    self.parsed.uid_refs.insert(s.clone());
                                    self.parsed.dependency_uid_refs.insert(s);
                                }
                            }
                        }
                        "type" | "identifier" | "name" if self.class_depth == 0 => {
                            let sym = node_text(child, self.bytes).trim();
                            if !sym.is_empty() && self.parsed.extends_symbol.is_none() {
                                self.parsed.extends_symbol = Some(sym.to_string());
                                self.parsed.identifiers.insert(sym.to_string());
                            }
                        }
                        _ => {}
                    }
                }
            }
            "string" | "string_name" | "node_path" => {
                if let Some(s) = literal_value(node, self.bytes) {
                    if !s.is_empty() {
                        self.parsed.string_literals.insert(s.clone());
                    }
                    if s.starts_with("res://") {
                        let norm = normalize_res_path(&s);
                        if !norm.is_empty() {
                            self.parsed.resource_refs.insert(norm);
                        }
                    } else if s.starts_with("uid://") && s.len() > "uid://".len() {
                        self.parsed.uid_refs.insert(s);
                    }
                }
            }
            "identifier" | "type" => {
                let text = node_text(node, self.bytes).trim();
                if !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                {
                    self.parsed.identifiers.insert(text.to_string());
                }
            }
            "call" => {
                if let Some(func_node) = node
                    .child_by_field_name("function")
                    .or_else(|| node.child(0))
                {
                    let name = node_text(func_node, self.bytes).trim();
                    if matches!(name, "load" | "preload") {
                        self.record_load_call(node);
                    }
                }
            }
            "attribute" => {
                self.check_attribute_load_calls(node);
            }
            "class_definition" => {
                let mut frame = ScopeFrame {
                    is_class_frame: true,
                    ..Default::default()
                };
                if let Some(body) = node.child_by_field_name("body") {
                    collect_decl_bindings(
                        body,
                        self.bytes,
                        &mut frame.shadowed,
                        &mut frame.local_consts,
                    );
                }
                self.class_depth += 1;
                self.scopes.push(frame);
                self.walk_children(node);
                self.scopes.pop();
                self.class_depth -= 1;
                return;
            }
            "function_definition" | "lambda" => {
                let mut frame = ScopeFrame::default();
                if let Some(params) = node.child_by_field_name("parameters") {
                    collect_param_names(params, self.bytes, &mut frame.shadowed);
                }
                self.scopes.push(frame);
                self.walk_children(node);
                self.scopes.pop();
                return;
            }
            "pattern_section" => {
                let mut frame = ScopeFrame::default();
                let body_id = node.child_by_field_name("body").map(|b| b.id());
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    if body_id == Some(child.id()) {
                        continue;
                    }
                    collect_pattern_bindings(child, self.bytes, &mut frame.shadowed);
                }
                self.scopes.push(frame);
                self.walk_children(node);
                self.scopes.pop();
                return;
            }
            "variable_statement" | "export_variable_statement" | "onready_variable_statement" => {
                if let Some(name) = decl_name(node, self.bytes) {
                    if let Some(frame) = self.scopes.last_mut() {
                        frame.local_consts.remove(&name);
                        frame.shadowed.insert(name);
                    }
                }
            }
            "const_statement" => {
                if let Some(frame) = self.scopes.last_mut() {
                    if !frame.is_class_frame {
                        if let Some((name, expr)) = parse_const_statement(node, self.bytes) {
                            if frame.local_consts.contains_key(&name)
                                || frame.shadowed.contains(&name)
                            {
                                frame.local_consts.remove(&name);
                                frame.shadowed.insert(name);
                            } else {
                                frame.local_consts.insert(name, expr);
                            }
                        }
                    }
                }
            }
            "for_statement" => {
                if let Some(left) = node.child_by_field_name("left") {
                    let name = node_text(left, self.bytes).trim();
                    if !name.is_empty() && is_ident_str(name) {
                        if let Some(frame) = self.scopes.last_mut() {
                            frame.local_consts.remove(name);
                            frame.shadowed.insert(name.to_string());
                        }
                    }
                }
            }
            _ => {}
        }

        self.walk_children(node);
    }

    fn walk_children(&mut self, node: Node<'_>) {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            self.walk_node(child);
        }
    }

    fn check_attribute_load_calls(&mut self, node: Node<'_>) {
        let mut cursor = node.walk();
        let steps: Vec<Node<'_>> = node
            .named_children(&mut cursor)
            .filter(|c| !is_trivia(c.kind()))
            .collect();
        let Some(base_node) = steps.first().copied() else {
            return;
        };
        for (idx, step) in steps.iter().enumerate().skip(1) {
            if step.kind() != "attribute_call" {
                continue;
            }
            let Some(method_node) = step.named_child(0) else {
                continue;
            };
            let method = node_text(method_node, self.bytes).trim();
            if !matches!(
                method,
                "load" | "load_threaded_request" | "load_threaded_get"
            ) {
                continue;
            }
            let is_rl = idx == 1 && self.is_resource_loader_receiver(base_node);
            if is_rl {
                self.record_load_call(*step);
            } else if matches!(method, "load_threaded_request" | "load_threaded_get") {
                self.parsed.has_dynamic_load = true;
                self.unit
                    .dynamic_calls
                    .push(self.make_dynamic_call(Expr::Opaque));
            }
        }
    }

    fn is_resource_loader_receiver(&self, node: Node<'_>) -> bool {
        let mut base = node;
        while base.kind() == "parenthesized_expression" {
            let Some(inner) = first_expr_child(base) else {
                return false;
            };
            base = inner;
        }
        if !matches!(base.kind(), "identifier" | "name") {
            return false;
        }
        let name = node_text(base, self.bytes).trim();
        let (shadowed, local_consts) = self.flatten_scopes();
        let mut seen = BTreeSet::new();
        let mut cur = name.to_string();
        while seen.insert(cur.clone()) {
            if cur == "ResourceLoader" {
                return !shadowed.contains("ResourceLoader")
                    && !local_consts.contains_key("ResourceLoader")
                    && !self.unit.consts.contains_key("ResourceLoader");
            }
            let expr = if !shadowed.contains(&cur) {
                local_consts
                    .get(&cur)
                    .or_else(|| self.unit.consts.get(&cur))
            } else {
                None
            };
            match expr {
                Some(Expr::Ident(next)) => cur = next.clone(),
                _ => return false,
            }
        }
        false
    }

    fn record_load_call(&mut self, call_node: Node<'_>) {
        let args = call_arguments(call_node);
        let Some(first) = args.first() else {
            self.parsed.has_dynamic_load = true;
            self.unit
                .dynamic_calls
                .push(self.make_dynamic_call(Expr::Opaque));
            return;
        };
        if first.kind() == "string" {
            if let Some(value) = literal_value(*first, self.bytes) {
                if let Some(rest) = value.strip_prefix("uid://") {
                    if !rest.is_empty() {
                        self.parsed.uid_refs.insert(value.clone());
                        self.parsed.dependency_uid_refs.insert(value);
                        return;
                    }
                } else if value.starts_with("res://") {
                    let norm = normalize_res_path(&value);
                    if !norm.is_empty() {
                        self.parsed.resource_refs.insert(norm);
                        return;
                    }
                }
            }
            self.parsed.has_dynamic_load = true;
            self.unit
                .dynamic_calls
                .push(self.make_dynamic_call(Expr::Opaque));
            return;
        }
        self.parsed.has_dynamic_load = true;
        let expr = expr_from_node(*first, self.bytes);
        self.unit.dynamic_calls.push(self.make_dynamic_call(expr));
    }

    fn flatten_scopes(&self) -> (BTreeSet<String>, BTreeMap<String, Expr>) {
        let mut shadowed = self.unit.top_shadowed.clone();
        let mut local_consts: BTreeMap<String, Expr> = BTreeMap::new();
        let mut seen_consts: BTreeSet<String> = self.unit.consts.keys().cloned().collect();
        let mut ambiguous: BTreeSet<String> = BTreeSet::new();
        for frame in &self.scopes {
            for s in &frame.shadowed {
                if seen_consts.contains(s) {
                    ambiguous.insert(s.clone());
                }
                local_consts.remove(s);
                shadowed.insert(s.clone());
            }
            for (k, v) in &frame.local_consts {
                if seen_consts.contains(k) || shadowed.contains(k) {
                    // Redeclaring or shadowing an outer/class/top-level binding is conservatively
                    // marked ambiguous so flattening never evaluates an outer const initializer
                    // against an inner shadowing const.
                    ambiguous.insert(k.clone());
                    local_consts.remove(k);
                    shadowed.insert(k.clone());
                } else {
                    seen_consts.insert(k.clone());
                    local_consts.insert(k.clone(), v.clone());
                }
            }
        }
        for name in ambiguous {
            local_consts.remove(&name);
            shadowed.insert(name);
        }
        (shadowed, local_consts)
    }

    fn make_dynamic_call(&self, expr: Expr) -> DynamicCall {
        let (shadowed, local_consts) = self.flatten_scopes();
        DynamicCall {
            expr,
            shadowed,
            local_consts,
        }
    }
}

fn collect_decl_bindings(
    body: Node<'_>,
    bytes: &[u8],
    shadowed: &mut BTreeSet<String>,
    consts: &mut BTreeMap<String, Expr>,
) {
    let mut cursor = body.walk();
    for child in body.named_children(&mut cursor) {
        match child.kind() {
            "const_statement" => {
                if let Some((name, expr)) = parse_const_statement(child, bytes) {
                    if consts.contains_key(&name) || shadowed.contains(&name) {
                        consts.remove(&name);
                        shadowed.insert(name);
                    } else {
                        consts.insert(name, expr);
                    }
                }
            }
            "enum_definition" => {
                if let Some(name) = decl_name(child, bytes) {
                    consts.remove(&name);
                    shadowed.insert(name);
                } else if let Some(enum_body) = child.child_by_field_name("body") {
                    let mut ecursor = enum_body.walk();
                    for item in enum_body.named_children(&mut ecursor) {
                        if item.kind() == "enumerator" {
                            if let Some(left) = item.child_by_field_name("left") {
                                let name = node_text(left, bytes).trim();
                                if !name.is_empty() {
                                    consts.remove(name);
                                    shadowed.insert(name.to_string());
                                }
                            }
                        }
                    }
                }
            }
            "variable_statement"
            | "export_variable_statement"
            | "onready_variable_statement"
            | "signal_statement"
            | "class_definition"
            | "function_definition" => {
                if let Some(name) = decl_name(child, bytes) {
                    consts.remove(&name);
                    shadowed.insert(name);
                }
            }
            _ => {}
        }
    }
}

fn collect_pattern_bindings(node: Node<'_>, bytes: &[u8], shadowed: &mut BTreeSet<String>) {
    if node.kind() == "pattern_binding" {
        if let Some(ident) = first_named_of_kinds(&node, &["identifier", "name"]) {
            let name = node_text(ident, bytes).trim();
            if !name.is_empty() {
                shadowed.insert(name.to_string());
            }
        }
        return;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_pattern_bindings(child, bytes, shadowed);
    }
}

fn collect_param_names(params: Node<'_>, bytes: &[u8], shadowed: &mut BTreeSet<String>) {
    let mut cursor = params.walk();
    for child in params.named_children(&mut cursor) {
        let inner = if child.kind() == "variadic_parameter" {
            child.named_child(0)
        } else {
            Some(child)
        };
        let Some(inner) = inner else {
            continue;
        };
        let name_node = match inner.kind() {
            "identifier" | "name" => Some(inner),
            "typed_parameter" | "default_parameter" | "typed_default_parameter" => {
                first_named_of_kinds(&inner, &["identifier", "name"])
            }
            _ => None,
        };
        if let Some(n) = name_node {
            let name = node_text(n, bytes).trim();
            if !name.is_empty() {
                shadowed.insert(name.to_string());
            }
        }
    }
}

fn parse_const_statement(node: Node<'_>, bytes: &[u8]) -> Option<(String, Expr)> {
    let name = decl_name(node, bytes)?;
    let value_node = node.child_by_field_name("value")?;
    Some((name, expr_from_node(value_node, bytes)))
}

fn decl_name(node: Node<'_>, bytes: &[u8]) -> Option<String> {
    let name_node = node
        .child_by_field_name("name")
        .or_else(|| first_named_of_kinds(&node, &["name", "identifier"]))?;
    let name = node_text(name_node, bytes).trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

fn expr_from_node(node: Node<'_>, bytes: &[u8]) -> Expr {
    match node.kind() {
        "string" | "string_name" | "node_path" => literal_value(node, bytes)
            .map(Expr::String)
            .unwrap_or(Expr::Opaque),
        "identifier" | "name" => Expr::Ident(node_text(node, bytes).trim().to_string()),
        "integer" => node_text(node, bytes)
            .trim()
            .replace('_', "")
            .parse::<i64>()
            .map(Expr::Int)
            .unwrap_or(Expr::NonString),
        "true" | "false" | "null" | "float" | "unary_operator" => Expr::NonString,
        "parenthesized_expression" => first_expr_child(node)
            .map(|c| expr_from_node(c, bytes))
            .unwrap_or(Expr::Opaque),
        "array" => {
            let mut cursor = node.walk();
            let items = node
                .named_children(&mut cursor)
                .filter(|c| !is_trivia(c.kind()))
                .map(|c| expr_from_node(c, bytes))
                .collect();
            Expr::Array(items)
        }
        "dictionary" => {
            let mut cursor = node.walk();
            let mut pairs = Vec::new();
            for child in node.named_children(&mut cursor) {
                if is_trivia(child.kind()) {
                    continue;
                }
                if child.kind() != "pair" {
                    return Expr::Opaque;
                }
                let left = child
                    .child_by_field_name("left")
                    .map(|n| expr_from_node(n, bytes))
                    .unwrap_or(Expr::Opaque);
                let value = child
                    .child_by_field_name("value")
                    .map(|n| expr_from_node(n, bytes))
                    .unwrap_or(Expr::Opaque);
                pairs.push((left, value));
            }
            Expr::Dict(pairs)
        }
        "binary_operator" => {
            let op = binary_operator_token(node).unwrap_or_default();
            if !matches!(op.as_str(), "+" | "%") {
                return Expr::Opaque;
            }
            let left = node
                .child_by_field_name("left")
                .map(|n| expr_from_node(n, bytes))
                .unwrap_or(Expr::Opaque);
            let right = node
                .child_by_field_name("right")
                .map(|n| expr_from_node(n, bytes))
                .unwrap_or(Expr::Opaque);
            Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            }
        }
        "subscript" => {
            let base = first_expr_child(node)
                .map(|n| expr_from_node(n, bytes))
                .unwrap_or(Expr::Opaque);
            let index = subscript_index(node, bytes).unwrap_or(Expr::Opaque);
            Expr::Subscript {
                base: Box::new(base),
                index: Box::new(index),
            }
        }
        "attribute" => expr_from_attribute(node, bytes),
        _ => Expr::Opaque,
    }
}

fn expr_from_attribute(node: Node<'_>, bytes: &[u8]) -> Expr {
    let Some(base_node) = first_expr_child(node) else {
        return Expr::Opaque;
    };
    let mut expr = expr_from_node(base_node, bytes);
    let mut seen_base = false;
    let mut cursor = node.walk();
    for comp in node.named_children(&mut cursor) {
        if is_trivia(comp.kind()) {
            continue;
        }
        if !seen_base {
            seen_base = true;
            continue;
        }
        match comp.kind() {
            "identifier" | "name" => {
                expr = Expr::Field {
                    base: Box::new(expr),
                    name: node_text(comp, bytes).trim().to_string(),
                };
            }
            "attribute_call" => {
                let Some(method_node) = comp.named_child(0) else {
                    return Expr::Opaque;
                };
                if node_text(method_node, bytes).trim() != "path_join" {
                    return Expr::Opaque;
                }
                let args = call_arguments(comp);
                if args.len() != 1 {
                    return Expr::Opaque;
                }
                expr = Expr::PathJoin {
                    base: Box::new(expr),
                    arg: Box::new(expr_from_node(args[0], bytes)),
                };
            }
            "attribute_subscript" => {
                let Some(prop_node) = comp.named_child(0) else {
                    return Expr::Opaque;
                };
                let prop = Expr::Field {
                    base: Box::new(expr),
                    name: node_text(prop_node, bytes).trim().to_string(),
                };
                expr = match subscript_index(comp, bytes) {
                    Some(index) => Expr::Subscript {
                        base: Box::new(prop),
                        index: Box::new(index),
                    },
                    None => Expr::Opaque,
                };
            }
            _ => return Expr::Opaque,
        }
    }
    expr
}

fn subscript_index(node: Node<'_>, bytes: &[u8]) -> Option<Expr> {
    let args_node = node
        .child_by_field_name("arguments")
        .or_else(|| first_child_of_kind(node, "subscript_arguments"))?;
    let first = first_expr_child(args_node)?;
    Some(expr_from_node(first, bytes))
}

fn binary_operator_token(node: Node<'_>) -> Option<String> {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if !child.is_named() && !child.kind().is_empty() {
            return Some(child.kind().to_string());
        }
    }
    None
}

fn is_trivia(kind: &str) -> bool {
    matches!(kind, "comment" | "line_continuation")
}

fn is_ident_str(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn first_expr_child<'a>(node: Node<'a>) -> Option<Node<'a>> {
    let mut cursor = node.walk();
    let found = node
        .named_children(&mut cursor)
        .find(|c| !is_trivia(c.kind()));
    found
}

fn call_arguments<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    let Some(args_node) = node
        .child_by_field_name("arguments")
        .or_else(|| first_child_of_kind(node, "arguments"))
    else {
        return Vec::new();
    };
    let mut cursor = args_node.walk();
    let args = args_node
        .named_children(&mut cursor)
        .filter(|c| !is_trivia(c.kind()))
        .collect();
    args
}

fn first_child_of_kind<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    let mut cursor = node.walk();
    let found = node.children(&mut cursor).find(|c| c.kind() == kind);
    found
}

fn first_named_of_kinds<'a>(node: &Node<'a>, kinds: &[&str]) -> Option<Node<'a>> {
    let mut cursor = node.walk();
    let found = node
        .children(&mut cursor)
        .find(|c| c.is_named() && kinds.contains(&c.kind()));
    found
}

fn node_text<'a>(node: Node<'_>, bytes: &'a [u8]) -> &'a str {
    node.utf8_text(bytes).unwrap_or("")
}

fn literal_value(node: Node<'_>, bytes: &[u8]) -> Option<String> {
    let raw = node_text(node, bytes).trim();
    let stripped = match node.kind() {
        "string_name" => raw.strip_prefix('&').unwrap_or(raw),
        "node_path" => raw.strip_prefix('^').unwrap_or(raw),
        _ => raw,
    };
    decode_gdscript_string(stripped)
}

fn decode_gdscript_string(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.len() < 2 {
        return None;
    }
    let first = raw.chars().next()?;
    if (first == 'r' || first == 'R') && raw.len() >= 3 {
        return decode_string_inner(&raw[1..], true);
    }
    decode_string_inner(raw, false)
}

fn decode_string_inner(raw: &str, is_raw: bool) -> Option<String> {
    let bytes = raw.as_bytes();
    if bytes.len() < 2 {
        return None;
    }
    let quote = bytes[0];
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let triple = bytes.len() >= 6 && bytes[1] == quote && bytes[2] == quote;
    let delim_len = if triple { 3 } else { 1 };
    if bytes.len() < delim_len * 2 {
        return None;
    }
    if !bytes[bytes.len() - delim_len..].iter().all(|b| *b == quote) {
        return None;
    }
    let inner = &raw[delim_len..raw.len() - delim_len];
    if is_raw {
        return Some(inner.to_string());
    }
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let esc = chars.next()?;
        match esc {
            '\\' => out.push('\\'),
            '"' => out.push('"'),
            '\'' => out.push('\''),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'b' => out.push('\u{0008}'),
            'f' => out.push('\u{000c}'),
            'v' => out.push('\u{000b}'),
            '0' => out.push('\0'),
            'a' => out.push('\u{0007}'),
            'u' => {
                let mut hex = String::new();
                for _ in 0..4 {
                    hex.push(chars.next()?);
                }
                let code = u32::from_str_radix(&hex, 16).ok()?;
                out.push(char::from_u32(code)?);
            }
            _ => return None,
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::decode_gdscript_string;

    #[test]
    fn decodes_supported_gdscript_string_escapes() {
        assert_eq!(
            decode_gdscript_string(r#""res://a\\b\"c\'d\n\r\t\u0041""#),
            Some("res://a\\b\"c'd\n\r\tA".to_string())
        );
        assert_eq!(
            decode_gdscript_string(r#"'res://single\u002fpath.tres'"#),
            Some("res://single/path.tres".to_string())
        );
        assert_eq!(
            decode_gdscript_string(r#"r"res://raw\path.tres""#),
            Some("res://raw\\path.tres".to_string())
        );
        assert_eq!(
            decode_gdscript_string(r#"r'''res://raw\triple.tres'''"#),
            Some("res://raw\\triple.tres".to_string())
        );
    }

    #[test]
    fn rejects_unsupported_gdscript_string_escapes() {
        assert_eq!(decode_gdscript_string(r#""res://bad\q.gd""#), None);
        assert_eq!(decode_gdscript_string(r#""res://bad\u12.gd""#), None);
    }
}
