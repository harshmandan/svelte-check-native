//! Which instance-script types move out of the render function.
//!
//! Port of upstream svelte2tsx's `HoistableInterfaces`
//! (`language-tools/packages/svelte2tsx/src/svelte2tsx/nodes/HoistableInterfaces.ts`)
//! and of the `$$Generic` half of `processInstanceScriptContent`
//! (`nodesToMove`). The instance script becomes the body of the render
//! function, so its top-level `type` / `interface` declarations are
//! function-scoped unless moved. Upstream moves them in exactly two
//! cases:
//!
//! - a declaration named by a `$$Generic<Name>` constraint, which the
//!   render function's own type-parameter list references; and
//! - when the `$props()` rune carries a type, every declaration that
//!   can live at module scope — provided the props type itself can.
//!   With no typed `$props()` nothing moves, so a legacy component's
//!   `export type` stays in the function (where its `export` modifier
//!   is an error).
//!
//! A declaration can live at module scope when every type it names can
//! (and is not a script generic or shadowed by a module-script type)
//! and every value it reads through `typeof` is not an instance-script
//! declaration or a store.
//!
//! For the TypeScript 7.1 content mapper upstream moves more
//! (`hoistAllPublicTypes`): TypeScript writes declarations from the
//! mapper's code, and a type the component's public surface names has
//! to be nameable from module scope. There the hoistable declarations
//! move as soon as one of them is a public root: a type named by the
//! props type, by an `as T` default of an untyped `$props()`, by the
//! type of an exported member, or by a typed event dispatcher. The
//! `$$ComponentProps` alias moves too when everything it names can,
//! with the component's generics as its own type parameters when it
//! uses them. A class, an enum and a declaration written twice never
//! move.

use std::collections::{HashMap, HashSet};

use oxc_ast::ast::{
    Argument, BindingPattern, Declaration, Expression, FormalParameters, Function,
    ImportDeclarationSpecifier, ImportOrExportKind, Program, Statement, TSType,
    TSTypeParameterDeclaration, VariableDeclarationKind,
};
use smol_str::SmolStr;

use crate::svelte2tsx_nodes::type_deps::{TypeDeps, collect_type_deps, entity_name_root};

/// The type the `$props()` rune is annotated with (or given as its type
/// argument), as far as the hoisting decision cares.
#[derive(Debug, Clone, Default)]
pub enum PropsTypeShape {
    /// No typed `$props()`: nothing is hoisted.
    #[default]
    Untyped,
    /// A type reference; the root of its name.
    Reference(SmolStr),
    /// Any other type — upstream names it `$$ComponentProps`.
    Inline(TypeDepsHandle),
}

/// Opaque carrier for the dependencies of an inline props type.
#[derive(Debug, Clone, Default)]
pub struct TypeDepsHandle(pub(crate) TypeDeps);

impl PropsTypeShape {
    /// Classify the source text of a `$props()` type.
    pub fn from_type_text(text: &str) -> Self {
        Self::from_type_text_for(text, false)
    }

    /// [`Self::from_type_text`], reading the type as the content mapper
    /// does when `hoist_all` is set.
    pub fn from_type_text_for(text: &str, hoist_all: bool) -> Self {
        let wrapped = format!("type __svn_props = {text};");
        let alloc = oxc_allocator::Allocator::default();
        let parsed = svn_parser::parse_script_body(&alloc, &wrapped, svn_parser::ScriptLang::Ts);
        let Some(Statement::TSTypeAliasDeclaration(alias)) = parsed.program.body.first() else {
            return Self::Untyped;
        };
        match &alias.type_annotation {
            oxc_ast::ast::TSType::TSTypeReference(r) => {
                Self::Reference(entity_name_root(&r.type_name))
            }
            ty => Self::Inline(TypeDepsHandle(collect_type_deps(ty, &[], hoist_all))),
        }
    }
}

/// Everything outside the instance script's own statements that the
/// decision depends on.
#[derive(Debug, Clone, Default)]
pub struct HoistContext {
    /// Top-level statements of `<script module>`, if any.
    pub module_script: Option<String>,
    /// Names of the render function's type parameters.
    pub generic_names: Vec<SmolStr>,
    /// Constraint texts of `type X = $$Generic<Constraint>` declarations.
    pub generic_constraints: Vec<String>,
    /// Stores the component reads (`$name` → `name`).
    pub accessed_stores: Vec<SmolStr>,
    pub props_type: PropsTypeShape,
    /// The content mapper's rules (upstream `hoistAllPublicTypes`).
    pub hoist_all_public_types: bool,
    /// The component's scripts are TypeScript: only then do the types
    /// of exported members count as public.
    pub is_ts: bool,
    /// The text of a typed `$props()`'s type, when it is a reference.
    pub props_type_text: Option<String>,
    /// The type synthesised for an untyped `$props()`.
    pub untyped_props_type: Option<String>,
    /// Names `$:` statements declare implicitly.
    pub implicit_reactive_names: Vec<SmolStr>,
}

/// Which declarations move to module scope, and what can be named from
/// there afterwards.
#[derive(Debug, Clone, Default)]
pub struct HoistDecision {
    /// Byte spans (in the instance-script content) of the type
    /// declarations to move, in source order.
    pub(crate) spans: Vec<(usize, usize)>,
    /// The `$$ComponentProps` alias is written at module scope.
    pub props_alias_at_module: bool,
    /// And takes the component's generics as type parameters.
    pub props_alias_uses_generics: bool,
    disallowed_types: HashSet<SmolStr>,
    disallowed_values: HashSet<SmolStr>,
    /// Every type declaration of the instance script that is a
    /// candidate.
    declared: HashSet<SmolStr>,
    hoisted: HashSet<SmolStr>,
}

impl HoistDecision {
    /// Whether the code at module scope can name everything `type_text`
    /// names, with `allowed` type parameters in scope (upstream
    /// `canReferenceTypeNodeAtModuleLevel`).
    pub fn can_reference_at_module_level(&self, type_text: &str, allowed: &[SmolStr]) -> bool {
        let wrapped = format!("type __svn_probe = {type_text};");
        let alloc = oxc_allocator::Allocator::default();
        let parsed = svn_parser::parse_script_body(&alloc, &wrapped, svn_parser::ScriptLang::Ts);
        let Some(Statement::TSTypeAliasDeclaration(alias)) = parsed.program.body.first() else {
            return false;
        };
        self.deps_at_module_level(&collect_type_deps(&alias.type_annotation, allowed, true))
    }

    fn deps_at_module_level(&self, deps: &TypeDeps) -> bool {
        deps.type_refs.iter().all(|dep| {
            !self.disallowed_types.contains(dep)
                && (!self.declared.contains(dep) || self.hoisted.contains(dep))
        }) && deps
            .value_refs
            .iter()
            .all(|dep| is_allowed_reference(&self.disallowed_values, dep))
    }

}

fn is_allowed_reference(disallowed_values: &HashSet<SmolStr>, r: &str) -> bool {
    !(disallowed_values.contains(r)
        || r == "$$props"
        || r == "$$restProps"
        || r == "$$slots"
        // could be a $store reference
        || (r.starts_with('$') && !r[1..].starts_with('$') && disallowed_values.contains(&r[1..])))
}

/// Names the module script declares in type space.
fn module_types(module: &str) -> HashSet<SmolStr> {
    let alloc = oxc_allocator::Allocator::default();
    let parsed = svn_parser::parse_script_body(&alloc, module, svn_parser::ScriptLang::Ts);
    let mut out = HashSet::new();
    for stmt in &parsed.program.body {
        match stmt {
            Statement::ImportDeclaration(import) => {
                let whole = import.import_kind == ImportOrExportKind::Type;
                for spec in import.specifiers.iter().flatten() {
                    let type_only = match spec {
                        ImportDeclarationSpecifier::ImportSpecifier(s) => {
                            whole || s.import_kind == ImportOrExportKind::Type
                        }
                        _ => whole,
                    };
                    if type_only {
                        out.insert(SmolStr::from(spec.local().name.as_str()));
                    }
                }
            }
            other => {
                if let Some(name) = type_space_name(other) {
                    out.insert(name);
                }
            }
        }
    }
    out
}

/// The name a type alias, interface, enum or namespace statement
/// declares, whether or not it is exported.
fn type_space_name(stmt: &Statement<'_>) -> Option<SmolStr> {
    fn decl_name<'s>(d: &'s Declaration<'_>) -> Option<&'s str> {
        match d {
            Declaration::TSTypeAliasDeclaration(t) => Some(t.id.name.as_str()),
            Declaration::TSInterfaceDeclaration(i) => Some(i.id.name.as_str()),
            Declaration::TSEnumDeclaration(e) => Some(e.id.name.as_str()),
            Declaration::TSNamespaceDeclaration(n) => Some(n.id.name.as_str()),
            Declaration::TSGlobalDeclaration(_) => Some("global"),
            _ => None,
        }
    }
    let name = match stmt {
        Statement::TSTypeAliasDeclaration(t) => Some(t.id.name.as_str()),
        Statement::TSInterfaceDeclaration(i) => Some(i.id.name.as_str()),
        Statement::TSEnumDeclaration(e) => Some(e.id.name.as_str()),
        Statement::TSNamespaceDeclaration(n) => Some(n.id.name.as_str()),
        Statement::TSGlobalDeclaration(_) => Some("global"),
        Statement::ExportDeclaration(e) => decl_name(&e.declaration),
        _ => None,
    };
    name.map(SmolStr::from)
}

struct Candidate {
    deps: TypeDeps,
    span: (usize, usize),
}

/// The types the component's public surface names, for the content
/// mapper (upstream `registerPublicTypes` and the typed `$props()`
/// reference): once one of them can move, the hoistable declarations
/// do.
fn public_type_roots(program: &Program<'_>, ctx: &HoistContext) -> HashSet<SmolStr> {
    let generics = ctx.generic_names.as_slice();
    let mut roots: HashSet<SmolStr> = HashSet::new();
    let mut add = |ty: &TSType<'_>, allowed: &[SmolStr]| {
        roots.extend(collect_type_deps(ty, allowed, true).type_refs);
    };
    let mut add_text = |text: &str, allowed: &[SmolStr]| {
        let wrapped = format!("type __svn_probe = {text};");
        let alloc = oxc_allocator::Allocator::default();
        let parsed = svn_parser::parse_script_body(&alloc, &wrapped, svn_parser::ScriptLang::Ts);
        if let Some(Statement::TSTypeAliasDeclaration(alias)) = parsed.program.body.first() {
            add(&alias.type_annotation, allowed);
        }
    };
    if let Some(text) = &ctx.props_type_text {
        add_text(text, &[]);
    }

    // What each top-level name is declared as, and which names the
    // component exports.
    struct Variable<'p, 'a> {
        annotation: Option<&'p TSType<'a>>,
        init: Option<&'p Expression<'a>>,
        is_const: bool,
    }
    let mut variables: HashMap<&str, Variable<'_, '_>> = HashMap::new();
    let mut functions: HashMap<&str, Vec<&Function<'_>>> = HashMap::new();
    let mut exported: Vec<&str> = Vec::new();
    let mut dispatcher_types: Vec<&TSType<'_>> = Vec::new();
    let mut events_declared = false;
    for stmt in &program.body {
        let (decl, is_export): (Option<&Declaration<'_>>, bool) = match stmt {
            Statement::ExportNamedDeclaration(e) => {
                for specifier in &e.specifiers {
                    exported.push(specifier.local.name().as_str());
                }
                (None, true)
            }
            Statement::ExportDeclaration(e) => (Some(&e.declaration), true),
            _ => (stmt.as_declaration(), false),
        };
        match decl {
            Some(Declaration::VariableDeclaration(v)) => {
                for d in &v.declarations {
                    // An untyped `$props()`: the `as T` of each default.
                    if ctx.untyped_props_type.is_some()
                        && ctx.is_ts
                        && is_props_rune_call(d.init.as_ref())
                        && let BindingPattern::ObjectPattern(pattern) = &d.id
                    {
                        for property in &pattern.properties {
                            let BindingPattern::AssignmentPattern(with_default) = &property.value
                            else {
                                continue;
                            };
                            if let Expression::TSAsExpression(cast) =
                                bindable_argument(&with_default.right)
                            {
                                add(&cast.type_annotation, generics);
                            }
                        }
                    }
                    // A typed event dispatcher's events.
                    if let Some(Expression::CallExpression(call)) = &d.init
                        && matches!(&call.callee, Expression::Identifier(id) if id.name == "createEventDispatcher")
                        && let Some(arguments) = &call.type_arguments
                        && let Some(events) = arguments.params.first()
                    {
                        // Kept apart: it counts only without `$$Events`.
                        dispatcher_types.push(events);
                    }
                    let BindingPattern::BindingIdentifier(id) = &d.id else {
                        continue;
                    };
                    variables.insert(
                        id.name.as_str(),
                        Variable {
                            annotation: d.type_annotation.as_ref().map(|ta| &ta.type_annotation),
                            init: d.init.as_ref(),
                            is_const: v.kind == VariableDeclarationKind::Const,
                        },
                    );
                    if is_export {
                        exported.push(id.name.as_str());
                    }
                }
            }
            Some(Declaration::FunctionDeclaration(f)) => {
                if let Some(id) = &f.id {
                    functions.entry(id.name.as_str()).or_default().push(f);
                    if is_export {
                        exported.push(id.name.as_str());
                    }
                }
            }
            Some(Declaration::TSInterfaceDeclaration(i)) if i.id.name == "$$Events" => {
                events_declared = true;
            }
            Some(Declaration::TSTypeAliasDeclaration(t)) if t.id.name == "$$Events" => {
                events_declared = true;
            }
            _ => {}
        }
    }
    if !events_declared {
        for events in dispatcher_types {
            add(events, generics);
        }
    }
    if !ctx.is_ts {
        return roots;
    }
    for name in exported {
        if let Some(variable) = variables.get(name) {
            if let Some(annotation) = variable.annotation {
                add(annotation, generics);
            } else if variable.is_const {
                // A function's signature is the member's type.
                let signature = match variable.init {
                    Some(Expression::ArrowFunctionExpression(arrow)) => Some(Signature {
                        type_parameters: arrow.type_parameters.as_deref(),
                        params: &arrow.params,
                        return_type: arrow.return_type.as_ref().map(|ta| &ta.type_annotation),
                        own_name: None,
                    }),
                    Some(Expression::FunctionExpression(function)) => {
                        Some(Signature::of(function, true))
                    }
                    _ => None,
                };
                if let Some(types) = signature.and_then(|s| s.type_nodes()) {
                    let allowed = types.allowed(generics);
                    for ty in types.nodes {
                        add(ty, &allowed);
                    }
                }
            }
            continue;
        }
        let Some(declarations) = functions.get(name) else {
            continue;
        };
        // The overload signatures, when there are any, else the
        // function's own.
        let overloads: Vec<&&Function<'_>> =
            declarations.iter().filter(|f| f.body.is_none()).collect();
        let signatures: Vec<&&Function<'_>> = if overloads.is_empty() {
            declarations.iter().collect()
        } else {
            overloads
        };
        let all: Option<Vec<SignatureTypes<'_, '_>>> = signatures
            .iter()
            .map(|f| Signature::of(f, false).type_nodes())
            .collect();
        for types in all.into_iter().flatten() {
            let allowed = types.allowed(generics);
            for ty in types.nodes {
                add(ty, &allowed);
            }
        }
    }
    roots
}

fn is_props_rune_call(init: Option<&Expression<'_>>) -> bool {
    matches!(init, Some(Expression::CallExpression(call))
        if matches!(&call.callee, Expression::Identifier(id) if id.name == "$props"))
}

/// The default of a prop: what `$bindable(…)` wraps, else the
/// expression itself.
fn bindable_argument<'e, 'a>(default: &'e Expression<'a>) -> &'e Expression<'a> {
    if let Expression::CallExpression(call) = default
        && matches!(&call.callee, Expression::Identifier(id) if id.name == "$bindable")
        && let Some(Argument::SpreadElement(_)) | None = call.arguments.first()
    {
        return default;
    }
    if let Expression::CallExpression(call) = default
        && matches!(&call.callee, Expression::Identifier(id) if id.name == "$bindable")
        && let Some(first) = call.arguments.first().and_then(|a| a.as_expression())
    {
        return first;
    }
    default
}

/// A function's signature, as far as its static type is concerned
/// (upstream `buildCallableSignatureParts`).
struct Signature<'p, 'a> {
    type_parameters: Option<&'p TSTypeParameterDeclaration<'a>>,
    params: &'p FormalParameters<'a>,
    return_type: Option<&'p TSType<'a>>,
    /// A function expression's own name, in scope in its signature.
    own_name: Option<&'p str>,
}

/// The types a signature names, and its own type parameters.
struct SignatureTypes<'p, 'a> {
    nodes: Vec<&'p TSType<'a>>,
    local_type_params: Vec<SmolStr>,
}

impl SignatureTypes<'_, '_> {
    fn allowed(&self, generics: &[SmolStr]) -> Vec<SmolStr> {
        let mut allowed = generics.to_vec();
        allowed.extend(self.local_type_params.iter().cloned());
        allowed
    }
}

impl<'p, 'a> Signature<'p, 'a> {
    fn of(function: &'p Function<'a>, expression: bool) -> Self {
        Signature {
            type_parameters: function.type_parameters.as_deref(),
            params: &function.params,
            return_type: function.return_type.as_ref().map(|ta| &ta.type_annotation),
            own_name: function
                .id
                .as_ref()
                .filter(|_| expression)
                .map(|id| id.name.as_str()),
        }
    }

    /// `None` when the signature's type is not statically known: no
    /// return type, a parameter with neither a type nor a literal
    /// default, or a type that reads (`typeof`) a name only the
    /// function's own scope has.
    fn type_nodes(&self) -> Option<SignatureTypes<'p, 'a>> {
        let mut nodes = vec![self.return_type?];
        let mut local_type_params = Vec::new();
        for param in self.type_parameters.iter().flat_map(|d| d.params.iter()) {
            local_type_params.push(SmolStr::from(param.name.name.as_str()));
            nodes.extend(param.constraint.as_ref());
            nodes.extend(param.default.as_ref());
        }
        let mut scope_names: Vec<SmolStr> = self.own_name.map(SmolStr::from).into_iter().collect();
        for item in &self.params.items {
            match &item.type_annotation {
                Some(annotation) => nodes.push(&annotation.type_annotation),
                None => {
                    widened_literal_type(item.initializer.as_deref()?)?;
                }
            }
            if !matches!(item.pattern, BindingPattern::BindingIdentifier(_)) {
                crate::process_instance_script_content::collect_binding_pattern_names(
                    &item.pattern,
                    &mut scope_names,
                );
            }
        }
        if let Some(rest) = &self.params.rest {
            nodes.push(&rest.type_annotation.as_ref()?.type_annotation);
            if !matches!(rest.rest.argument, BindingPattern::BindingIdentifier(_)) {
                crate::process_instance_script_content::collect_binding_pattern_names(
                    &rest.rest.argument,
                    &mut scope_names,
                );
            }
        }
        if !scope_names.is_empty()
            && nodes.iter().any(|ty| {
                collect_type_deps(ty, &[], false)
                    .value_refs
                    .iter()
                    .any(|read| scope_names.contains(read))
            })
        {
            return None;
        }
        Some(SignatureTypes {
            nodes,
            local_type_params,
        })
    }
}

/// The type a literal initializer widens to (upstream
/// `synthesizeWidenedLiteralType`).
pub(crate) fn widened_literal_type(expression: &Expression<'_>) -> Option<&'static str> {
    use oxc_syntax::operator::UnaryOperator;
    match expression {
        Expression::StringLiteral(_) => Some("string"),
        Expression::TemplateLiteral(t) if t.expressions.is_empty() => Some("string"),
        Expression::NumericLiteral(_) => Some("number"),
        Expression::BigIntLiteral(_) => Some("bigint"),
        Expression::BooleanLiteral(_) => Some("boolean"),
        Expression::UnaryExpression(unary)
            if matches!(
                unary.operator,
                UnaryOperator::UnaryNegation | UnaryOperator::UnaryPlus
            ) =>
        {
            match &unary.argument {
                Expression::NumericLiteral(_) => Some("number"),
                Expression::BigIntLiteral(_) => Some("bigint"),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Which type declarations move to module scope.
pub fn decide(program: &Program<'_>, ctx: &HoistContext) -> HoistDecision {
    let hoist_all = ctx.hoist_all_public_types;
    let mut module_types = ctx
        .module_script
        .as_deref()
        .map(module_types)
        .unwrap_or_default();
    let mut disallowed_types: HashSet<SmolStr> = HashSet::new();
    let mut disallowed_values: HashSet<SmolStr> = HashSet::new();
    let mut interface_map: HashMap<SmolStr, Candidate> = HashMap::new();
    // Every top-level type declaration by name, for `$$Generic`
    // constraints (which move regardless of their dependencies).
    let mut all_types: Vec<(SmolStr, (usize, usize))> = Vec::new();

    for stmt in &program.body {
        let span = oxc_span::GetSpan::span(stmt);
        let span = (span.start as usize, span.end as usize);
        let decl: Option<&Declaration<'_>> = match stmt {
            Statement::ExportDeclaration(e) => Some(&e.declaration),
            _ => stmt.as_declaration(),
        };
        if let Statement::ImportDeclaration(import) = stmt {
            // Only a whole-clause `import type` shadows here; a
            // per-specifier `type` modifier does not (unlike in the
            // module script).
            if import.import_kind == ImportOrExportKind::Type {
                for spec in import.specifiers.iter().flatten() {
                    module_types.insert(SmolStr::from(spec.local().name.as_str()));
                }
            }
            continue;
        }
        let Some(decl) = decl else { continue };
        // A name the module script declares, or, for the content
        // mapper, one declared before in this script (a merged
        // interface, a duplicate): never split across scopes.
        let candidate = |name: SmolStr,
                         deps: TypeDeps,
                         disallowed_types: &mut HashSet<SmolStr>,
                         interface_map: &mut HashMap<SmolStr, Candidate>| {
            if module_types.contains(&name)
                || (hoist_all
                    && (disallowed_types.contains(&name) || interface_map.contains_key(&name)))
            {
                interface_map.remove(&name);
                disallowed_types.insert(name);
            } else {
                interface_map.insert(name, Candidate { deps, span });
            }
        };
        match decl {
            Declaration::TSInterfaceDeclaration(i) => {
                let name = SmolStr::from(i.id.name.as_str());
                all_types.push((name.clone(), span));
                let deps = crate::svelte2tsx_nodes::type_deps::collect_interface_deps(i, hoist_all);
                candidate(name, deps, &mut disallowed_types, &mut interface_map);
            }
            Declaration::TSTypeAliasDeclaration(t) => {
                let name = SmolStr::from(t.id.name.as_str());
                all_types.push((name.clone(), span));
                let deps = crate::svelte2tsx_nodes::type_deps::collect_alias_deps(t, hoist_all);
                candidate(name, deps, &mut disallowed_types, &mut interface_map);
            }
            Declaration::VariableDeclaration(v) => {
                for d in &v.declarations {
                    let mut names = Vec::new();
                    crate::process_instance_script_content::collect_binding_pattern_names(
                        &d.id, &mut names,
                    );
                    disallowed_values.extend(names);
                }
            }
            Declaration::FunctionDeclaration(f) => {
                if let Some(id) = &f.id {
                    disallowed_values.insert(SmolStr::from(id.name.as_str()));
                }
            }
            Declaration::ClassDeclaration(c) => {
                if let Some(id) = &c.id {
                    if hoist_all {
                        disallowed_types.insert(SmolStr::from(id.name.as_str()));
                    }
                    disallowed_values.insert(SmolStr::from(id.name.as_str()));
                }
            }
            Declaration::TSEnumDeclaration(e) => {
                if hoist_all {
                    disallowed_types.insert(SmolStr::from(e.id.name.as_str()));
                }
                disallowed_values.insert(SmolStr::from(e.id.name.as_str()));
            }
            Declaration::TSNamespaceDeclaration(n) => {
                disallowed_types.insert(SmolStr::from(n.id.name.as_str()));
                disallowed_values.insert(SmolStr::from(n.id.name.as_str()));
            }
            Declaration::TSGlobalDeclaration(_) => {
                disallowed_types.insert(SmolStr::new_static("global"));
                disallowed_values.insert(SmolStr::new_static("global"));
            }
            Declaration::TSExternalModuleDeclaration(_)
            | Declaration::TSImportEqualsDeclaration(_) => {}
        }
    }

    // Declarations a `$$Generic` constraint names move whatever they
    // depend on.
    let moved_for_generics: Vec<(SmolStr, (usize, usize))> = all_types
        .iter()
        .filter(|(name, _)| ctx.generic_constraints.iter().any(|c| c == name.as_str()))
        .cloned()
        .collect();
    let mut out: Vec<(usize, usize)> = moved_for_generics.iter().map(|(_, span)| *span).collect();
    let mut hoisted: HashSet<SmolStr> = moved_for_generics
        .iter()
        .map(|(name, _)| name.clone())
        .collect();

    disallowed_values.extend(ctx.accessed_stores.iter().cloned());
    if hoist_all {
        disallowed_values.extend(ctx.implicit_reactive_names.iter().cloned());
    }
    let public_roots = if hoist_all {
        public_type_roots(program, ctx)
    } else {
        HashSet::new()
    };

    let (props_name, props_deps) = match &ctx.props_type {
        PropsTypeShape::Untyped => (None, None),
        PropsTypeShape::Reference(root) => match interface_map.get(root) {
            Some(_) => (Some(root.clone()), None),
            None => (None, None),
        },
        PropsTypeShape::Inline(TypeDepsHandle(deps)) => (None, Some(deps)),
    };
    let mut props_alias_at_module = false;
    let mut props_alias_uses_generics = false;
    if hoist_all || props_name.is_some() || props_deps.is_some() {
        disallowed_types.extend(ctx.generic_names.iter().cloned());

        let mut hoistable: HashSet<SmolStr> = HashSet::new();
        // Visit in source order so the outcome is deterministic.
        let mut order: Vec<&SmolStr> = interface_map.keys().collect();
        order.sort_by_key(|n| interface_map[*n].span.0);
        let mut progress = true;
        while progress {
            progress = false;
            for name in &order {
                if hoistable.contains(*name) {
                    continue;
                }
                let deps = &interface_map[*name].deps;
                let mut can_hoist = true;
                let mut type_refs: Vec<&SmolStr> = deps.type_refs.iter().collect();
                type_refs.sort();
                for dep in type_refs {
                    if disallowed_types.contains(dep) {
                        disallowed_types.insert((*name).clone());
                        can_hoist = false;
                        break;
                    }
                    if interface_map.contains_key(dep) && !hoistable.contains(dep) {
                        can_hoist = false;
                    }
                }
                for dep in &deps.value_refs {
                    if !is_allowed_reference(&disallowed_values, dep) {
                        disallowed_types.insert((*name).clone());
                        can_hoist = false;
                        break;
                    }
                }
                if can_hoist {
                    hoistable.insert((*name).clone());
                    progress = true;
                }
            }
        }

        // The inline props type, which upstream names
        // `$$ComponentProps` and treats as one more declaration.
        let generics: HashSet<&SmolStr> = ctx.generic_names.iter().collect();
        let inline_hoistable = props_deps.is_some_and(|deps| {
            if hoist_all {
                deps.type_refs.iter().all(|dep| {
                    generics.contains(dep)
                        || (!disallowed_types.contains(dep)
                            && (!interface_map.contains_key(dep) || hoistable.contains(dep)))
                }) && deps
                    .value_refs
                    .iter()
                    .all(|dep| is_allowed_reference(&disallowed_values, dep))
            } else {
                deps.type_refs
                    .iter()
                    .chain(deps.value_refs.iter())
                    .all(|d| {
                        !disallowed_types.contains(d) && is_allowed_reference(&disallowed_values, d)
                    })
            }
        });
        let props_hoistable = match &props_name {
            Some(name) => hoistable.contains(name),
            None => inline_hoistable,
        };
        let should_hoist =
            props_hoistable || (hoist_all && public_roots.iter().any(|r| hoistable.contains(r)));
        if should_hoist {
            out.extend(hoistable.iter().map(|n| interface_map[n].span));
            hoisted.extend(hoistable.iter().cloned());
            if hoist_all && inline_hoistable {
                props_alias_at_module = true;
                props_alias_uses_generics = props_deps
                    .is_some_and(|deps| deps.type_refs.iter().any(|dep| generics.contains(dep)));
            }
        }
    }

    out.sort_unstable();
    out.dedup();
    let mut decision = HoistDecision {
        spans: out,
        props_alias_at_module,
        props_alias_uses_generics,
        disallowed_types,
        disallowed_values,
        declared: interface_map.keys().cloned().collect(),
        hoisted,
    };
    // The alias of an untyped `$props()` has no type parameters, so it
    // moves only when nothing it names is one, or stays in the function.
    if hoist_all
        && let Some(text) = &ctx.untyped_props_type
        && decision.can_reference_at_module_level(text, &[])
    {
        decision.props_alias_at_module = true;
    }
    decision
}
