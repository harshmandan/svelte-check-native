//! Type-dependency collection for the type-hoisting decision.
//!
//! Port of upstream svelte2tsx's `collectTypeDependencies`
//! (`language-tools/packages/svelte2tsx/src/svelte2tsx/nodes/HoistableInterfaces.ts`):
//! walking a type, every type reference contributes the left-most
//! identifier of its name to the type dependencies, and every `typeof`
//! query contributes the left-most identifier of its expression to the
//! value dependencies. Nothing else — property keys, parameter names
//! and the like — is a dependency.
//!
//! For the TypeScript 7.1 content mapper svelte2tsx reads more
//! (`hoistAllPublicTypes`), because there every type the component's
//! public surface names moves to module scope, not only the ones a
//! typed `$props()` reaches: a declaration's own type-parameter
//! constraints, the signatures written directly on an interface, the
//! values a computed property name reads, and the scopes of the type
//! parameters a function type, a mapped type or an `infer` introduces.
//!
//! The walk is over `oxc`'s TS-type AST (architecture rule #1). Every
//! `TSType` variant is matched explicitly so the compiler fails when
//! oxc adds one we haven't decided on.

use std::collections::HashSet;

use oxc_ast::ast::{
    Expression, FormalParameters, PropertyKey, TSInterfaceDeclaration, TSSignature, TSTupleElement,
    TSType, TSTypeAliasDeclaration, TSTypeAnnotation, TSTypeName, TSTypeParameterDeclaration,
    TSTypeQueryExprName,
};
use smol_str::SmolStr;

/// What a type declaration depends on.
#[derive(Debug, Default, Clone)]
pub(crate) struct TypeDeps {
    /// Roots of the type references in the declaration, minus the
    /// declaration's own name and its own type parameters.
    pub type_refs: HashSet<SmolStr>,
    /// Roots of the `typeof` queries in the declaration.
    pub value_refs: HashSet<SmolStr>,
}

/// One collection: where the dependencies go, the name of the
/// declaration being read (a reference to itself is not a dependency),
/// and whether the content mapper's wider reading applies.
struct Walk<'o> {
    out: &'o mut TypeDeps,
    root: Option<&'o str>,
    hoist_all: bool,
}

/// The type parameters in scope: a reference to one is not a
/// dependency.
type Locals = Vec<SmolStr>;

fn param_names(params: Option<&TSTypeParameterDeclaration<'_>>) -> Locals {
    params
        .iter()
        .flat_map(|p| p.params.iter())
        .map(|param| SmolStr::from(param.name.name.as_str()))
        .collect()
}

/// Dependencies of `type Foo<…> = …`: everything in the aliased type.
pub(crate) fn collect_alias_deps(decl: &TSTypeAliasDeclaration<'_>, hoist_all: bool) -> TypeDeps {
    let mut out = TypeDeps::default();
    let locals = param_names(decl.type_parameters.as_deref());
    let mut walk = Walk {
        out: &mut out,
        root: Some(decl.id.name.as_str()),
        hoist_all,
    };
    if hoist_all {
        walk.type_params(decl.type_parameters.as_deref(), &locals);
    }
    walk.ty(&decl.type_annotation, &locals);
    out
}

/// Dependencies of `interface Foo<…> extends … { … }`. Upstream reads
/// only the interface's property types, its index signatures and its
/// `extends` clauses; method, call and construct signatures directly
/// on the interface contribute nothing, except for the content mapper.
pub(crate) fn collect_interface_deps(
    decl: &TSInterfaceDeclaration<'_>,
    hoist_all: bool,
) -> TypeDeps {
    let mut out = TypeDeps::default();
    let locals = param_names(decl.type_parameters.as_deref());
    let mut walk = Walk {
        out: &mut out,
        root: Some(decl.id.name.as_str()),
        hoist_all,
    };
    if hoist_all {
        walk.type_params(decl.type_parameters.as_deref(), &locals);
    }
    for sig in &decl.body.body {
        match sig {
            TSSignature::TSPropertySignature(s) => {
                if hoist_all {
                    walk.computed_key(&s.key);
                }
                if let Some(ta) = &s.type_annotation {
                    walk.annotation(ta, &locals);
                }
            }
            TSSignature::TSIndexSignature(s) => {
                walk.annotation(&s.type_annotation, &locals);
                walk.annotation(&s.parameter.type_annotation, &locals);
            }
            TSSignature::TSCallSignatureDeclaration(_)
            | TSSignature::TSConstructSignatureDeclaration(_)
            | TSSignature::TSMethodSignature(_) => {
                if hoist_all {
                    walk.signature(sig, &locals);
                }
            }
        }
    }
    for heritage in &decl.extends {
        // Only a plain identifier names a dependency here; a dotted
        // `extends ns.Base` is an expression, not a type reference.
        if let TSTypeName::IdentifierReference(id) = &heritage.type_name
            && !locals.iter().any(|local| local == id.name.as_str())
        {
            walk.out.type_refs.insert(SmolStr::from(id.name.as_str()));
        }
        if let Some(args) = &heritage.type_arguments {
            for arg in &args.params {
                walk.ty(arg, &locals);
            }
        }
    }
    // The interface's own name is not excluded in an `extends` clause
    // upstream either, but one that extends itself is an error anyway.
    out.type_refs.remove(decl.id.name.as_str());
    out
}

/// Dependencies of a free-standing type, such as a `$props()`
/// annotation, with `allowed` type parameters in scope.
pub(crate) fn collect_type_deps(ty: &TSType<'_>, allowed: &[SmolStr], hoist_all: bool) -> TypeDeps {
    let mut out = TypeDeps::default();
    Walk {
        out: &mut out,
        root: None,
        hoist_all,
    }
    .ty(ty, &allowed.to_vec());
    out
}

impl Walk<'_> {
    fn ty(&mut self, ty: &TSType<'_>, locals: &Locals) {
        match ty {
            TSType::TSAnyKeyword(_)
            | TSType::TSBigIntKeyword(_)
            | TSType::TSBooleanKeyword(_)
            | TSType::TSIntrinsicKeyword(_)
            | TSType::TSNeverKeyword(_)
            | TSType::TSNullKeyword(_)
            | TSType::TSNumberKeyword(_)
            | TSType::TSObjectKeyword(_)
            | TSType::TSStringKeyword(_)
            | TSType::TSSymbolKeyword(_)
            | TSType::TSUndefinedKeyword(_)
            | TSType::TSUnknownKeyword(_)
            | TSType::TSVoidKeyword(_)
            | TSType::TSThisType(_)
            | TSType::TSLiteralType(_)
            | TSType::JSDocUnknownType(_) => {}

            TSType::TSArrayType(t) => self.ty(&t.element_type, locals),
            TSType::TSConditionalType(t) => {
                self.ty(&t.check_type, locals);
                self.ty(&t.extends_type, locals);
                if self.hoist_all {
                    // What `infer X` names is in scope in the true
                    // branch alone.
                    let mut inferred = locals.clone();
                    let before = inferred.len();
                    collect_inferred(&t.extends_type, &mut inferred);
                    if inferred.len() > before {
                        self.ty(&t.true_type, &inferred);
                    } else {
                        self.ty(&t.true_type, locals);
                    }
                } else {
                    self.ty(&t.true_type, locals);
                }
                self.ty(&t.false_type, locals);
            }
            TSType::TSConstructorType(t) => {
                let scope = self.scope(t.type_parameters.as_deref(), locals);
                let locals = scope.as_ref().unwrap_or(locals);
                self.type_params(t.type_parameters.as_deref(), locals);
                self.params(&t.params, locals);
                self.annotation(&t.return_type, locals);
            }
            TSType::TSFunctionType(t) => {
                let scope = self.scope(t.type_parameters.as_deref(), locals);
                let locals = scope.as_ref().unwrap_or(locals);
                self.type_params(t.type_parameters.as_deref(), locals);
                if let Some(this_param) = &t.this_param
                    && let Some(ta) = &this_param.type_annotation
                {
                    self.annotation(ta, locals);
                }
                self.params(&t.params, locals);
                self.annotation(&t.return_type, locals);
            }
            TSType::TSImportType(t) => {
                if let Some(args) = &t.type_arguments {
                    for arg in &args.params {
                        self.ty(arg, locals);
                    }
                }
            }
            TSType::TSIndexedAccessType(t) => {
                self.ty(&t.object_type, locals);
                self.ty(&t.index_type, locals);
            }
            TSType::TSInferType(t) => {
                if let Some(constraint) = &t.type_parameter.constraint {
                    self.ty(constraint, locals);
                }
                if let Some(default) = &t.type_parameter.default {
                    self.ty(default, locals);
                }
            }
            TSType::TSIntersectionType(t) => {
                for member in &t.types {
                    self.ty(member, locals);
                }
            }
            TSType::TSMappedType(t) => {
                self.ty(&t.constraint, locals);
                // The mapped key is in scope in the `as` clause and in
                // the member type.
                let mut scope = locals.clone();
                let locals = if self.hoist_all {
                    scope.push(SmolStr::from(t.key.name.as_str()));
                    &scope
                } else {
                    locals
                };
                if let Some(name_type) = &t.name_type {
                    self.ty(name_type, locals);
                }
                if let Some(type_annotation) = &t.type_annotation {
                    self.ty(type_annotation, locals);
                }
            }
            TSType::TSNamedTupleMember(t) => self.tuple_element(&t.element_type, locals),
            TSType::TSTemplateLiteralType(t) => {
                for member in &t.types {
                    self.ty(member, locals);
                }
            }
            TSType::TSTupleType(t) => {
                for el in &t.element_types {
                    self.tuple_element(el, locals);
                }
            }
            TSType::TSTypeLiteral(t) => {
                for sig in &t.members {
                    self.signature(sig, locals);
                }
            }
            TSType::TSTypeOperatorType(t) => self.ty(&t.type_annotation, locals),
            TSType::TSTypePredicate(t) => {
                if let Some(ta) = &t.type_annotation {
                    self.annotation(ta, locals);
                }
            }
            TSType::TSTypeQuery(t) => {
                if let Some(root) = t.expr_name.as_ts_type_name().map(entity_name_root) {
                    self.out.value_refs.insert(root);
                }
                if let TSTypeQueryExprName::TSImportType(import) = &t.expr_name
                    && let Some(args) = &import.type_arguments
                {
                    for arg in &args.params {
                        self.ty(arg, locals);
                    }
                }
                if let Some(args) = &t.type_arguments {
                    for arg in &args.params {
                        self.ty(arg, locals);
                    }
                }
            }
            TSType::TSTypeReference(t) => {
                let name = entity_name_root(&t.type_name);
                if self.root != Some(name.as_str()) && !locals.contains(&name) {
                    self.out.type_refs.insert(name);
                }
                if let Some(args) = &t.type_arguments {
                    for arg in &args.params {
                        self.ty(arg, locals);
                    }
                }
            }
            TSType::TSUnionType(t) => {
                for member in &t.types {
                    self.ty(member, locals);
                }
            }
            TSType::TSParenthesizedType(t) => self.ty(&t.type_annotation, locals),
            TSType::JSDocNullableType(t) => self.ty(&t.type_annotation, locals),
            TSType::JSDocNonNullableType(t) => self.ty(&t.type_annotation, locals),
        }
    }

    /// The scope a signature's own type parameters open, for the
    /// content mapper.
    fn scope(
        &self,
        params: Option<&TSTypeParameterDeclaration<'_>>,
        locals: &Locals,
    ) -> Option<Locals> {
        let own = param_names(params);
        (self.hoist_all && !own.is_empty()).then(|| {
            let mut scope = locals.clone();
            scope.extend(own);
            scope
        })
    }

    fn signature(&mut self, sig: &TSSignature<'_>, locals: &Locals) {
        match sig {
            TSSignature::TSIndexSignature(s) => {
                self.annotation(&s.parameter.type_annotation, locals);
                self.annotation(&s.type_annotation, locals);
            }
            TSSignature::TSPropertySignature(s) => {
                if self.hoist_all {
                    self.computed_key(&s.key);
                }
                if let Some(ta) = &s.type_annotation {
                    self.annotation(ta, locals);
                }
            }
            TSSignature::TSCallSignatureDeclaration(s) => {
                let scope = self.scope(s.type_parameters.as_deref(), locals);
                let locals = scope.as_ref().unwrap_or(locals);
                self.type_params(s.type_parameters.as_deref(), locals);
                self.params(&s.params, locals);
                if let Some(ta) = &s.return_type {
                    self.annotation(ta, locals);
                }
            }
            TSSignature::TSConstructSignatureDeclaration(s) => {
                let scope = self.scope(s.type_parameters.as_deref(), locals);
                let locals = scope.as_ref().unwrap_or(locals);
                self.type_params(s.type_parameters.as_deref(), locals);
                self.params(&s.params, locals);
                if let Some(ta) = &s.return_type {
                    self.annotation(ta, locals);
                }
            }
            TSSignature::TSMethodSignature(s) => {
                if self.hoist_all {
                    self.computed_key(&s.key);
                }
                let scope = self.scope(s.type_parameters.as_deref(), locals);
                let locals = scope.as_ref().unwrap_or(locals);
                self.type_params(s.type_parameters.as_deref(), locals);
                self.params(&s.params, locals);
                if let Some(ta) = &s.return_type {
                    self.annotation(ta, locals);
                }
            }
        }
    }

    /// A computed property name reads values: every identifier in it
    /// that is not the member name of a property access. A key that is
    /// not computed is a name or a literal, with no identifier to read.
    fn computed_key(&mut self, key: &PropertyKey<'_>) {
        use oxc_ast_visit::Visit;
        struct Identifiers<'o>(&'o mut HashSet<SmolStr>);
        impl<'a> Visit<'a> for Identifiers<'_> {
            fn visit_identifier_reference(&mut self, id: &oxc_ast::ast::IdentifierReference<'a>) {
                self.0.insert(SmolStr::from(id.name.as_str()));
            }
        }
        if let Some(expression) = key.as_expression() {
            let expression: &Expression<'_> = expression;
            Identifiers(&mut self.out.value_refs).visit_expression(expression);
        }
    }

    fn type_params(&mut self, decl: Option<&TSTypeParameterDeclaration<'_>>, locals: &Locals) {
        for param in decl.iter().flat_map(|d| d.params.iter()) {
            if let Some(constraint) = &param.constraint {
                self.ty(constraint, locals);
            }
            if let Some(default) = &param.default {
                self.ty(default, locals);
            }
        }
    }

    fn params(&mut self, params: &FormalParameters<'_>, locals: &Locals) {
        for item in &params.items {
            if let Some(ta) = &item.type_annotation {
                self.annotation(ta, locals);
            }
        }
        if let Some(rest) = &params.rest
            && let Some(ta) = &rest.type_annotation
        {
            self.annotation(ta, locals);
        }
    }

    fn annotation(&mut self, ta: &TSTypeAnnotation<'_>, locals: &Locals) {
        self.ty(&ta.type_annotation, locals);
    }

    fn tuple_element(&mut self, el: &TSTupleElement<'_>, locals: &Locals) {
        match el {
            TSTupleElement::TSOptionalType(t) => self.ty(&t.type_annotation, locals),
            TSTupleElement::TSRestType(t) => self.ty(&t.type_annotation, locals),
            // All remaining variants are inherited `TSType` variants.
            _ => {
                if let Some(ty) = el.as_ts_type() {
                    self.ty(ty, locals);
                }
            }
        }
    }
}

/// The names every `infer X` in `ty` introduces.
fn collect_inferred(ty: &TSType<'_>, out: &mut Locals) {
    use oxc_ast_visit::Visit;
    struct Inferred<'o>(&'o mut Locals);
    impl<'a> Visit<'a> for Inferred<'_> {
        fn visit_ts_infer_type(&mut self, infer: &oxc_ast::ast::TSInferType<'a>) {
            self.0
                .push(SmolStr::from(infer.type_parameter.name.name.as_str()));
            oxc_ast_visit::walk::walk_ts_infer_type(self, infer);
        }
    }
    Inferred(out).visit_ts_type(ty);
}

/// Left-most identifier of a (possibly qualified) type name —
/// `Foo.Bar.Baz` → `Foo`; `this.x` → `this`.
pub(crate) fn entity_name_root(tn: &TSTypeName<'_>) -> SmolStr {
    match tn {
        TSTypeName::IdentifierReference(id) => SmolStr::from(id.name.as_str()),
        TSTypeName::QualifiedName(q) => entity_name_root(&q.left),
        TSTypeName::ThisExpression(_) => SmolStr::new_static("this"),
    }
}
