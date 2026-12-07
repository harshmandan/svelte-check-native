//! Message texts of the compiler errors raised while validating the
//! template, verbatim from the compiler's `errors.js` (including the
//! trailing docs link).

#![allow(clippy::useless_format)]

/// An element can only have one 'animate' directive
pub fn animation_duplicate() -> String {
    format!(
        "An element can only have one 'animate' directive\nhttps://svelte.dev/e/animation_duplicate"
    )
}

/// An element that uses the `animate:` directive must be the only child of a keyed `{#each ...}` block
pub fn animation_invalid_placement() -> String {
    format!(
        "An element that uses the `animate:` directive must be the only child of a keyed `{{#each ...}}` block\nhttps://svelte.dev/e/animation_invalid_placement"
    )
}

/// An element that uses the `animate:` directive must be the only child of a keyed `{#each ...}` block. Did you forget to add a key to your each block?
pub fn animation_missing_key() -> String {
    format!(
        "An element that uses the `animate:` directive must be the only child of a keyed `{{#each ...}}` block. Did you forget to add a key to your each block?\nhttps://svelte.dev/e/animation_missing_key"
    )
}

/// 'contenteditable' attribute cannot be dynamic if element uses two-way binding
pub fn attribute_contenteditable_dynamic() -> String {
    format!(
        "'contenteditable' attribute cannot be dynamic if element uses two-way binding\nhttps://svelte.dev/e/attribute_contenteditable_dynamic"
    )
}

/// 'contenteditable' attribute is required for textContent, innerHTML and innerText two-way bindings
pub fn attribute_contenteditable_missing() -> String {
    format!(
        "'contenteditable' attribute is required for textContent, innerHTML and innerText two-way bindings\nhttps://svelte.dev/e/attribute_contenteditable_missing"
    )
}

/// Attributes need to be unique
pub fn attribute_duplicate() -> String {
    format!("Attributes need to be unique\nhttps://svelte.dev/e/attribute_duplicate")
}

/// Attribute shorthand cannot be empty
pub fn attribute_empty_shorthand() -> String {
    format!("Attribute shorthand cannot be empty\nhttps://svelte.dev/e/attribute_empty_shorthand")
}

/// 'multiple' attribute must be static if select uses two-way binding
pub fn attribute_invalid_multiple() -> String {
    format!(
        "'multiple' attribute must be static if select uses two-way binding\nhttps://svelte.dev/e/attribute_invalid_multiple"
    )
}

/// Comma-separated expressions are not allowed as attribute/directive values in runes mode, unless wrapped in parentheses
pub fn attribute_invalid_sequence_expression() -> String {
    format!(
        "Comma-separated expressions are not allowed as attribute/directive values in runes mode, unless wrapped in parentheses\nhttps://svelte.dev/e/attribute_invalid_sequence_expression"
    )
}

/// 'type' attribute must be a static text value if input uses two-way binding
pub fn attribute_invalid_type() -> String {
    format!(
        "'type' attribute must be a static text value if input uses two-way binding\nhttps://svelte.dev/e/attribute_invalid_type"
    )
}

/// Attribute values containing `{...}` must be enclosed in quote marks, unless the value only contains the expression
pub fn attribute_unquoted_sequence() -> String {
    format!(
        "Attribute values containing `{{...}}` must be enclosed in quote marks, unless the value only contains the expression\nhttps://svelte.dev/e/attribute_unquoted_sequence"
    )
}

/// `bind:group` can only bind to an Identifier or MemberExpression
pub fn bind_group_invalid_expression() -> String {
    format!(
        "`bind:group` can only bind to an Identifier or MemberExpression\nhttps://svelte.dev/e/bind_group_invalid_expression"
    )
}

/// Cannot `bind:group` to a snippet parameter
pub fn bind_group_invalid_snippet_parameter() -> String {
    format!(
        "Cannot `bind:group` to a snippet parameter\nhttps://svelte.dev/e/bind_group_invalid_snippet_parameter"
    )
}

/// Can only bind to an Identifier or MemberExpression or a `{get, set}` pair
pub fn bind_invalid_expression() -> String {
    format!(
        "Can only bind to an Identifier or MemberExpression or a `{{get, set}}` pair\nhttps://svelte.dev/e/bind_invalid_expression"
    )
}

/// `bind:%name%={get, set}` must not have surrounding parentheses
pub fn bind_invalid_parens(name: &str) -> String {
    format!(
        "`bind:{name}={{get, set}}` must not have surrounding parentheses\nhttps://svelte.dev/e/bind_invalid_parens"
    )
}

/// {#%name% ...} block cannot be %location%
pub fn block_invalid_placement(name: &str, location: &str) -> String {
    format!(
        "{{#{name} ...}} block cannot be {location}\nhttps://svelte.dev/e/block_invalid_placement"
    )
}

/// Expected a `%character%` character immediately following the opening bracket
pub fn block_unexpected_character(character: &str) -> String {
    format!(
        "Expected a `{character}` character immediately following the opening bracket\nhttps://svelte.dev/e/block_unexpected_character"
    )
}

/// {@const ...} must consist of a single variable declaration
pub fn const_tag_invalid_expression() -> String {
    format!(
        "{{@const ...}} must consist of a single variable declaration\nhttps://svelte.dev/e/const_tag_invalid_expression"
    )
}

/// `{@const}` must be the immediate child of `{#snippet}`, `{#if}`, `{:else if}`, `{:else}`, `{#each}`, `{:then}`, `{:catch}`, `<svelte:fragment>`, `<svelte:boundary>` or `<Component>`
pub fn const_tag_invalid_placement() -> String {
    format!(
        "`{{@const}}` must be the immediate child of `{{#snippet}}`, `{{#if}}`, `{{:else if}}`, `{{:else}}`, `{{#each}}`, `{{:then}}`, `{{:catch}}`, `<svelte:fragment>`, `<svelte:boundary>` or `<Component>`\nhttps://svelte.dev/e/const_tag_invalid_placement"
    )
}

/// {@debug ...} arguments must be identifiers, not arbitrary expressions
pub fn debug_tag_invalid_arguments() -> String {
    format!(
        "{{@debug ...}} arguments must be identifiers, not arbitrary expressions\nhttps://svelte.dev/e/debug_tag_invalid_arguments"
    )
}

/// Directive value must be a JavaScript expression enclosed in curly braces
pub fn directive_invalid_value() -> String {
    format!(
        "Directive value must be a JavaScript expression enclosed in curly braces\nhttps://svelte.dev/e/directive_invalid_value"
    )
}

/// `%type%` name cannot be empty
pub fn directive_missing_name(type_: &str) -> String {
    format!("`{type_}` name cannot be empty\nhttps://svelte.dev/e/directive_missing_name")
}

/// Declaration tags must be `let` or `const` declarations
pub fn declaration_tag_invalid_type() -> String {
    "Declaration tags must be `let` or `const` declarations\nhttps://svelte.dev/e/declaration_tag_invalid_type"
        .to_string()
}

/// Declaration tags cannot be used in legacy mode
pub fn declaration_tag_no_legacy_mode() -> String {
    "Declaration tags cannot be used in legacy mode\nhttps://svelte.dev/e/declaration_tag_no_legacy_mode"
        .to_string()
}

/// An `{#each ...}` block without an `as` clause cannot have a key
pub fn each_key_without_as() -> String {
    format!(
        "An `{{#each ...}}` block without an `as` clause cannot have a key\nhttps://svelte.dev/e/each_key_without_as"
    )
}

/// Valid event modifiers are %list%
pub fn event_handler_invalid_modifier(list: &str) -> String {
    format!("Valid event modifiers are {list}\nhttps://svelte.dev/e/event_handler_invalid_modifier")
}

/// The '%modifier1%' and '%modifier2%' modifiers cannot be used together
pub fn event_handler_invalid_modifier_combination(modifier1: &str, modifier2: &str) -> String {
    format!(
        "The '{modifier1}' and '{modifier2}' modifiers cannot be used together\nhttps://svelte.dev/e/event_handler_invalid_modifier_combination"
    )
}

/// Expected an identifier
pub fn expected_identifier() -> String {
    format!("Expected an identifier\nhttps://svelte.dev/e/expected_identifier")
}

/// Expected identifier or destructure pattern
pub fn expected_pattern() -> String {
    format!("Expected identifier or destructure pattern\nhttps://svelte.dev/e/expected_pattern")
}

/// Expected 'html', 'render', 'attach', 'const', or 'debug'
pub fn expected_tag() -> String {
    format!(
        "Expected 'html', 'render', 'attach', 'const', or 'debug'\nhttps://svelte.dev/e/expected_tag"
    )
}

/// Expected token %token%
pub fn expected_token(token: &str) -> String {
    format!("Expected token {token}\nhttps://svelte.dev/e/expected_token")
}

/// Expected whitespace
pub fn expected_whitespace() -> String {
    format!("Expected whitespace\nhttps://svelte.dev/e/expected_whitespace")
}

/// `use:`, `transition:` and `animate:` directives, attachments and bindings do not support await expressions
pub fn illegal_await_expression() -> String {
    format!(
        "`use:`, `transition:` and `animate:` directives, attachments and bindings do not support await expressions\nhttps://svelte.dev/e/illegal_await_expression"
    )
}

/// `<%name%>` does not support non-event attributes or spread attributes
pub fn illegal_element_attribute(name: &str) -> String {
    format!(
        "`<{name}>` does not support non-event attributes or spread attributes\nhttps://svelte.dev/e/illegal_element_attribute"
    )
}

/// `let:` directive at invalid position
/// Cannot use `let:` directives on a component that has a `children` snippet. Use snippet parameters instead (e.g. `{#snippet children({ %name% })}`)
pub fn let_directive_snippet_conflict(name: &str) -> String {
    format!(
        "Cannot use `let:` directives on a component that has a `children` snippet. Use snippet parameters instead (e.g. `{{#snippet children({{ {name} }})}}`)\nhttps://svelte.dev/e/let_directive_snippet_conflict"
    )
}

pub fn let_directive_invalid_placement() -> String {
    format!(
        "`let:` directive at invalid position\nhttps://svelte.dev/e/let_directive_invalid_placement"
    )
}

/// `{@render ...}` tags can only contain call expressions
pub fn render_tag_invalid_expression() -> String {
    format!(
        "`{{@render ...}}` tags can only contain call expressions\nhttps://svelte.dev/e/render_tag_invalid_expression"
    )
}

/// cannot use spread arguments in `{@render ...}` tags
pub fn render_tag_invalid_spread_argument() -> String {
    format!(
        "cannot use spread arguments in `{{@render ...}}` tags\nhttps://svelte.dev/e/render_tag_invalid_spread_argument"
    )
}

/// Duplicate slot name '%name%' in <%component%>
pub fn slot_attribute_duplicate(name: &str, component: &str) -> String {
    format!(
        "Duplicate slot name '{name}' in <{component}>\nhttps://svelte.dev/e/slot_attribute_duplicate"
    )
}

/// Found default slot content alongside an explicit slot="default"
pub fn slot_default_duplicate() -> String {
    format!(
        "Found default slot content alongside an explicit slot=\"default\"\nhttps://svelte.dev/e/slot_default_duplicate"
    )
}

/// Snippets do not support rest parameters; use an array instead
pub fn snippet_invalid_rest_parameter() -> String {
    format!(
        "Snippets do not support rest parameters; use an array instead\nhttps://svelte.dev/e/snippet_invalid_rest_parameter"
    )
}

/// `style:` directive can only use the `important` modifier
pub fn style_directive_invalid_modifier() -> String {
    format!(
        "`style:` directive can only use the `important` modifier\nhttps://svelte.dev/e/style_directive_invalid_modifier"
    )
}

/// `<svelte:body>` does not support non-event attributes or spread attributes
pub fn svelte_body_illegal_attribute() -> String {
    format!(
        "`<svelte:body>` does not support non-event attributes or spread attributes\nhttps://svelte.dev/e/svelte_body_illegal_attribute"
    )
}

/// Valid attributes on `<svelte:boundary>` are `onerror` and `failed`
pub fn svelte_boundary_invalid_attribute() -> String {
    format!(
        "Valid attributes on `<svelte:boundary>` are `onerror` and `failed`\nhttps://svelte.dev/e/svelte_boundary_invalid_attribute"
    )
}

/// Attribute value must be a non-string expression
pub fn svelte_boundary_invalid_attribute_value() -> String {
    format!(
        "Attribute value must be a non-string expression\nhttps://svelte.dev/e/svelte_boundary_invalid_attribute_value"
    )
}

/// Invalid component definition — must be an `{expression}`
pub fn svelte_component_invalid_this() -> String {
    format!(
        "Invalid component definition — must be an `{{expression}}`\nhttps://svelte.dev/e/svelte_component_invalid_this"
    )
}

/// `<svelte:component>` must have a 'this' attribute
pub fn svelte_component_missing_this() -> String {
    format!(
        "`<svelte:component>` must have a 'this' attribute\nhttps://svelte.dev/e/svelte_component_missing_this"
    )
}

/// `<svelte:element>` must have a 'this' attribute with a value
pub fn svelte_element_missing_this() -> String {
    format!(
        "`<svelte:element>` must have a 'this' attribute with a value\nhttps://svelte.dev/e/svelte_element_missing_this"
    )
}

/// `<svelte:fragment>` can only have a slot attribute and (optionally) a let: directive
pub fn svelte_fragment_invalid_attribute() -> String {
    format!(
        "`<svelte:fragment>` can only have a slot attribute and (optionally) a let: directive\nhttps://svelte.dev/e/svelte_fragment_invalid_attribute"
    )
}

/// `<svelte:fragment>` must be the direct child of a component
pub fn svelte_fragment_invalid_placement() -> String {
    format!(
        "`<svelte:fragment>` must be the direct child of a component\nhttps://svelte.dev/e/svelte_fragment_invalid_placement"
    )
}

/// `<svelte:head>` cannot have attributes nor directives
pub fn svelte_head_illegal_attribute() -> String {
    format!(
        "`<svelte:head>` cannot have attributes nor directives\nhttps://svelte.dev/e/svelte_head_illegal_attribute"
    )
}

/// A component can only have one `<%name%>` element
pub fn svelte_meta_duplicate(name: &str) -> String {
    format!(
        "A component can only have one `<{name}>` element\nhttps://svelte.dev/e/svelte_meta_duplicate"
    )
}

/// <%name%> cannot have children
pub fn svelte_meta_invalid_content(name: &str) -> String {
    format!("<{name}> cannot have children\nhttps://svelte.dev/e/svelte_meta_invalid_content")
}

/// `<%name%>` tags cannot be inside elements or blocks
pub fn svelte_meta_invalid_placement(name: &str) -> String {
    format!(
        "`<{name}>` tags cannot be inside elements or blocks\nhttps://svelte.dev/e/svelte_meta_invalid_placement"
    )
}

/// "tag" option is deprecated — use "customElement" instead
/// Invalid transition modifier `%modifier%`. Valid modifiers are `local` and `global`
pub fn transition_invalid_modifier(modifier: &str) -> String {
    format!(
        "Invalid transition modifier `{modifier}`. Valid modifiers are `local` and `global`\nhttps://svelte.dev/e/transition_invalid_modifier"
    )
}

/// `customRenderer` cannot be set in `<svelte:options>` unless the
/// `experimental.customRenderer` compiler option is enabled
pub fn svelte_options_customrenderer_disabled() -> String {
    format!(
        "`customRenderer` cannot be set in `<svelte:options>` unless the `experimental.customRenderer` compiler option is enabled\nhttps://svelte.dev/e/svelte_options_customrenderer_disabled"
    )
}

/// %message% is not compatible with `customRenderer`
pub fn incompatible_with_custom_renderer(message: &str) -> String {
    format!(
        "{message} is not compatible with `customRenderer`\nhttps://svelte.dev/e/incompatible_with_custom_renderer"
    )
}

pub fn svelte_options_deprecated_tag() -> String {
    format!(
        "\"tag\" option is deprecated — use \"customElement\" instead\nhttps://svelte.dev/e/svelte_options_deprecated_tag"
    )
}

/// `<svelte:options>` can only receive static attributes
pub fn svelte_options_invalid_attribute() -> String {
    format!(
        "`<svelte:options>` can only receive static attributes\nhttps://svelte.dev/e/svelte_options_invalid_attribute"
    )
}

/// Value must be %list%, if specified
pub fn svelte_options_invalid_attribute_value(list: &str) -> String {
    format!(
        "Value must be {list}, if specified\nhttps://svelte.dev/e/svelte_options_invalid_attribute_value"
    )
}

/// "customElement" must be a string literal defining a valid custom element name or an object of the form { tag?: string; shadow?: "open" | "none" | `ShadowRootInit`; props?: { [key: string]: { attribute?: string; reflect?: boolean; type: .. } } }
pub fn svelte_options_invalid_customelement() -> String {
    format!(
        "\"customElement\" must be a string literal defining a valid custom element name or an object of the form {{ tag?: string; shadow?: \"open\" | \"none\" | `ShadowRootInit`; props?: {{ [key: string]: {{ attribute?: string; reflect?: boolean; type: .. }} }} }}\nhttps://svelte.dev/e/svelte_options_invalid_customelement"
    )
}

/// "props" must be a statically analyzable object literal of the form "{ [key: string]: { attribute?: string; reflect?: boolean; type?: "String" | "Boolean" | "Number" | "Array" | "Object" }"
pub fn svelte_options_invalid_customelement_props() -> String {
    format!(
        "\"props\" must be a statically analyzable object literal of the form \"{{ [key: string]: {{ attribute?: string; reflect?: boolean; type?: \"String\" | \"Boolean\" | \"Number\" | \"Array\" | \"Object\" }}\"\nhttps://svelte.dev/e/svelte_options_invalid_customelement_props"
    )
}

/// "shadow" must be either "open", "none" or `ShadowRootInit` object.
pub fn svelte_options_invalid_customelement_shadow() -> String {
    format!(
        "\"shadow\" must be either \"open\", \"none\" or `ShadowRootInit` object.\nhttps://svelte.dev/e/svelte_options_invalid_customelement_shadow"
    )
}

/// Tag name must be lowercase and hyphenated
pub fn svelte_options_invalid_tagname() -> String {
    format!(
        "Tag name must be lowercase and hyphenated\nhttps://svelte.dev/e/svelte_options_invalid_tagname"
    )
}

/// Tag name is reserved
pub fn svelte_options_reserved_tagname() -> String {
    format!("Tag name is reserved\nhttps://svelte.dev/e/svelte_options_reserved_tagname")
}

/// `<svelte:options>` unknown attribute '%name%'
pub fn svelte_options_unknown_attribute(name: &str) -> String {
    format!(
        "`<svelte:options>` unknown attribute '{name}'\nhttps://svelte.dev/e/svelte_options_unknown_attribute"
    )
}

/// Expected a valid element or component name. Components must have a valid variable name or dot notation expression
pub fn tag_invalid_name() -> String {
    format!(
        "Expected a valid element or component name. Components must have a valid variable name or dot notation expression\nhttps://svelte.dev/e/tag_invalid_name"
    )
}

/// {@%name% ...} tag cannot be %location%
pub fn tag_invalid_placement(name: &str, location: &str) -> String {
    format!("{{@{name} ...}} tag cannot be {location}\nhttps://svelte.dev/e/tag_invalid_placement")
}

/// A `<textarea>` can have either a value attribute or (equivalently) child content, but not both
pub fn textarea_invalid_content() -> String {
    format!(
        "A `<textarea>` can have either a value attribute or (equivalently) child content, but not both\nhttps://svelte.dev/e/textarea_invalid_content"
    )
}

/// `<title>` cannot have attributes nor directives
pub fn title_illegal_attribute() -> String {
    format!(
        "`<title>` cannot have attributes nor directives\nhttps://svelte.dev/e/title_illegal_attribute"
    )
}

/// `<title>` can only contain text and {tags}
pub fn title_invalid_content() -> String {
    format!(
        "`<title>` can only contain text and {{tags}}\nhttps://svelte.dev/e/title_invalid_content"
    )
}

/// Cannot use `%type%:` alongside existing `%existing%:` directive
pub fn transition_conflict(type_: &str, existing: &str) -> String {
    format!(
        "Cannot use `{type_}:` alongside existing `{existing}:` directive\nhttps://svelte.dev/e/transition_conflict"
    )
}

/// Cannot use multiple `%type%:` directives on a single element
pub fn transition_duplicate(type_: &str) -> String {
    format!(
        "Cannot use multiple `{type_}:` directives on a single element\nhttps://svelte.dev/e/transition_duplicate"
    )
}

/// Unexpected end of input
pub fn unexpected_eof() -> String {
    "Unexpected end of input\nhttps://svelte.dev/e/unexpected_eof".to_string()
}

/// Unterminated string constant
pub fn unterminated_string_constant() -> String {
    "Unterminated string constant\nhttps://svelte.dev/e/unterminated_string_constant".to_string()
}

/// '%word%' is a reserved word in JavaScript and cannot be used here
pub fn unexpected_reserved_word(word: &str) -> String {
    format!(
        "'{word}' is a reserved word in JavaScript and cannot be used here\nhttps://svelte.dev/e/unexpected_reserved_word"
    )
}

/// Declaration cannot be empty
pub fn css_empty_declaration() -> String {
    format!("Declaration cannot be empty\nhttps://svelte.dev/e/css_empty_declaration")
}

/// Expected a valid CSS identifier
pub fn css_expected_identifier() -> String {
    format!("Expected a valid CSS identifier\nhttps://svelte.dev/e/css_expected_identifier")
}

/// A `:global` selector cannot follow a `%name%` combinator
pub fn css_global_block_invalid_combinator(name: &str) -> String {
    format!(
        "A `:global` selector cannot follow a `{name}` combinator\nhttps://svelte.dev/e/css_global_block_invalid_combinator"
    )
}

/// A top-level `:global {...}` block can only contain rules, not declarations
pub fn css_global_block_invalid_declaration() -> String {
    format!(
        "A top-level `:global {{...}}` block can only contain rules, not declarations\nhttps://svelte.dev/e/css_global_block_invalid_declaration"
    )
}

/// A `:global` selector cannot be part of a selector list with entries that don't contain `:global`
pub fn css_global_block_invalid_list() -> String {
    format!(
        "A `:global` selector cannot be part of a selector list with entries that don't contain `:global`\nhttps://svelte.dev/e/css_global_block_invalid_list"
    )
}

/// A `:global` selector cannot modify an existing selector
pub fn css_global_block_invalid_modifier() -> String {
    format!(
        "A `:global` selector cannot modify an existing selector\nhttps://svelte.dev/e/css_global_block_invalid_modifier"
    )
}

/// A `:global` selector can only be modified if it is a descendant of other selectors
pub fn css_global_block_invalid_modifier_start() -> String {
    format!(
        "A `:global` selector can only be modified if it is a descendant of other selectors\nhttps://svelte.dev/e/css_global_block_invalid_modifier_start"
    )
}

/// A `:global` selector cannot be inside a pseudoclass
pub fn css_global_block_invalid_placement() -> String {
    format!(
        "A `:global` selector cannot be inside a pseudoclass\nhttps://svelte.dev/e/css_global_block_invalid_placement"
    )
}

/// `:global(...)` can be at the start or end of a selector sequence, but not in the middle
pub fn css_global_invalid_placement() -> String {
    format!(
        "`:global(...)` can be at the start or end of a selector sequence, but not in the middle\nhttps://svelte.dev/e/css_global_invalid_placement"
    )
}

/// `:global(...)` must contain exactly one selector
pub fn css_global_invalid_selector() -> String {
    format!(
        "`:global(...)` must contain exactly one selector\nhttps://svelte.dev/e/css_global_invalid_selector"
    )
}

/// `:global(...)` must not contain type or universal selectors when used in a compound selector
pub fn css_global_invalid_selector_list() -> String {
    format!(
        "`:global(...)` must not contain type or universal selectors when used in a compound selector\nhttps://svelte.dev/e/css_global_invalid_selector_list"
    )
}

/// Nesting selectors can only be used inside a rule or as the first selector inside a lone `:global(...)`
pub fn css_nesting_selector_invalid_placement() -> String {
    format!(
        "Nesting selectors can only be used inside a rule or as the first selector inside a lone `:global(...)`\nhttps://svelte.dev/e/css_nesting_selector_invalid_placement"
    )
}

/// Invalid selector
pub fn css_selector_invalid() -> String {
    format!("Invalid selector\nhttps://svelte.dev/e/css_selector_invalid")
}

/// `:global(...)` must not be followed by a type selector
pub fn css_type_selector_invalid_placement() -> String {
    format!(
        "`:global(...)` must not be followed by a type selector\nhttps://svelte.dev/e/css_type_selector_invalid_placement"
    )
}

/// A component can have a single top-level `<style>` element
pub fn style_duplicate() -> String {
    format!(
        "A component can have a single top-level `<style>` element\nhttps://svelte.dev/e/style_duplicate"
    )
}
