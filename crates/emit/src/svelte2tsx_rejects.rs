//! Components svelte2tsx refuses to convert.
//!
//! svelte2tsx throws on a handful of script declarations it cannot
//! give a meaning to. svelte-check catches the throw, writes no overlay
//! for the file and relies on the Svelte compiler for any error
//! (`svelte-check/src/incremental.ts`), so such a file reports no
//! TypeScript diagnostics of its own, and importers see it only through
//! Svelte's `*.svelte` module wildcard. [`svelte2tsx_rejects`] tells
//! the caller to do the same.
//!
//! The throws, each checked on every node of the script, nested ones
//! included:
//!
//! - instance script: a `type X = $$Generic<…>` alias when the script
//!   tag also has a `generics` attribute, or when the alias passes more
//!   than one type argument (`nodes/Generics.ts`);
//! - instance script: a `$$Events` interface or alias naming an event
//!   by anything other than an identifier, a string literal, or a
//!   computed reference to a top-level string constant
//!   (`nodes/ComponentEvents.ts`);
//! - module script: a `generics` attribute on its tag, or any
//!   `$$Generic` alias or `$$Events` / `$$Slots` / `$$Props` interface
//!   or alias (`processModuleScriptTag.ts`);
//! - instance script: the same for a member of the type literal a
//!   `createEventDispatcher` imported from `svelte` is called with
//!   (`const d = createEventDispatcher<{ … }>()`);
//! - instance script: an `export *` with no `as` name
//!   (`nodes/ExportedNames.ts` `handleExportDeclaration` asks the kind
//!   of an export clause that is not there);
//! - template: a `<slot>` whose first attribute called `name` is a bare
//!   `name` or a directive (`slot.ts` `handleSlot` reads
//!   `value[0].raw` off a value that is `true` or missing);
//! - template: a direct child of a component whose first attribute
//!   called `slot` is a bare `slot` (`svelteAst.ts` `getSlotName`
//!   reads `.raw` off `true[0]`);
//! - template: an element with an attribute called `is` whose text
//!   cannot be read, a directive or a value opening with an expression
//!   (`Element.ts` `isCustomElement`);
//! - template: a `use:` action on a component, `<svelte:self>` or
//!   `<svelte:component>` (the action handler calls `addAction`, which
//!   only elements have);
//! - template: a `let:` whose value is an object literal with a spread,
//!   on a component or on a component's direct child that names a slot
//!   (`handleScopeAndResolveForSlot.ts` hands the object to periscopic's
//!   `extract_identifiers`, which reads the missing `value` of the
//!   spread).

use oxc_ast::ast::{
    Declaration, Expression, Program, PropertyKey, Statement, TSInterfaceDeclaration, TSSignature,
    TSType, TSTypeAliasDeclaration, TSTypeName,
};
use oxc_ast_visit::{Visit, walk};
use svn_analyze::template_scope::{TemplateScopeVisitor, walk_with_visitor};
use svn_parser::{
    Attribute, Component, Document, Element, Fragment, Node, ParsedScript, ScriptSection,
    SvelteElement, SvelteElementKind,
};

/// Would svelte2tsx throw while converting this component?
pub(crate) fn svelte2tsx_rejects(
    doc: &Document<'_>,
    fragment: &Fragment,
    parsed_instance: Option<&ParsedScript<'_>>,
    parsed_module: Option<&ParsedScript<'_>>,
) -> bool {
    let mut template = TemplateProbe {
        source: doc.source,
        rejected: false,
    };
    walk_with_visitor(fragment, doc.source, &mut template);
    if template.rejected {
        return true;
    }
    if doc.module_script.as_ref().is_some_and(has_generics_attr) {
        return true;
    }
    if let Some(module) = parsed_module {
        let mut probe = ModuleProbe { rejected: false };
        probe.visit_program(&module.program);
        if probe.rejected {
            return true;
        }
    }
    if let Some(instance) = parsed_instance {
        let mut probe = InstanceProbe {
            program: &instance.program,
            generics_attr: doc.instance_script.as_ref().is_some_and(has_generics_attr),
            rejected: false,
            error: None,
        };
        probe.visit_program(&instance.program);
        if probe.rejected {
            return true;
        }
    }
    false
}

/// svelte2tsx's error for an instance script it refuses, where it gives
/// the error a range: an event named by something it cannot read
/// (`ComponentEvents.ts` `throwError`), at that name. `None` when the
/// template or the module script is what it throws on first, or when
/// what it throws names no place (a `$$Generic` it rejects, an
/// `export *`).
pub(crate) fn instance_script_error(
    doc: &Document<'_>,
    fragment: &Fragment,
    parsed_instance: Option<&ParsedScript<'_>>,
    parsed_module: Option<&ParsedScript<'_>>,
) -> Option<ConversionError> {
    if svelte2tsx_rejects(doc, fragment, None, parsed_module) {
        return None;
    }
    let script = doc.instance_script.as_ref()?;
    let instance = parsed_instance?;
    let mut probe = InstanceProbe {
        program: &instance.program,
        generics_attr: has_generics_attr(script),
        rejected: false,
        error: None,
    };
    probe.visit_program(&instance.program);
    let base = script.content_range.start;
    probe.error.map(|error| ConversionError {
        start: base + error.start,
        end: base + error.end,
        message: error.message,
    })
}

/// The error svelte2tsx throws for a component it refuses to convert,
/// where it is one of those it raises itself with a message and a
/// range (byte offsets into the component's source).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversionError {
    pub start: u32,
    pub end: u32,
    pub message: String,
}

/// svelte2tsx's error for a module script it refuses: a `generics`
/// attribute on its tag, or the first `$$Generic` alias or `$$Events` /
/// `$$Slots` / `$$Props` declaration in it
/// (`processModuleScriptTag.ts`). `None` when the template is what
/// svelte2tsx throws on first (it converts the template before the
/// scripts), or the module script is not the reason.
pub(crate) fn module_script_error(
    doc: &Document<'_>,
    fragment: &Fragment,
    parsed_module: Option<&ParsedScript<'_>>,
) -> Option<ConversionError> {
    let mut template = TemplateProbe {
        source: doc.source,
        rejected: false,
    };
    walk_with_visitor(fragment, doc.source, &mut template);
    if template.rejected {
        return None;
    }
    let script = doc.module_script.as_ref()?;
    if has_generics_attr(script) {
        // `htmlx.indexOf('generics', script.start)`: the first place the
        // word appears from the tag on, eight characters long.
        let from = script.open_tag_range.start as usize;
        let at = (from + doc.source.get(from..)?.find("generics")?) as u32;
        return Some(ConversionError {
            start: at,
            end: at + 8,
            message: "The generics attribute is only allowed on the instance script".into(),
        });
    }
    let mut probe = ModuleErrorProbe {
        base: script.content_range.start,
        exported_from: None,
        error: None,
    };
    probe.visit_program(&parsed_module?.program);
    probe.error
}

/// Finds the first declaration [`ModuleProbe`] rejects, in the order
/// svelte2tsx walks the script (each node before its children), with the
/// message it throws there.
struct ModuleErrorProbe {
    /// Where the script's content starts in the component.
    base: u32,
    /// The start of the `export` a declaration being visited sits
    /// directly under: TypeScript's declaration node starts at its
    /// modifiers, where ours starts after the `export`.
    exported_from: Option<u32>,
    error: Option<ConversionError>,
}

impl ModuleErrorProbe {
    fn report(&mut self, start: u32, end: u32, message: String) {
        if self.error.is_none() {
            self.error = Some(ConversionError {
                start: self.base + start,
                end: self.base + end,
                message,
            });
        }
    }

    fn declared_only_in_instance(name: &str) -> Option<String> {
        // Checked in this order at each node.
        ["$$Events", "$$Slots", "$$Props"]
            .into_iter()
            .find(|special| *special == name)
            .map(|special| format!("{special} can only be declared in the instance script"))
    }
}

impl<'a> Visit<'a> for ModuleErrorProbe {
    fn visit_export_declaration(&mut self, it: &oxc_ast::ast::ExportDeclaration<'a>) {
        self.exported_from = Some(it.span.start);
        walk::walk_export_declaration(self, it);
        self.exported_from = None;
    }

    fn visit_ts_type_alias_declaration(&mut self, it: &TSTypeAliasDeclaration<'a>) {
        let start = self.exported_from.take().unwrap_or(it.span.start);
        if generic_alias_arity(it).is_some() {
            self.report(
                start,
                it.span.end,
                "$$Generic declarations are only allowed in the instance script".into(),
            );
        } else if let Some(message) = Self::declared_only_in_instance(it.id.name.as_str()) {
            self.report(start, it.span.end, message);
        }
        walk::walk_ts_type_alias_declaration(self, it);
    }

    fn visit_ts_interface_declaration(&mut self, it: &TSInterfaceDeclaration<'a>) {
        let start = self.exported_from.take().unwrap_or(it.span.start);
        if let Some(message) = Self::declared_only_in_instance(it.id.name.as_str()) {
            self.report(start, it.span.end, message);
        }
        walk::walk_ts_interface_declaration(self, it);
    }
}

/// A `generics` attribute with a non-empty value — a valueless or empty
/// one declares nothing and is ignored upstream.
fn has_generics_attr(script: &ScriptSection<'_>) -> bool {
    script
        .attrs
        .iter()
        .any(|a| a.name == "generics" && a.value.as_deref().is_some_and(|v| !v.is_empty()))
}

/// The `$$Generic` reference an alias is declared as, if any.
fn generic_alias_arity(alias: &TSTypeAliasDeclaration<'_>) -> Option<usize> {
    let TSType::TSTypeReference(reference) = &alias.type_annotation else {
        return None;
    };
    let TSTypeName::IdentifierReference(name) = &reference.type_name else {
        return None;
    };
    (name.name == "$$Generic").then(|| {
        reference
            .type_arguments
            .as_ref()
            .map_or(0, |args| args.params.len())
    })
}

/// The first attribute written with `name` (a directive by the name
/// after its prefix), as svelte2tsx's `attributes.find` sees them.
fn first_named<'a>(attributes: &'a [Attribute], name: &str) -> Option<&'a Attribute> {
    attributes.iter().find(|a| match a {
        Attribute::Plain(p) => p.name == name,
        Attribute::Expression(x) => x.name == name,
        Attribute::Shorthand(x) => x.name == name,
        Attribute::Directive(d) => d.name == name,
        Attribute::Spread(_) | Attribute::Attach(_) | Attribute::Comment(_) => false,
    })
}

/// svelte2tsx's list of SVG attribute names (`svgattributes.ts`): the
/// names it never lowercases, and so never asks about the element for.
const SVG_ATTRIBUTES: &str = "\
    accent-height accumulate additive alignment-baseline allowReorder alphabetic amplitude \
    arabic-form ascent attributeName attributeType autoReverse azimuth baseFrequency \
    baseline-shift baseProfile bbox begin bias by calcMode cap-height class clip \
    clipPathUnits clip-path clip-rule color color-interpolation color-interpolation-filters \
    color-profile color-rendering contentScriptType contentStyleType cursor cx cy d \
    decelerate descent diffuseConstant direction display divisor dominant-baseline dur dx dy \
    edgeMode elevation enable-background end exponent externalResourcesRequired fill fill- \
    opacity fill-rule filter filterRes filterUnits flood-color flood-opacity font-family \
    font-size font-size-adjust font-stretch font-style font-variant font-weight format from \
    fr fx fy g1 g2 glyph-name glyph-orientation-horizontal glyph-orientation-vertical \
    glyphRef gradientTransform gradientUnits hanging height href horiz-adv-x horiz-origin-x \
    id ideographic image-rendering in in2 intercept k k1 k2 k3 k4 kernelMatrix \
    kernelUnitLength kerning keyPoints keySplines keyTimes lang lengthAdjust letter-spacing \
    lighting-color limitingConeAngle local marker-end marker-mid marker-start markerHeight \
    markerUnits markerWidth mask maskContentUnits maskUnits mathematical max media method \
    min mode name numOctaves offset onabort onactivate onbegin onclick onend onerror \
    onfocusin onfocusout onload onmousedown onmousemove onmouseout onmouseover onmouseup \
    onrepeat onresize onscroll onunload opacity operator order orient orientation origin \
    overflow overline-position overline-thickness panose-1 paint-order pathLength \
    patternContentUnits patternTransform patternUnits pointer-events points pointsAtX \
    pointsAtY pointsAtZ preserveAlpha preserveAspectRatio primitiveUnits r radius refX refY \
    rendering-intent repeatCount repeatDur requiredExtensions requiredFeatures restart \
    result rotate rx ry scale seed shape-rendering slope spacing specularConstant \
    specularExponent speed spreadMethod startOffset stdDeviation stemh stemv stitchTiles \
    stop-color stop-opacity strikethrough-position strikethrough-thickness string stroke \
    stroke-dasharray stroke-dashoffset stroke-linecap stroke-linejoin stroke-miterlimit \
    stroke-opacity stroke-width style surfaceScale systemLanguage tabindex tableValues \
    target targetX targetY text-anchor text-decoration text-rendering textLength to \
    transform type u1 u2 underline-position underline-thickness unicode unicode-bidi \
    unicode-range units-per-em v-alphabetic v-hanging v-ideographic v-mathematical values \
    version vert-adv-y vert-origin-x vert-origin-y viewBox viewTarget visibility width \
    widths word-spacing writing-mode x x-height x1 x2 xChannelSelector xlink:actuate \
    xlink:arcrole xlink:href xlink:role xlink:show xlink:title xlink:type xml:base xml:lang \
    xml:space y y1 y2 yChannelSelector z zoomAndPan \
    ";

/// Does svelte2tsx throw asking whether this element is a custom
/// element? For each attribute it may lowercase (one not in its SVG
/// list) it reads the text of the first attribute called `is`, to look
/// for a dash. That text is missing when the `is` is a directive
/// (`class:is`) or its value opens with an expression (`is={x}`).
fn unreadable_is_attribute(element: &Element) -> bool {
    if element.name.contains('-') || element.name.eq_ignore_ascii_case("!doctype") {
        return false;
    }
    let unreadable = match first_named(&element.attributes, "is") {
        Some(Attribute::Directive(_) | Attribute::Expression(_) | Attribute::Shorthand(_)) => true,
        Some(Attribute::Plain(p)) => p.value.as_ref().is_some_and(|v| {
            !matches!(
                v.parts.first(),
                None | Some(svn_parser::AttrValuePart::Text { .. })
            )
        }),
        _ => false,
    };
    unreadable
        && element.attributes.iter().any(|a| {
            let name = match a {
                Attribute::Plain(p) => p.name.as_str(),
                Attribute::Expression(x) => x.name.as_str(),
                Attribute::Shorthand(x) => x.name.as_str(),
                _ => return false,
            };
            !SVG_ATTRIBUTES.split(' ').any(|svg| svg == name)
        })
}

struct TemplateProbe<'s> {
    source: &'s str,
    rejected: bool,
}

impl TemplateProbe<'_> {
    /// A component's own `let:` directives, and its direct children's
    /// slot names and (when they name a slot) `let:` directives.
    fn check_component(&mut self, attributes: &[Attribute], children: &Fragment) {
        if self.has_spreading_let(attributes)
            || attributes.iter().any(|a| {
                matches!(a, Attribute::Directive(d) if d.kind == svn_parser::DirectiveKind::Use)
            })
        {
            self.rejected = true;
        }
        for child in &children.nodes {
            let attributes = match child {
                Node::Element(e) => &e.attributes,
                Node::Component(c) => &c.attributes,
                Node::SvelteElement(e) => &e.attributes,
                _ => continue,
            };
            if let Some(Attribute::Plain(p)) = first_named(attributes, "slot") {
                match &p.value {
                    None => self.rejected = true,
                    Some(v) => {
                        let named = matches!(
                            v.parts.first(),
                            Some(svn_parser::AttrValuePart::Text { range }) if range.start < range.end
                        );
                        if named && self.has_spreading_let(attributes) {
                            self.rejected = true;
                        }
                    }
                }
            }
        }
    }

    /// Does a `let:` directive's value read as an object literal with a
    /// spread?
    fn has_spreading_let(&self, attributes: &[Attribute]) -> bool {
        attributes.iter().any(|a| {
            let Attribute::Directive(d) = a else {
                return false;
            };
            let (svn_parser::DirectiveKind::Let, Some(svn_parser::DirectiveValue::Expression { expression_range, .. })) =
                (d.kind, &d.value)
            else {
                return false;
            };
            let Some(text) = self
                .source
                .get(expression_range.start as usize..expression_range.end as usize)
            else {
                return false;
            };
            let allocator = oxc_allocator::Allocator::default();
            let wrapped = format!("({text})");
            let parsed =
                svn_parser::parse_script_body(&allocator, &wrapped, svn_parser::ScriptLang::Ts);
            let Some(Statement::ExpressionStatement(stmt)) = parsed.program.body.first() else {
                return false;
            };
            let expr = stmt.expression.without_parentheses();
            matches!(
                expr,
                Expression::ObjectExpression(obj)
                    if obj.properties.iter().any(|p| matches!(p, oxc_ast::ast::ObjectPropertyKind::SpreadProperty(_)))
            )
        })
    }
}

impl TemplateScopeVisitor for TemplateProbe<'_> {
    fn visit_element(&mut self, element: &Element) {
        if element.name != "slot" {
            if unreadable_is_attribute(element) {
                self.rejected = true;
            }
            return;
        }
        let unreadable = match first_named(&element.attributes, "name") {
            Some(Attribute::Plain(p)) => p.value.is_none(),
            Some(Attribute::Directive(_)) => true,
            _ => false,
        };
        if unreadable {
            self.rejected = true;
        }
    }

    fn visit_component(&mut self, component: &Component) {
        self.check_component(&component.attributes, &component.children);
    }

    fn visit_svelte_element(&mut self, element: &SvelteElement) {
        if matches!(
            element.kind,
            SvelteElementKind::SelfRef | SvelteElementKind::Component
        ) {
            self.check_component(&element.attributes, &element.children);
        }
    }
}

struct ModuleProbe {
    rejected: bool,
}

impl<'a> Visit<'a> for ModuleProbe {
    fn visit_ts_type_alias_declaration(&mut self, it: &TSTypeAliasDeclaration<'a>) {
        if generic_alias_arity(it).is_some()
            || matches!(it.id.name.as_str(), "$$Events" | "$$Slots" | "$$Props")
        {
            self.rejected = true;
        }
        walk::walk_ts_type_alias_declaration(self, it);
    }

    fn visit_ts_interface_declaration(&mut self, it: &TSInterfaceDeclaration<'a>) {
        if matches!(it.id.name.as_str(), "$$Events" | "$$Slots" | "$$Props") {
            self.rejected = true;
        }
        walk::walk_ts_interface_declaration(self, it);
    }
}

struct InstanceProbe<'p, 'a> {
    program: &'p Program<'a>,
    generics_attr: bool,
    rejected: bool,
    /// The error of the first rejection, when svelte2tsx gives it a
    /// range (offsets into the script).
    error: Option<ConversionError>,
}

impl<'a> Visit<'a> for InstanceProbe<'_, 'a> {
    fn visit_ts_type_alias_declaration(&mut self, it: &TSTypeAliasDeclaration<'a>) {
        if let Some(arity) = generic_alias_arity(it)
            && (self.generics_attr || arity > 1)
        {
            self.rejected = true;
        }
        if it.id.name == "$$Events" {
            let members: Vec<&TSSignature<'a>> = match &it.type_annotation {
                TSType::TSTypeLiteral(lit) => lit.members.iter().collect(),
                TSType::TSIntersectionType(i) => i
                    .types
                    .iter()
                    .filter_map(|t| match t {
                        TSType::TSTypeLiteral(lit) => Some(lit.members.iter()),
                        _ => None,
                    })
                    .flatten()
                    .collect(),
                _ => Vec::new(),
            };
            self.check_event_names(members);
        }
        walk::walk_ts_type_alias_declaration(self, it);
    }

    fn visit_ts_interface_declaration(&mut self, it: &TSInterfaceDeclaration<'a>) {
        if it.id.name == "$$Events" {
            self.check_event_names(it.body.body.iter().collect());
        }
        walk::walk_ts_interface_declaration(self, it);
    }

    fn visit_variable_declarator(&mut self, it: &oxc_ast::ast::VariableDeclarator<'a>) {
        if it.id.get_binding_identifier().is_some()
            && let Some(Expression::CallExpression(call)) = &it.init
            && let Expression::Identifier(callee) = &call.callee
            && self.event_dispatcher_import() == Some(callee.name.as_str())
            && let Some(TSType::TSTypeLiteral(lit)) =
                call.type_arguments.as_ref().and_then(|t| t.params.first())
        {
            self.check_event_names(lit.members.iter().collect());
        }
        walk::walk_variable_declarator(self, it);
    }

    fn visit_export_all_declaration(&mut self, it: &oxc_ast::ast::ExportAllDeclaration<'a>) {
        if it.exported.is_none() {
            self.rejected = true;
        }
    }
}

impl InstanceProbe<'_, '_> {
    /// The local name of `createEventDispatcher` in the first import
    /// from `svelte` that names it.
    fn event_dispatcher_import(&self) -> Option<&str> {
        self.program.body.iter().find_map(|stmt| {
            let Statement::ImportDeclaration(import) = stmt else {
                return None;
            };
            if import.source.value != "svelte" {
                return None;
            }
            import
                .specifiers
                .as_ref()?
                .iter()
                .find_map(|spec| match spec {
                    oxc_ast::ast::ImportDeclarationSpecifier::ImportSpecifier(named)
                        if named.imported.name() == "createEventDispatcher" =>
                    {
                        Some(named.local.name.as_str())
                    }
                    _ => None,
                })
        })
    }

    /// Reject the script at the first member whose event svelte2tsx
    /// cannot name, with its error on that name: for a computed name,
    /// the brackets included.
    fn check_event_names(&mut self, members: Vec<&TSSignature<'_>>) {
        let Some(TSSignature::TSPropertySignature(prop)) =
            members.into_iter().find(|m| !self.event_name_ok(m))
        else {
            return;
        };
        if !self.rejected {
            use oxc_span::GetSpan;
            let text = self.program.source_text;
            let key = prop.key.span();
            let (mut start, mut end) = (key.start as usize, key.end as usize);
            if text[..start].trim_end().ends_with('[') {
                if let Some(open) = text[..start].rfind('[') {
                    start = open;
                }
                if let Some(close) = text[end..].find(']') {
                    end += close + 1;
                }
            }
            self.error = Some(ConversionError {
                start: start as u32,
                end: end as u32,
                message: "The ComponentEvents interface can only have properties of type \
                          Identifier, StringLiteral or ComputedPropertyName. In case of \
                          ComputedPropertyName, it must be a const declared within the component \
                          and initialized with a string."
                    .into(),
            });
        }
        self.rejected = true;
    }

    /// Can upstream name the event a `$$Events` member declares? Only
    /// property signatures are read.
    fn event_name_ok(&self, member: &TSSignature<'_>) -> bool {
        let TSSignature::TSPropertySignature(prop) = member else {
            return true;
        };
        match &prop.key {
            PropertyKey::StaticIdentifier(_) | PropertyKey::StaticStringLiteral(_) => true,
            PropertyKey::Identifier(id) => self.top_level_string_const(&id.name),
            _ => false,
        }
    }

    /// Is `name` a top-level variable of the script initialised with a
    /// string literal? The first top-level declaration of the name
    /// decides.
    fn top_level_string_const(&self, name: &str) -> bool {
        for stmt in &self.program.body {
            let decl = match stmt {
                Statement::VariableDeclaration(d) => d,
                Statement::ExportDeclaration(e) => match &e.declaration {
                    Declaration::VariableDeclaration(d) => d,
                    _ => continue,
                },
                _ => continue,
            };
            if let Some(found) = decl
                .declarations
                .iter()
                .find(|d| d.id.get_identifier_name().is_some_and(|n| n == name))
            {
                return matches!(found.init, Some(Expression::StringLiteral(_)));
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rejects(src: &str) -> bool {
        let (doc, _) = svn_parser::parse_sections(src);
        let (fragment, _) = svn_parser::parse_all_template_runs(src, &doc.template.text_runs);
        let alloc_i = oxc_allocator::Allocator::default();
        let alloc_m = oxc_allocator::Allocator::default();
        let instance = doc
            .instance_script
            .as_ref()
            .map(|s| svn_parser::parse_script_body(&alloc_i, s.content, s.lang));
        let module = doc
            .module_script
            .as_ref()
            .map(|s| svn_parser::parse_script_body(&alloc_m, s.content, s.lang));
        svelte2tsx_rejects(&doc, &fragment, instance.as_ref(), module.as_ref())
    }

    #[test]
    fn unreadable_slot_names() {
        assert!(rejects("<slot name></slot>"));
        assert!(rejects("<slot on:name></slot>"));
        assert!(rejects("{#if a}<slot bind:name={x}></slot>{/if}"));
        assert!(!rejects("<slot name=\"\"></slot><slot name={n}></slot>"));
        assert!(!rejects("<slot {name}></slot><slot foo></slot>"));
    }

    #[test]
    fn bare_slot_attribute_under_a_component() {
        assert!(rejects("<C><div slot></div></C>"));
        assert!(rejects("<C><C slot /></C>"));
        assert!(rejects("<C><svelte:fragment slot></svelte:fragment></C>"));
        assert!(rejects("<svelte:self><div slot></div></svelte:self>"));
        assert!(rejects(
            "<svelte:component this={C}><div slot></div></svelte:component>"
        ));
        assert!(!rejects("<C>{#if x}<div slot></div>{/if}</C>"));
        assert!(!rejects("<div><div slot></div></div>"));
        assert!(!rejects("<C><div slot=\"\"></div><div slot={x}></div></C>"));
        assert!(!rejects("<C><div on:slot slot></div></C>"));
    }

    #[test]
    fn action_on_a_component() {
        assert!(rejects("<C use:act />"));
        assert!(rejects("<svelte:self use:act />"));
        assert!(!rejects("<div use:act></div><svelte:window use:act />"));
    }

    #[test]
    fn object_spread_in_a_resolved_let() {
        assert!(rejects("<C let:item={{ a, ...rest }} />"));
        assert!(rejects(
            "<C><div slot=\"x\" let:item={{ ...rest }}></div></C>"
        ));
        assert!(!rejects("<C let:item={[a, ...rest]} />"));
        assert!(!rejects("<div><span let:item={{ ...rest }}></span></div>"));
        assert!(!rejects("<C><div let:item={{ ...rest }}></div></C>"));
    }

    #[test]
    fn generic_aliases() {
        assert!(!rejects(
            "<script lang=\"ts\">type T = $$Generic<string>;</script>"
        ));
        assert!(rejects(
            "<script lang=\"ts\">type T = $$Generic<A, B>;</script>"
        ));
        assert!(rejects(
            "<script lang=\"ts\" generics=\"U\">type T = $$Generic;</script>"
        ));
        assert!(!rejects(
            "<script lang=\"ts\" generics=\"\">type T = $$Generic;</script>"
        ));
        assert!(rejects(
            "<script lang=\"ts\">function f() { type T = $$Generic<A, B>; }</script>"
        ));
    }

    #[test]
    fn module_script_declarations() {
        assert!(rejects(
            "<script lang=\"ts\" context=\"module\">interface $$Props {}</script>"
        ));
        assert!(rejects(
            "<script lang=\"ts\" module>function f() { type $$Slots = {}; }</script>"
        ));
        assert!(rejects(
            "<script lang=\"ts\" module generics=\"T\"></script><script lang=\"ts\"></script>"
        ));
        assert!(!rejects(
            "<script lang=\"ts\" module>interface Props {}</script>"
        ));
    }

    #[test]
    fn event_names() {
        assert!(!rejects(
            "<script lang=\"ts\">interface $$Events { a: Event; 'b-c': Event; m(): void }</script>"
        ));
        assert!(!rejects(
            "<script lang=\"ts\">const K = 'k'; interface $$Events { [K]: Event }</script>"
        ));
        assert!(rejects(
            "<script lang=\"ts\">let K = 1; interface $$Events { [K]: Event }</script>"
        ));
        assert!(rejects(
            "<script lang=\"ts\">interface $$Events { ['k']: Event }</script>"
        ));
        assert!(rejects(
            "<script lang=\"ts\">type $$Events = Base & { 1: Event };</script>"
        ));
    }

    #[test]
    fn export_of_everything_from_a_module() {
        assert!(rejects(
            "<script lang=\"ts\">export * from \"./x\";</script>"
        ));
        assert!(rejects("<script>export * from \"./x\";</script>"));
        assert!(rejects(
            "<script lang=\"ts\">export type * from \"./x\";</script>"
        ));
        assert!(rejects(
            "<script lang=\"ts\">namespace N { export * from \"./x\"; }</script>"
        ));
        assert!(!rejects(
            "<script lang=\"ts\">export * as ns from \"./x\";</script>"
        ));
        assert!(!rejects(
            "<script lang=\"ts\" module>export * from \"./x\";</script>"
        ));
    }
}
