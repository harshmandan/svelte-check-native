//! The component's type, written out without reading it off the render
//! function.
//!
//! Under `isolatedDeclarations` TypeScript wants every exported
//! variable annotated, so for the TypeScript 7.1 content mapper
//! svelte2tsx annotates a component's default export when it can spell
//! the props, events, slots and exports from the source alone
//! (`ExportedNames.getStaticPropsType` / `getStaticExportsType`,
//! `ComponentEvents.toTypeString`, `addComponentExport.ts`'s
//! `getStaticSlotsType`). Where it cannot (an export without a type, a
//! type that names something only the render function has, `$$Props`,
//! `$$Events`, `$$Slots`, slot props) the export stays as inferred and
//! TypeScript reports it.
//!
//! Every piece is `None` when it is not statically known.

use oxc_ast::ast::{
    BindingPattern, Declaration, Expression, FormalParameters, Function, Program, Statement,
    TSTypeParameterDeclaration, VariableDeclarationKind,
};
use oxc_span::GetSpan;
use smol_str::SmolStr;

use crate::process_instance_script_content::ExportedLocalInfo;
use crate::svelte2tsx_nodes::hoistable_interfaces::{HoistDecision, widened_literal_type};

/// How the component's props are declared.
pub(crate) enum PropsFacts<'a> {
    /// `$props()` with a type that got the `$$ComponentProps` alias:
    /// whether the alias is at module scope, and the generics it is
    /// referenced with.
    Alias {
        at_module: bool,
        generic_arguments: Option<&'a str>,
    },
    /// `$props()` typed by a reference to a named type: its text.
    Reference(&'a str),
    /// `$props()` typed by a JSDoc comment.
    Comment,
    /// Runes mode without a `$props()` call.
    NoProps,
    /// Not runes mode: props are the exports. `uses_props_interface`
    /// is a declared `$$Props`.
    Legacy { uses_props_interface: bool },
}

/// One bubbled event, in source order: its name and which event map types it, or `None`
/// for one bubbled from a component (its type is read off that
/// component, never static).
pub(crate) struct Bubbled<'a> {
    pub name: &'a str,
    pub dom_map: Option<&'static str>,
}

pub(crate) struct EventsFacts<'a> {
    /// A declared `$$Events`.
    pub events_interface: bool,
    /// The type argument of each `createEventDispatcher<T>()`.
    pub typed_dispatchers: &'a [String],
    pub bubbled: Vec<Bubbled<'a>>,
    /// Names an untyped dispatcher is called with.
    pub dispatched: &'a [String],
    /// svelte2tsx `events.hasStrictEvents()`.
    pub strict: bool,
    /// svelte2tsx `events.hasEvents()`.
    pub has_events: bool,
}

pub(crate) struct StaticInputs<'a> {
    /// The instance script as written, and its text.
    pub program: Option<&'a Program<'a>>,
    pub content: &'a str,
    pub exports: &'a [ExportedLocalInfo],
    pub hoist: Option<&'a HoistDecision>,
    pub generic_names: &'a [SmolStr],
    pub runes_mode: bool,
    /// The scripts are TypeScript. A JavaScript component's exports
    /// are never written out: their types are in JSDoc, if anywhere.
    pub is_ts: bool,
    pub props: PropsFacts<'a>,
    /// The component reads `$$props` or `$$restProps`.
    pub can_have_any_prop: bool,
    pub uses_accessors: bool,
    pub events: EventsFacts<'a>,
    /// Each `<slot>`: its name and whether it passes props.
    pub slots: Vec<(&'a str, bool)>,
    /// A declared `$$Slots`.
    pub uses_slots_interface: bool,
    /// The template has a `<slot>`.
    pub uses_slots: bool,
    /// The `$bindable()` props, by prop name.
    pub bindings: Vec<&'a str>,
    /// A SvelteKit route file, whose `export const snapshot` is typed
    /// by the route's generated types.
    pub kit_route_file: bool,
}

/// The statically known surfaces of a component.
pub(crate) struct StaticSurfaces {
    pub props: String,
    pub events: Option<String>,
    pub slots: Option<String>,
    pub exports: String,
    pub bindings: String,
}

impl StaticInputs<'_> {
    fn can_reference(&self, type_text: &str, allowed: &[SmolStr]) -> bool {
        self.hoist
            .is_none_or(|hoist| hoist.can_reference_at_module_level(type_text, allowed))
    }

    /// svelte2tsx `getStaticPropsType`.
    pub(crate) fn props_type(&self) -> Option<String> {
        match &self.props {
            PropsFacts::Alias {
                at_module,
                generic_arguments,
            } => at_module.then(|| match generic_arguments {
                Some(arguments) => format!("$$ComponentProps<{arguments}>"),
                None => "$$ComponentProps".to_string(),
            }),
            PropsFacts::Reference(text) => self
                .can_reference(text, self.generic_names)
                .then(|| (*text).to_string()),
            PropsFacts::Comment => None,
            PropsFacts::NoProps => Some("Record<string, never>".to_string()),
            PropsFacts::Legacy {
                uses_props_interface,
            } => {
                if *uses_props_interface {
                    return None;
                }
                if self.exports.is_empty() {
                    return Some(
                        if self.can_have_any_prop {
                            "Record<string, any>"
                        } else {
                            "Record<string, never>"
                        }
                        .to_string(),
                    );
                }
                if !self.is_ts {
                    return None;
                }
                let entries: Vec<&ExportedLocalInfo> = self.exports.iter().collect();
                let object = self.object_type(&entries, false)?;
                Some(if self.can_have_any_prop {
                    format!("{object} & Record<string, any>")
                } else {
                    object
                })
            }
        }
    }

    /// svelte2tsx `getStaticExportsType`.
    pub(crate) fn exports_type(&self) -> Option<String> {
        let needs_accessors = self.uses_accessors && !self.exports.is_empty() && !self.runes_mode;
        let entries: Vec<&ExportedLocalInfo> = self
            .exports
            .iter()
            .filter(|e| needs_accessors || !e.is_let || (self.runes_mode && e.is_named_export))
            .collect();
        if entries.is_empty() {
            return Some("{}".to_string());
        }
        if !self.is_ts {
            return None;
        }
        self.object_type(&entries, true)
    }

    /// svelte2tsx `createStaticObjectType`: `{ name: Type, … }` from
    /// each entry's declared type, else from what its declaration says
    /// without inference.
    fn object_type(&self, entries: &[&ExportedLocalInfo], force_required: bool) -> Option<String> {
        let mut parts: Vec<String> = Vec::with_capacity(entries.len());
        // A name is one member however often it is declared (the
        // overloads of a function): svelte2tsx keeps its exports by
        // name.
        let mut seen: Vec<&SmolStr> = Vec::new();
        for entry in entries {
            if seen.contains(&&entry.name) {
                continue;
            }
            seen.push(&entry.name);
            let name = entry.exported_as.as_ref().unwrap_or(&entry.name);
            // A `let` without an initializer has to be passed.
            let required = force_required || (entry.is_let && !entry.has_init);
            let key = format!("{name}{}", if required { "" } else { "?" });
            if let Some(declared) = &entry.type_source {
                if !self.can_reference(declared, self.generic_names) {
                    return None;
                }
                parts.push(format!("{key}: {declared}"));
                continue;
            }
            let synthesized = self.synthesized_type(entry)?;
            for scope in &synthesized.scopes {
                let mut allowed = self.generic_names.to_vec();
                allowed.extend(scope.local_type_params.iter().cloned());
                if !scope
                    .type_texts
                    .iter()
                    .all(|text| self.can_reference(text, &allowed))
                {
                    return None;
                }
            }
            parts.push(format!("{key}: {}", synthesized.text));
        }
        Some(format!("{{ {} }}", parts.join(", ")))
    }

    /// svelte2tsx `computeSynthesizedStaticType`: the type of an export
    /// that has no annotation, where its declaration states it: a
    /// function's signature, a `const` literal, or the widened type of
    /// a `let`'s literal initializer.
    fn synthesized_type(&self, entry: &ExportedLocalInfo) -> Option<Synthesized> {
        let program = self.program?;
        let name = entry.name.as_str();
        let kit_snapshot = self.kit_route_file && name == "snapshot";
        let mut functions: Vec<&Function<'_>> = Vec::new();
        let mut variable: Option<(&Expression<'_>, bool)> = None;
        for statement in &program.body {
            let declaration = match statement {
                Statement::ExportDeclaration(e) => Some(&e.declaration),
                _ => statement.as_declaration(),
            };
            match declaration {
                Some(Declaration::FunctionDeclaration(f))
                    if f.id.as_ref().is_some_and(|id| id.name == name) =>
                {
                    functions.push(f);
                }
                Some(Declaration::VariableDeclaration(v)) => {
                    for declarator in &v.declarations {
                        if let BindingPattern::BindingIdentifier(id) = &declarator.id
                            && id.name == name
                            && let Some(init) = &declarator.init
                        {
                            variable = Some((init, v.kind == VariableDeclarationKind::Const));
                        }
                    }
                }
                _ => {}
            }
        }
        if !functions.is_empty() {
            // The overload signatures, when there are any.
            let overloads: Vec<&&Function<'_>> =
                functions.iter().filter(|f| f.body.is_none()).collect();
            let signatures: Vec<&&Function<'_>> = if overloads.is_empty() {
                functions.iter().collect()
            } else {
                overloads
            };
            let parts: Vec<SignatureParts> = signatures
                .iter()
                .map(|f| {
                    self.signature_parts(
                        f.type_parameters.as_deref(),
                        &f.params,
                        f.return_type.as_ref().map(|r| r.type_annotation.span()),
                        None,
                    )
                })
                .collect::<Option<_>>()?;
            if let [only] = parts.as_slice() {
                return Some(Synthesized {
                    text: only.arrow(),
                    scopes: vec![only.scope()],
                });
            }
            return Some(Synthesized {
                text: format!(
                    "{{ {} }}",
                    parts
                        .iter()
                        .map(SignatureParts::member)
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
                scopes: parts.iter().map(SignatureParts::scope).collect(),
            });
        }
        let (init, is_const) = variable?;
        if is_const && kit_snapshot {
            return Some(Synthesized {
                text: "import('./$types.js').Snapshot".to_string(),
                scopes: Vec::new(),
            });
        }
        if is_const {
            let callable = match init {
                Expression::ArrowFunctionExpression(arrow) => Some(self.signature_parts(
                    arrow.type_parameters.as_deref(),
                    &arrow.params,
                    arrow.return_type.as_ref().map(|r| r.type_annotation.span()),
                    None,
                )),
                Expression::FunctionExpression(function) => Some(
                    self.signature_parts(
                        function.type_parameters.as_deref(),
                        &function.params,
                        function
                            .return_type
                            .as_ref()
                            .map(|r| r.type_annotation.span()),
                        function.id.as_ref().map(|id| id.name.as_str()),
                    ),
                ),
                _ => None,
            };
            if let Some(parts) = callable {
                let parts = parts?;
                return Some(Synthesized {
                    text: parts.arrow(),
                    scopes: vec![parts.scope()],
                });
            }
            return const_literal_type(init, self.content).map(|text| Synthesized {
                text,
                scopes: Vec::new(),
            });
        }
        if entry.is_let {
            return widened_literal_type(init).map(|text| Synthesized {
                text: text.to_string(),
                scopes: Vec::new(),
            });
        }
        None
    }

    fn text(&self, span: oxc_span::Span) -> &str {
        &self.content[span.start as usize..span.end as usize]
    }

    /// svelte2tsx `buildCallableSignatureParts`.
    fn signature_parts(
        &self,
        type_parameters: Option<&TSTypeParameterDeclaration<'_>>,
        params: &FormalParameters<'_>,
        return_type: Option<oxc_span::Span>,
        own_name: Option<&str>,
    ) -> Option<SignatureParts> {
        let return_type = self.text(return_type?).to_string();
        let mut type_texts = vec![return_type.clone()];
        let mut local_type_params = Vec::new();
        let mut type_params: Vec<&str> = Vec::new();
        for param in type_parameters.iter().flat_map(|d| d.params.iter()) {
            local_type_params.push(SmolStr::from(param.name.name.as_str()));
            if let Some(constraint) = &param.constraint {
                type_texts.push(self.text(constraint.span()).to_string());
            }
            if let Some(default) = &param.default {
                type_texts.push(self.text(default.span()).to_string());
            }
            type_params.push(self.text(param.span));
        }
        // A parameter with a default is optional only when no required
        // one follows it.
        let count = params.items.len();
        let mut later_required = vec![false; count];
        let mut seen_required = params.rest.is_some();
        for (index, item) in params.items.iter().enumerate().rev() {
            later_required[index] = seen_required;
            if !item.optional && item.initializer.is_none() {
                seen_required = true;
            }
        }
        let mut scope_names: Vec<SmolStr> = own_name.map(SmolStr::from).into_iter().collect();
        let mut written: Vec<String> = Vec::with_capacity(count + 1);
        for (index, item) in params.items.iter().enumerate() {
            let type_text = match &item.type_annotation {
                Some(annotation) => {
                    let text = self.text(annotation.type_annotation.span()).to_string();
                    type_texts.push(text.clone());
                    text
                }
                None => widened_literal_type(item.initializer.as_deref()?)?.to_string(),
            };
            let name = match &item.pattern {
                BindingPattern::BindingIdentifier(id) => id.name.to_string(),
                pattern => {
                    crate::process_instance_script_content::collect_binding_pattern_names(
                        pattern,
                        &mut scope_names,
                    );
                    format!("arg{index}")
                }
            };
            let optional = item.optional || (item.initializer.is_some() && !later_required[index]);
            let needs_undefined =
                item.initializer.is_some() && later_required[index] && !item.optional;
            written.push(format!(
                "{name}{}: {}",
                if optional { "?" } else { "" },
                if needs_undefined {
                    format!("({type_text}) | undefined")
                } else {
                    type_text
                }
            ));
        }
        if let Some(rest) = &params.rest {
            let annotation = rest.type_annotation.as_ref()?;
            let text = self.text(annotation.type_annotation.span()).to_string();
            type_texts.push(text.clone());
            let name = match &rest.rest.argument {
                BindingPattern::BindingIdentifier(id) => id.name.to_string(),
                pattern => {
                    crate::process_instance_script_content::collect_binding_pattern_names(
                        pattern,
                        &mut scope_names,
                    );
                    format!("arg{count}")
                }
            };
            written.push(format!("...{name}: {text}"));
        }
        // A type that reads (`typeof`) a name only the function's own
        // scope has cannot be written outside it.
        if !scope_names.is_empty() && type_texts.iter().any(|text| reads_any(text, &scope_names)) {
            return None;
        }
        Some(SignatureParts {
            type_params: if type_params.is_empty() {
                String::new()
            } else {
                format!("<{}>", type_params.join(", "))
            },
            params: written,
            return_type,
            type_texts,
            local_type_params,
        })
    }

    /// svelte2tsx `ComponentEvents.toTypeString`.
    pub(crate) fn events_type(&self, strict: bool, allowed: &[SmolStr]) -> Option<String> {
        let events = &self.events;
        if events.events_interface {
            return None;
        }
        let base: Option<String> = if !events.typed_dispatchers.is_empty() {
            // Several typed dispatchers, or one beside bubbled or
            // dispatched events, overwrite each other key by key: not a
            // type that can be written down.
            let [typing] = events.typed_dispatchers else {
                return None;
            };
            if !events.bubbled.is_empty() || !events.dispatched.is_empty() {
                return None;
            }
            if !self.can_reference(typing, allowed) {
                return None;
            }
            Some(format!(
                "{{ [Key in keyof ({typing})]: CustomEvent<({typing})[Key]> }}"
            ))
        } else {
            // Each bubbled name once, at its first place. An element's
            // event replaces what was bubbled under the name before; a
            // component's is added to it (svelte2tsx `EventHandler`).
            let mut entries: Vec<(&str, Vec<Option<&str>>)> = Vec::new();
            for bubbled in &events.bubbled {
                let at = match entries.iter().position(|(name, _)| *name == bubbled.name) {
                    Some(at) => at,
                    None => {
                        entries.push((bubbled.name, Vec::new()));
                        entries.len() - 1
                    }
                };
                match bubbled.dom_map {
                    Some(map) => entries[at].1 = vec![Some(map)],
                    None => entries[at].1.push(None),
                }
            }
            let mut written: Vec<String> = Vec::with_capacity(entries.len());
            for (name, maps) in &entries {
                if events
                    .dispatched
                    .iter()
                    .any(|dispatched| dispatched == name)
                {
                    return None;
                }
                let types: Vec<String> = maps
                    .iter()
                    .map(|map| Some(format!("{}['{name}']", (*map)?)))
                    .collect::<Option<_>>()?;
                written.push(format!("'{name}': {}", types.join(" | ")));
            }
            let mut seen: Vec<&str> = Vec::new();
            for name in events.dispatched {
                if !seen.contains(&name.as_str()) {
                    seen.push(name);
                    written.push(format!("'{name}': CustomEvent<any>"));
                }
            }
            (!written.is_empty()).then(|| format!("{{ {} }}", written.join(", ")))
        };
        const ANY_EVENT: &str = "{ [evt: string]: CustomEvent<any> }";
        Some(match (strict, base) {
            (false, Some(base)) => format!("{base} & {ANY_EVENT}"),
            (false, None) => ANY_EVENT.to_string(),
            (true, base) => base.unwrap_or_else(|| "{}".to_string()),
        })
    }

    /// `addComponentExport.ts`'s `getStaticSlotsType`: the slots are
    /// known when none of them passes a prop.
    pub(crate) fn slots_type(&self) -> Option<String> {
        if self.uses_slots_interface {
            return None;
        }
        if self.slots.is_empty() {
            return Some("{}".to_string());
        }
        let mut names: Vec<&str> = Vec::new();
        for (name, has_props) in &self.slots {
            if *has_props {
                return None;
            }
            if !names.contains(name) {
                names.push(name);
            }
        }
        Some(format!(
            "{{{}}}",
            names
                .iter()
                .map(|name| format!("'{name}': {{}}"))
                .collect::<Vec<_>>()
                .join(", ")
        ))
    }

    /// svelte2tsx `createBindingsTypeStr`.
    pub(crate) fn bindings_type(&self) -> String {
        if !self.runes_mode {
            return "string".to_string();
        }
        if self.bindings.is_empty() {
            return "\"\"".to_string();
        }
        self.bindings
            .iter()
            .map(|name| json_string(name))
            .collect::<Vec<_>>()
            .join(" | ")
    }

    /// Props and exports, which every annotation needs, with the events
    /// and slots where they are known.
    pub(crate) fn surfaces(
        &self,
        strict_events: bool,
        allowed: &[SmolStr],
    ) -> Option<StaticSurfaces> {
        Some(StaticSurfaces {
            props: self.props_type()?,
            exports: self.exports_type()?,
            events: self.events_type(strict_events, allowed),
            slots: self.slots_type(),
            bindings: self.bindings_type(),
        })
    }
}

/// The type of an export without an annotation, and what it names: per
/// signature, the types written in it and its own type parameters.
struct Synthesized {
    text: String,
    scopes: Vec<TypeScope>,
}

struct TypeScope {
    type_texts: Vec<String>,
    local_type_params: Vec<SmolStr>,
}

struct SignatureParts {
    type_params: String,
    params: Vec<String>,
    return_type: String,
    type_texts: Vec<String>,
    local_type_params: Vec<SmolStr>,
}

impl SignatureParts {
    fn arrow(&self) -> String {
        format!(
            "{}({}) => {}",
            self.type_params,
            self.params.join(", "),
            self.return_type
        )
    }

    fn member(&self) -> String {
        format!(
            "{}({}): {}",
            self.type_params,
            self.params.join(", "),
            self.return_type
        )
    }

    fn scope(&self) -> TypeScope {
        TypeScope {
            type_texts: self.type_texts.clone(),
            local_type_params: self.local_type_params.clone(),
        }
    }
}

/// Whether a type reads one of `names` through `typeof`.
fn reads_any(type_text: &str, names: &[SmolStr]) -> bool {
    let wrapped = format!("type __svn_probe = {type_text};");
    let alloc = oxc_allocator::Allocator::default();
    let parsed = svn_parser::parse_script_body(&alloc, &wrapped, svn_parser::ScriptLang::Ts);
    let Some(Statement::TSTypeAliasDeclaration(alias)) = parsed.program.body.first() else {
        return false;
    };
    crate::svelte2tsx_nodes::type_deps::collect_type_deps(&alias.type_annotation, &[], false)
        .value_refs
        .iter()
        .any(|read| names.contains(read))
}

/// svelte2tsx `synthesizeConstLiteralType`: the literal type of a
/// `const`'s initializer.
fn const_literal_type(expression: &Expression<'_>, content: &str) -> Option<String> {
    use oxc_syntax::operator::UnaryOperator;
    let text = |span: oxc_span::Span| content[span.start as usize..span.end as usize].to_string();
    match expression {
        Expression::StringLiteral(literal) => Some(json_string(literal.value.as_str()?)),
        Expression::TemplateLiteral(template) if template.expressions.is_empty() => {
            let cooked = template.quasis.first()?.value.cooked.as_ref()?;
            Some(json_string(cooked.as_str()?))
        }
        Expression::NumericLiteral(literal) => Some(text(literal.span)),
        Expression::BigIntLiteral(literal) => Some(text(literal.span)),
        Expression::BooleanLiteral(literal) => Some(literal.value.to_string()),
        Expression::UnaryExpression(unary)
            if matches!(
                unary.operator,
                UnaryOperator::UnaryNegation | UnaryOperator::UnaryPlus
            ) && matches!(
                unary.argument,
                Expression::NumericLiteral(_) | Expression::BigIntLiteral(_)
            ) =>
        {
            let sign = if unary.operator == UnaryOperator::UnaryNegation {
                "-"
            } else {
                ""
            };
            Some(format!("{sign}{}", text(unary.argument.span())))
        }
        _ => None,
    }
}

/// A string as a JSON string literal, which is also a TypeScript one.
fn json_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
